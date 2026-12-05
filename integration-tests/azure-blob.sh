#!/usr/bin/env bash
set -euo pipefail
umask 077

blob_port=${ATTIC_TEST_BLOB_PORT:-18214}
attic_port=${ATTIC_TEST_SERVER_PORT:-18215}
other_port=${ATTIC_TEST_OTHER_BLOB_PORT:-18216}
for port in "$blob_port" "$attic_port" "$other_port"; do
    if ! [[ "$port" =~ ^[1-9][0-9]{0,4}$ ]] || (( port > 65535 )); then
        echo "Invalid test port: $port" >&2
        exit 1
    fi
done
[[ "$blob_port" != "$attic_port" && "$blob_port" != "$other_port" && "$attic_port" != "$other_port" ]]

for bin in attic atticd atticadm azurite-blob node openssl curl nix nix-store sqlite3; do
    command -v "$bin" >/dev/null || { echo "Missing executable: $bin" >&2; exit 1; }
done
node -e 'require("@azure/storage-blob")'

work=$(mktemp -d "${TMPDIR:-/tmp}/attic-azure.XXXXXXXX")
pids=()
store_path=
cleanup() {
    local status=$?
    for pid in "${pids[@]}"; do
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
    done
    if [[ -n "$store_path" ]]; then
        nix-store --delete "$store_path" >"$work/store-cleanup.log" 2>&1 ||
            echo "Could not remove test fixture from the Nix store: $store_path" >&2
    fi
    if (( status == 0 )); then
        find "$work" -depth -delete
    else
        find "$work" -maxdepth 1 -type f -name '*.key' -delete
        echo "Test failed. Logs retained in $work" >&2
    fi
}
trap cleanup EXIT

unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy AZURITE_ACCOUNTS
export NO_PROXY=127.0.0.1 no_proxy=127.0.0.1
export XDG_CONFIG_HOME="$work/config" XDG_CACHE_HOME="$work/cache" XDG_DATA_HOME="$work/data"
ATTIC_SERVER_TOKEN_HS256_SECRET_BASE64=$(openssl rand -base64 32)
export ATTIC_SERVER_TOKEN_HS256_SECRET_BASE64
export AZURE_CREDENTIAL_TYPE=access_key
# The test generates a key for both disposable Azurite instances.
AZURE_STORAGE_ACCOUNT_KEY=$(openssl rand -base64 32)
export AZURE_STORAGE_ACCOUNT_KEY
export AZURITE_ACCOUNTS="devstoreaccount1:$AZURE_STORAGE_ACCOUNT_KEY"

openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=Attic test CA' \
    -addext 'basicConstraints=critical,CA:TRUE' -keyout "$work/ca.key" -out "$work/ca.pem" >"$work/tls.log" 2>&1
openssl req -new -newkey rsa:2048 -nodes -subj '/CN=127.0.0.1' \
    -keyout "$work/tls.key" -out "$work/tls.csr" >>"$work/tls.log" 2>&1
printf 'subjectAltName=IP:127.0.0.1\nbasicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\n' >"$work/tls.ext"
openssl x509 -req -in "$work/tls.csr" -CA "$work/ca.pem" -CAkey "$work/ca.key" -CAcreateserial \
    -days 1 -extfile "$work/tls.ext" -out "$work/tls.pem" >>"$work/tls.log" 2>&1
export SSL_CERT_FILE="$work/ca.pem" NODE_EXTRA_CA_CERTS="$work/ca.pem"

wait_for_http() {
    local pid=$1 url=$2
    for _ in {1..40}; do
        if ! kill -0 "$pid" 2>/dev/null; then break; fi
        if curl -s --max-time 1 "$url" >/dev/null; then return 0; fi
        sleep .1
    done
    echo "Test service did not start: $url" >&2
    return 1
}

