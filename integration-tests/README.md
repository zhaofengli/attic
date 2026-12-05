# End-to-End Tests

This directory contains some end-to-end tests for Attic.

## Azure Blob Storage

The server has an opt-in storage round-trip test for Azurite. Start a local
Azurite Blob service with the default `devstoreaccount1` account and a TLS
certificate valid for `127.0.0.1`. Create a private `attic-test` container
and run the test with the emulator's development key and the trusted
certificate in PEM format:

```sh
NO_PROXY=127.0.0.1 no_proxy=127.0.0.1 \
SSL_CERT_FILE=/path/to/azurite-ca.pem \
ATTIC_TEST_AZURITE_ENDPOINT=https://127.0.0.1:10000/devstoreaccount1 \
ATTIC_TEST_AZURITE_KEY="$AZURITE_DEVELOPMENT_KEY" \
cargo test --locked -p attic-server --lib azurite_round_trip -- --ignored
```

The test uploads, downloads, and deletes both small and multipart blobs. It
uses the emulator's development key and does not test Microsoft Entra identity.

### Garbage collection with a mismatched endpoint

Run the end-to-end regression with `attic`, `atticd` and `atticadm` from the
build under test on `PATH`, plus Nix, Node.js, SQLite, OpenSSL and curl.
Install the test's Node dependencies in a temporary directory, not in the
repository:

```sh
tools=$(mktemp -d)
npm install --prefix "$tools" azurite @azure/storage-blob
PATH="$tools/node_modules/.bin:$PATH" NODE_PATH="$tools/node_modules" \
  bash integration-tests/azure-blob.sh
```

The script starts two disposable Azurite Blob servers over TLS and a local
Attic server. It uses loopback ports `18214`, `18215`, and `18216` by default.
Override them with `ATTIC_TEST_BLOB_PORT`, `ATTIC_TEST_SERVER_PORT`, and
`ATTIC_TEST_OTHER_BLOB_PORT` if needed. It checks a byte-for-byte Nix
restore, then verifies that GC keeps the database record and original blob
when pointed at the wrong endpoint, and removes both at the right endpoint.
It stops its servers on exit and prints the log directory if a check fails.
