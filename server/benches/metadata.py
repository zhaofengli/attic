"""Replay large-object metadata requests against disposable local Attic and PostgreSQL."""

import argparse
import base64
import contextlib
import hashlib
import http.client
import json
import os
import secrets
import shlex
import socket
import statistics
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.parse import urlencode

CHUNK_COUNT = 50_000
REFERENCE_COUNT = 323
REFERENCE_JSON_BYTES = 17_939
STORE_HASH = "a" * 32


def run(*command, **kwargs):
    return subprocess.run(command, check=True, text=True, capture_output=True, **kwargs).stdout


def nar_string(value):
    return struct.pack("<Q", len(value)) + value + bytes(-len(value) % 8)


def seed_database(psql, storage):
    # Large reference lists amplify allocations when metadata is repeated per chunk.
    references = [f"{'b' * 32}-dependency-{index:03d}".ljust(52, "x") for index in range(REFERENCE_COUNT)]
    for index in range(173):
        references[index] += "x"
    references_json = json.dumps(references, separators=(",", ":"))
    assert len(references_json) == REFERENCE_JSON_BYTES

    body = bytes(range(64))
    body_size = len(body) * (CHUNK_COUNT - 2)
    tokens = [b"nix-archive-1", b"(", b"type", b"regular", b"contents"]
    prefix = b"".join(nar_string(token) for token in tokens) + struct.pack("<Q", body_size)
    suffix = nar_string(b")")
    archive = prefix + body * (CHUNK_COUNT - 2) + suffix
    expected_hash = hashlib.sha256(archive).hexdigest()

    storage.mkdir()
    (storage / "VERSION").write_text("1")
    chunk_rows = []
    for chunk_id, (name, data) in enumerate(zip(["prefix", "body", "suffix"], [prefix, body, suffix], strict=True), 1):
        path = storage / name[:1] / name[:2] / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        chunk_hash = hashlib.sha256(data).hexdigest()
        remote_file = json.dumps({"Local": {"name": name}})
        chunk_rows.append(
            f"({chunk_id}, 'V', 'sha256:{chunk_hash}', {len(data)}, 'none', "
            f"'{remote_file}', '{name}', 0, CURRENT_TIMESTAMP)"
        )

    run(
        *psql,
        input=f"""
        INSERT INTO cache
            (id, name, keypair, is_public, store_dir, priority, upstream_cache_key_names, created_at)
        VALUES (1, 'bench', '', true, '/nix/store', 40, '[]', CURRENT_TIMESTAMP);
        INSERT INTO nar
            (id, state, nar_hash, nar_size, compression, num_chunks, holders_count, created_at)
        VALUES (1, 'V', 'sha256:{expected_hash}', {len(archive)}, 'none',
                {CHUNK_COUNT}, 0, CURRENT_TIMESTAMP);
        INSERT INTO object (cache_id, nar_id, store_path_hash, store_path, "references", sigs, created_at)
        VALUES (1, 1, '{STORE_HASH}', '/nix/store/{STORE_HASH}-benchmark',
                '{references_json}', '[]', CURRENT_TIMESTAMP);
        INSERT INTO chunk
            (id, state, chunk_hash, chunk_size, compression, remote_file, remote_file_id, holders_count, created_at)
        VALUES {", ".join(chunk_rows)};
        INSERT INTO chunkref (nar_id, seq, chunk_id)
        SELECT 1, seq, CASE WHEN seq = 0 THEN 1 WHEN seq = {CHUNK_COUNT - 1} THEN 3 ELSE 2 END
        FROM generate_series(0, {CHUNK_COUNT - 1}) AS seq;
        ANALYZE;
        """,
    )
    return len(archive), expected_hash


def rss_mib(pid):
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmRSS:"):
            return int(line.split()[1]) / 1024
    raise RuntimeError(f"RSS unavailable for Attic process {pid}")


def stop_process(process):
    process.terminate()
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