blob() {
    node - "$@" <<'JS'
const { BlobServiceClient, StorageSharedKeyCredential } = require("@azure/storage-blob");
const [port, action] = process.argv.slice(2);
const account = "devstoreaccount1";
const credential = new StorageSharedKeyCredential(account, process.env.AZURE_STORAGE_ACCOUNT_KEY);
const service = new BlobServiceClient(`https://127.0.0.1:${port}/${account}`, credential, {
  retryOptions: { maxTries: 1, tryTimeoutInMs: 2000 },
});
const container = service.getContainerClient("attic-test");
(async () => {
  if (action === "create") {
    await container.create();
  } else {
    const names = [];
    for await (const item of container.listBlobsFlat()) names.push(item.name);
    console.log(names.sort().join("\n"));
  }
})().catch(error => { console.error(error.message); process.exitCode = 1; });
JS
}

for port in "$blob_port" "$other_port"; do
    azurite-blob --silent --skipApiVersionCheck --blobHost 127.0.0.1 --blobPort "$port" \
        --location "$work/azurite-$port" --cert "$work/tls.pem" --key "$work/tls.key" >"$work/azurite-$port.log" 2>&1 &
    pids+=("$!")
    wait_for_http "$!" "https://127.0.0.1:$port/"
    blob "$port" create
done

config() {
    cat <<EOF
listen = "127.0.0.1:$attic_port"
[database]
url = "sqlite://$work/attic.db?mode=rwc"
[storage]
type = "azure"
account = "devstoreaccount1"
container = "attic-test"
endpoint = "https://127.0.0.1:$1/devstoreaccount1/"
[chunking]
nar-size-threshold = 0
min-size = 4096
avg-size = 8192
max-size = 16384
[garbage-collection]
interval = "0s"
[jwt]
EOF
}
config "$blob_port" >"$work/server.toml"
config "$other_port" >"$work/wrong-endpoint.toml"
url="http://127.0.0.1:$attic_port"
atticd -f "$work/server.toml" >"$work/server.log" 2>&1 &
pids+=("$!")
wait_for_http "$!" "$url/"

token=$(atticadm -f "$work/server.toml" make-token --sub azure-test --validity '15 minutes' \
    --push test --pull test --create-cache test --configure-cache test --configure-cache-retention test)
attic login --set-default azure-test "$url" "$token"
attic cache create test
attic cache configure test --public

fixture="$work/fixture-${work##*.}"
printf 'Attic Azure test fixture\n' >"$fixture"
store_path=$(nix-store --add "$fixture")
attic push test "$store_path"
original=$(blob "$blob_port" list)
[[ -n "$original" && "$original" != *$'\n'* ]]

key=$(attic cache info test 2>&1 | sed -n 's/^[[:space:]]*Public Key:[[:space:]]*//p')
[[ -n "$key" ]]
nix --extra-experimental-features nix-command copy --from "$url/test" --to "local?root=$work/restored" \
    --extra-trusted-public-keys "$key" "$store_path"
cmp "$fixture" "$work/restored$store_path"

attic cache configure test --retention-period 1s
sleep 2
RUST_LOG=warn atticd -f "$work/wrong-endpoint.toml" --mode garbage-collector-once >"$work/mismatch.log" 2>&1
grep -q 'Remote file reference does not match' "$work/mismatch.log"
retained=$(sqlite3 "$work/attic.db" "SELECT count(*) FROM chunk WHERE state = 'D';")
[[ "$retained" == 1 ]]
[[ "$(blob "$blob_port" list)" == "$original" ]]
[[ -z "$(blob "$other_port" list)" ]]

atticd -f "$work/server.toml" --mode garbage-collector-once
[[ "$(sqlite3 "$work/attic.db" 'SELECT count(*) FROM chunk;')" == 0 ]]
[[ -z "$(blob "$blob_port" list)" ]]
echo 'Signed restore passed. Wrong endpoint retained the chunk; correct endpoint collected it.'
