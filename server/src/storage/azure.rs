//! Azure Blob Storage.

use futures::TryStreamExt;
use object_store::azure::{MicrosoftAzure, MicrosoftAzureBuilder};
use object_store::{ObjectStoreExt, path::Path};
use serde::{Deserialize, Serialize};
use tokio::io::{self, AsyncRead};
use tokio_util::io::StreamReader;
use url::Url;

use super::{Download, RemoteFile, StorageBackend, object};
use crate::error::{ErrorKind, ServerError, ServerResult};

#[derive(Debug)]
pub(crate) struct AzureBackend {
    store: MicrosoftAzure,
    config: AzureStorageConfig,
    endpoint: Url,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AzureStorageConfig {
    account: String,
    container: String,
    endpoint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AzureRemoteFile {
    pub account: String,
    pub container: String,
    pub endpoint: String,
    pub key: String,
}

impl AzureBackend {
    pub(crate) fn new(config: AzureStorageConfig) -> ServerResult<Self> {
        Self::with_builder(config, MicrosoftAzureBuilder::from_env())
    }

    fn with_builder(
        config: AzureStorageConfig,
        builder: MicrosoftAzureBuilder,
    ) -> ServerResult<Self> {
        if !(3..=24).contains(&config.account.len())
            || !config
                .account
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        {
            return Err(ErrorKind::StorageError(anyhow::anyhow!(
                "Azure storage account must contain 3 to 24 lowercase ASCII letters or digits"
            ))
            .into());
        }
        let endpoint = config
            .endpoint
            .clone()
            .unwrap_or_else(|| format!("https://{}.blob.core.windows.net", config.account));
        let mut endpoint = Url::parse(&endpoint)
            .ok()
            .filter(valid_endpoint)
            .ok_or_else(|| {
                ErrorKind::StorageError(anyhow::anyhow!(
                    "Azure storage endpoint must be HTTPS, without credentials, query, or fragment"
                ))
            })?;
        if endpoint.path().len() > 1 && endpoint.path().ends_with('/') {
            let path = endpoint.path().trim_end_matches('/').to_owned();
            endpoint.set_path(&path);
        }
        let store = builder
            .with_account(&config.account)
            .with_container_name(&config.container)
            .with_use_emulator(false)
            .with_endpoint(endpoint.to_string())
            .with_allow_http(false)
            .build()
            .map_err(ServerError::storage_error)?;
        Ok(Self {
            store,
            config,
            endpoint,
        })
    }

    fn path(key: &str) -> ServerResult<Path> {
        Path::parse(key).map_err(ServerError::storage_error)
    }

    fn path_from_ref(&self, file: &RemoteFile) -> ServerResult<Path> {
        match file {
            RemoteFile::Azure(file)
                if file.account == self.config.account
                    && file.container == self.config.container
                    && file.endpoint == self.endpoint.as_str() =>
            {
                Self::path(&file.key)
            }
            _ => Err(ErrorKind::StorageError(anyhow::anyhow!(
                "Remote file reference does not match the configured Azure storage endpoint, account, and container"
            ))
            .into()),
        }
    }

    async fn delete(&self, path: &Path) -> ServerResult<()> {
        match self.store.delete(path).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(err) => Err(ServerError::storage_error(err)),
        }
    }
}

fn valid_endpoint(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

impl StorageBackend for AzureBackend {
    async fn upload_file(
        &self,
        name: String,
        stream: &mut (dyn AsyncRead + Unpin + Send),
    ) -> ServerResult<RemoteFile> {
        object::upload(&self.store, &Self::path(&name)?, stream).await?;
        self.make_db_reference(name).await
    }

    async fn delete_file(&self, name: String) -> ServerResult<()> {
        self.delete(&Self::path(&name)?).await
    }

    async fn delete_file_db(&self, file: &RemoteFile) -> ServerResult<()> {
        self.delete(&self.path_from_ref(file)?).await
    }

    async fn download_file_db(
        &self,
        file: &RemoteFile,
        _prefer_stream: bool,
    ) -> ServerResult<Download> {
        let result = self
            .store
            .get(&self.path_from_ref(file)?)
            .await
            .map_err(ServerError::storage_error)?;
        let reader = StreamReader::new(result.into_stream().map_err(io::Error::other));
        Ok(Download::AsyncRead(Box::new(reader)))
    }

    async fn make_db_reference(&self, key: String) -> ServerResult<RemoteFile> {
        Ok(RemoteFile::Azure(AzureRemoteFile {
            account: self.config.account.clone(),
            container: self.config.container.clone(),
            endpoint: self.endpoint.to_string(),
            key,
        }))
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;

    use super::*;

    #[test]
    fn rejects_endpoint_credentials_and_plain_http() {
        for endpoint in [
            "https://user:password@storage.example",
            "https://storage.example?sig=secret",
            "https://storage.example#fragment",
            "http://127.0.0.1:10000",
        ] {
            assert!(!valid_endpoint(&Url::parse(endpoint).unwrap()));
        }
    }

    #[tokio::test]
    async fn endpoint_trailing_slashes_do_not_change_the_destination() {
        let backend = |endpoint: &str| {
            AzureBackend::with_builder(
                AzureStorageConfig {
                    account: "sameaccount".into(),
                    container: "samecontainer".into(),
                    endpoint: Some(endpoint.into()),
                },
                MicrosoftAzureBuilder::new(),
            )
            .unwrap()
        };
        let with_slashes = backend("https://storage.example/proxy%20path/sameaccount///");
        let without_slashes = backend("https://storage.example/proxy%20path/sameaccount");
        let reference = with_slashes.make_db_reference("blob".into()).await.unwrap();
        assert!(matches!(&reference, RemoteFile::Azure(file)
            if file.endpoint == "https://storage.example/proxy%20path/sameaccount"));
        assert!(without_slashes.path_from_ref(&reference).is_ok());
        let other_path = backend("https://storage.example/proxy%20path/other");
        assert!(other_path.path_from_ref(&reference).is_err());
    }

    #[tokio::test]
    async fn rejects_references_to_a_different_destination_before_deleting() {
        let config = |endpoint: Option<&str>| AzureStorageConfig {
            account: "sameaccount".into(),
            container: "samecontainer".into(),
            endpoint: endpoint.map(str::to_owned),
        };
        let original = AzureBackend::with_builder(
            config(None),
            MicrosoftAzureBuilder::new()
                .with_use_emulator(true)
                .with_endpoint("http://127.0.0.1:10000".into()),
        )
        .unwrap();
        let reference = original.make_db_reference("blob".into()).await.unwrap();
        assert!(original.path_from_ref(&reference).is_ok());
        assert!(matches!(&reference, RemoteFile::Azure(file)
            if file.endpoint == "https://sameaccount.blob.core.windows.net/"));

        let redirected = AzureBackend::with_builder(
            config(Some("https://127.0.0.1:10000/sameaccount")),
            MicrosoftAzureBuilder::new(),
        )
        .unwrap();
        let error = redirected.delete_file_db(&reference).await.unwrap_err();
        assert!(error.to_string().contains("does not match"));
    }

    #[tokio::test]
    #[ignore = "requires Azurite and an existing attic-test container"]
    async fn azurite_round_trip() {
        let endpoint = std::env::var("ATTIC_TEST_AZURITE_ENDPOINT").unwrap();
        assert!(endpoint.starts_with("https://127.0.0.1:"));
        let key = std::env::var("ATTIC_TEST_AZURITE_KEY").unwrap();
        let backend = AzureBackend::with_builder(
            AzureStorageConfig {
                account: "devstoreaccount1".into(),
                container: "attic-test".into(),
                endpoint: Some(endpoint),
            },
            MicrosoftAzureBuilder::new().with_access_key(key),
        )
        .unwrap();

        for size in [42, 9 * 1024 * 1024] {
            let key = uuid::Uuid::new_v4().to_string();
            let mut data = vec![42; size];
            data[size / 2..].fill(24);
            let reference = backend
                .upload_file(key, &mut data.as_slice())
                .await
                .unwrap();
            let reference =
                serde_json::from_str(&serde_json::to_string(&reference).unwrap()).unwrap();
            let Download::AsyncRead(mut reader) =
                backend.download_file_db(&reference, false).await.unwrap()
            else {
                panic!("expected a streamed download");
            };
            let mut downloaded = Vec::new();
            reader.read_to_end(&mut downloaded).await.unwrap();
            assert_eq!(downloaded, data);
            backend.delete_file_db(&reference).await.unwrap();
            backend.delete_file_db(&reference).await.unwrap();
            assert!(matches!(
                backend
                    .store
                    .head(&backend.path_from_ref(&reference).unwrap())
                    .await,
                Err(object_store::Error::NotFound { .. })
            ));
        }
    }
}