def benchmark(binary, label, config, directory, expected_size, expected_hash):
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
    log_path = directory / f"{label}.log"
    results = []
    with log_path.open("w") as log, contextlib.ExitStack() as cleanup:
        process = subprocess.Popen(
            [binary, "-f", str(config), "--mode", "api-server", "--listen", f"127.0.0.1:{port}"],
            stdout=log,
            stderr=log,
            env={**os.environ, "TOKIO_WORKER_THREADS": "4"},
        )
        cleanup.callback(stop_process, process)
        try:
            deadline = time.monotonic() + 30
            while True:
                if process.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("Attic failed to become ready")
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=1):
                        break
                except OSError:
                    time.sleep(0.05)

            for trial in range(1, 4):
                rss_before = rss_mib(process.pid)
                digest = hashlib.sha256()
                size = 0
                with contextlib.closing(http.client.HTTPConnection("127.0.0.1", port, timeout=120)) as connection:
                    started = time.monotonic()
                    connection.request("GET", f"/bench/nar/{STORE_HASH}.nar")
                    response = connection.getresponse()
                    headers_seconds = time.monotonic() - started
                    if response.status != 200:
                        raise RuntimeError(f"Download returned HTTP {response.status}: {response.read()!r}")
                    while data := response.read(1024 * 1024):
                        digest.update(data)
                        size += len(data)
                    seconds = time.monotonic() - started
                if size != expected_size or digest.hexdigest() != expected_hash:
                    raise RuntimeError("Downloaded NAR failed size or SHA-256 verification")
                time.sleep(1)
                result = {
                    "version": label,
                    "trial": trial,
                    "seconds": seconds,
                    "headers_seconds": headers_seconds,
                    "rss_before_mib": rss_before,
                    "rss_after_mib": rss_mib(process.pid),
                    "verified": True,
                }
                results.append(result)
                print(json.dumps(result), flush=True)
        except BaseException:
            print(log_path.read_text(), file=sys.stderr)
            raise
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", required=True, help="Attic binary with the original metadata query")
    parser.add_argument("--after", required=True, help="Attic binary with the metadata query fix")
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("RSS measurement requires Linux /proc")

    with tempfile.TemporaryDirectory(prefix="attic-metadata-") as temporary, contextlib.ExitStack() as cleanup:
        directory = Path(temporary)
        database = directory / "postgres"
        run("initdb", "-D", str(database), "-U", "bench", "-A", "trust", "--no-locale")
        postgres_options = f"-k {shlex.quote(temporary)} -c listen_addresses=''"
        run("pg_ctl", "-D", str(database), "-l", str(directory / "postgres.log"), "-o", postgres_options, "-w", "start")
        cleanup.callback(run, "pg_ctl", "-D", str(database), "-m", "immediate", "-w", "stop")
        run("createdb", "-h", temporary, "-U", "bench", "bench")
        database_url = "postgresql://bench@localhost/bench?" + urlencode({"host": temporary})
        secret = base64.b64encode(secrets.token_bytes(32)).decode()
        storage = directory / "storage"
        config = directory / "attic.toml"
        config.write_text(f"""
            [database]
            url = {json.dumps(database_url)}
            [storage]
            type = "local"
            path = {json.dumps(str(storage))}
            [chunking]
            nar-size-threshold = 65536
            min-size = 16384
            avg-size = 65536
            max-size = 262144
            [compression]
            type = "none"
            [jwt.signing]
            token-hs256-secret-base64 = "{secret}"
        """)
        run(args.after, "-f", str(config), "--mode", "db-migrations")
        psql = ["psql", "-X", "-h", temporary, "-U", "bench", "-d", "bench", "-v", "ON_ERROR_STOP=1"]
        expected_size, expected_hash = seed_database(psql, storage)
        print(
            f"Synthetic NAR: {expected_size} bytes, {CHUNK_COUNT} chunks, "
            f"{REFERENCE_COUNT} references ({REFERENCE_JSON_BYTES} JSON bytes). "
            "Four Tokio workers, local storage, three sequential downloads per fresh server.",
            flush=True,
        )
        results = {}
        for label, binary in [("Before", args.before), ("After", args.after)]:
            print(f"{label}: {binary}", flush=True)
            results[label] = benchmark(binary, label, config, directory, expected_size, expected_hash)
        print("\n| Metric | Before | After |\n| --- | ---: | ---: |")
        before_rss = results["Before"][-1]["rss_after_mib"]
        after_rss = results["After"][-1]["rss_after_mib"]
        print(f"| RSS after download 3 | {before_rss:.2f} MiB | {after_rss:.2f} MiB |")
        for field, title in [("headers_seconds", "Median response headers"), ("seconds", "Median download")]:
            before = statistics.median(row[field] for row in results["Before"])
            after = statistics.median(row[field] for row in results["After"])
            print(f"| {title} | {before * 1000:.2f} ms | {after * 1000:.2f} ms |")
        print("| Size and SHA-256 checks | 3/3 passed | 3/3 passed |")


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        print(error.stdout, error.stderr, file=sys.stderr)
        raise
