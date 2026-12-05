# Azure Blob Storage

Create a private blob container for Attic before starting `atticd`. Set the
following in the server configuration:

```toml
[storage]
type = "azure"
account = "mystorageaccount"
container = "attic"
```

On NixOS, set the same fields under `services.atticd.settings.storage`.

The server identity needs to read, write, and delete blobs in the container.
For Microsoft Entra authentication, assign **Storage Blob Data Contributor**
at container scope. To select managed identity explicitly, set
`AZURE_CREDENTIAL_TYPE=managed_identity` in the server environment. For a
user-assigned managed identity, also set `AZURE_CLIENT_ID`. For workload
identity, set `AZURE_CREDENTIAL_TYPE=workload_identity` along with
`AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, and `AZURE_FEDERATED_TOKEN_FILE`.

Attic defaults to `https://<account>.blob.core.windows.net`. For a different
Blob endpoint, set `endpoint` in `[storage]`, not in the environment. Do not
include credentials or SAS parameters in the endpoint URL. The endpoint must
use HTTPS.

Downloads stream through `atticd`; clients don't need Azure credentials or
access to the Blob endpoint. Attic does not issue SAS download URLs.

Before accepting uploads at a new storage destination, start with a fresh
cache database or migrate the stored objects and update their database
references. Changing the storage configuration does not do either. A new
upload can reuse a chunk that still points to the old destination.

Azure references record the endpoint, account, and container. Attic refuses
to read or delete an Azure blob if its reference does not match the configured
destination.
