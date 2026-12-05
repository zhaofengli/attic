//! Shared object store upload handling.

use attic::io::read_chunk_async;
use bytes::BytesMut;
use object_store::{ObjectStore, ObjectStoreExt, path::Path};
use tokio::io::AsyncRead;

use crate::error::{ServerError, ServerResult};

const PART_SIZE: usize = 8 * 1024 * 1024;

pub(super) async fn upload(
    store: &dyn ObjectStore,
    path: &Path,
    mut stream: &mut (dyn AsyncRead + Unpin + Send),
) -> ServerResult<()> {
    let mut part = read_chunk_async(&mut stream, BytesMut::with_capacity(PART_SIZE))
        .await
        .map_err(ServerError::storage_error)?;

    if part.len() < PART_SIZE {
        store
            .put(path, part.into())
            .await
            .map_err(ServerError::storage_error)?;
        return Ok(());
    }

    let mut upload = store
        .put_multipart(path)
        .await
        .map_err(ServerError::storage_error)?;

    let result = async {
        while !part.is_empty() {
            upload
                .put_part(part.into())
                .await
                .map_err(ServerError::storage_error)?;
            part = read_chunk_async(&mut stream, BytesMut::with_capacity(PART_SIZE))
                .await
                .map_err(ServerError::storage_error)?;
        }
        upload
            .complete()
            .await
            .map_err(ServerError::storage_error)?;
        Ok(())
    }
    .await;

    if result.is_err()
        && let Err(err) = upload.abort().await
    {
        tracing::warn!(%err, "Failed to abort multipart upload");
    }
    result
}

#[cfg(test)]
mod tests {
    use std::io;

    use futures::stream;
    use object_store::memory::InMemory;
    use tokio_util::io::StreamReader;

    use super::*;

    #[tokio::test]
    async fn uploads_small_and_multipart_objects() {
        let store = InMemory::new();
        let path = Path::from("test-object");

        for size in [0, 42, PART_SIZE, PART_SIZE + 42] {
            let mut data = vec![42; size];
            if size > PART_SIZE {
                data[PART_SIZE..].fill(24);
            }
            upload(&store, &path, &mut data.as_slice()).await.unwrap();
            let downloaded = store.get(&path).await.unwrap().bytes().await.unwrap();
            assert_eq!(downloaded.as_ref(), data);
        }
    }

    #[tokio::test]
    async fn input_errors_never_commit_a_partial_object() {
        let store = InMemory::new();
        let path = Path::from("test-object");

        for size in [42, PART_SIZE] {
            let input = stream::iter([
                Ok(bytes::Bytes::from(vec![42; size])),
                Err(io::Error::other("interrupted input")),
            ]);
            assert!(
                upload(&store, &path, &mut StreamReader::new(input))
                    .await
                    .is_err()
            );
            assert!(matches!(
                store.head(&path).await,
                Err(object_store::Error::NotFound { .. })
            ));
        }
    }
}
