"""Capture the two stopped Motet state volumes or check a recovery copy offline."""

import base64
import json
import re
import subprocess

import recovery_common as cold

READER = "motet-state-backup"
VOLUMES = {
    "postgres": "test -s 18/docker/global/pg_control; test ! -e 18/docker/postmaster.pid",
    "seaweedfs": "test -d filerldb2; test -s filerldb2/00/CURRENT",
}
# Do not export the entire namespaces or let future keys go missing silently.
SECRETS = {
    "motet/motet-postgres-admin": {"password"},
    "motet/motet-postgres": {"password", "database-url"},
    "motet/motet-tap-db": {"password"},
    "motet/motet-tap-auth": {"admin-password"},
    "motet/motet-appview-s3": {"access-key", "secret-key"},
    "motet/motet-tenor-s3": {"access-key", "secret-key"},
    "motet/motet-appview-keys": {"oauth-signing-key", "session-key"},
    "motet/motet-tenor-keys": {"master-key"},
    "motet-tap/motet-tap-auth": {"admin-password"},
    "motet-tap/motet-tap-db": {"database-url"},
}


def check_secrets(data):
    if set(data) != SECRETS.keys():
        raise SystemExit("Expected both namespaces' state and application credentials.")
    for path, fields in SECRETS.items():
        if set(data[path]) != fields:
            raise SystemExit(f"Unexpected Secret fields for {path}.")
        for field in fields:
            value = base64.b64decode(data[path][field], validate=True)
            if field in {"oauth-signing-key", "session-key", "master-key"}:
                if len(base64.b64decode(value, validate=True)) != 32:
                    raise SystemExit(f"Invalid key length for {path}.")
            elif field != "database-url":
                size = 20 if field == "access-key" else 64
                if len(value) != size or not re.fullmatch(rb"[0-9a-f]+", value):
                    raise SystemExit(f"Invalid credential format for {path}.")

    if data["motet/motet-tap-auth"] != data["motet-tap/motet-tap-auth"]:
        raise SystemExit("The two Tap admin credentials differ.")
    for role, host, password_path, url_path in (
        ("motet", "postgres", "motet/motet-postgres", "motet/motet-postgres"),
        ("tap", "postgres.motet.svc.cluster.local", "motet/motet-tap-db", "motet-tap/motet-tap-db"),
    ):
        password = base64.b64decode(data[password_path]["password"]).decode("ascii")
        expected = f"postgres://{role}:{password}@{host}/{role}"
        if base64.b64decode(data[url_path]["database-url"]) != expected.encode():
            raise SystemExit(f"The {role} database URL and bootstrap credentials differ.")


def backup(args):
    cluster = cold.Cluster(args.kubeconfig)

    def snapshot():
        pods = cluster.get("pods")
        guard = {}
        for name in VOLUMES:
            guard[name] = cold.require_stopped(
                cluster.get(f"deployment/{name}"), pods, f"motet-{name}", READER, name
            )
        credentials = {}
        for path in SECRETS:
            namespace, name = path.split("/")
            credentials[path] = cluster.get(f"secret/{name}", namespace)["data"]
        return guard, credentials

    sources = {name: cluster.tar(READER, name, checks) for name, checks in VOLUMES.items()}
    return cold.capture(args.output, args.recipient, sources, snapshot, check_secrets)


def check_postgres(root):
    pgdata = root / "18/docker"
    version = pgdata / "PG_VERSION"
    if (
        version.stat().st_size != 3
        or version.read_bytes() != b"18\n"
        or (pgdata / "postmaster.pid").exists()
    ):
        raise SystemExit("Expected stopped PostgreSQL 18 data.")
    if not any(
        re.fullmatch(r"[0-9A-F]{24}", f.name) and f.is_file() and f.stat().st_size == 16 * 1024 * 1024
        for f in (pgdata / "pg_wal").iterdir()
    ):
        raise SystemExit("PostgreSQL WAL is missing.")
    # pg_checksums also checks that the cluster was shut down cleanly.
    result = subprocess.run(
        ["pg_checksums", "--check", "-D", pgdata],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=False,
    )
    if result.returncode:
        raise SystemExit("PostgreSQL offline checksum check failed.")


def check_seaweedfs(root):
    # The pinned 4.56 default filer splits its LevelDB across eight partitions.
    for number in range(8):
        partition = root / "filerldb2" / f"{number:02}"
        current = partition / "CURRENT"
        if not current.is_file() or current.stat().st_size > 64:
            raise SystemExit("Incomplete SeaweedFS filer metadata.")
        manifest = current.read_text().strip()
        if (
            not re.fullmatch(r"MANIFEST-[0-9]+", manifest)
            or not (partition / manifest).is_file()
            or not (partition / manifest).stat().st_size
        ):
            raise SystemExit("Incomplete SeaweedFS filer manifest.")
    volumes = {path.stem for path in root.glob("*.dat") if path.is_file() and path.stat().st_size}
    indexes = {path.stem for path in root.glob("*.idx") if path.is_file()}
    if not volumes or volumes != indexes:
        raise SystemExit("Missing SeaweedFS volume data or index.")


def restore(args):
    payload = cold.read_keys(args)
    data = payload["data"]
    check_secrets(data)
    scratch = args.output.resolve() / ".checking"
    scratch.mkdir()
    for name in VOLUMES:
        cold.restore_volume(args, payload, name, scratch / name)
    check_postgres(scratch / "postgres")
    check_seaweedfs(scratch / "seaweedfs")
    secrets = [cold.secret(*path.split("/"), values) for path, values in data.items()]
    with (scratch / "keys.json").open("x") as handle:
        json.dump({"apiVersion": "v1", "kind": "List", "items": secrets}, handle)
    scratch.rename(args.output / "state")
    return "Offline checks passed. Verify databases, buckets, credentials and application reads in isolation."


if __name__ == "__main__":
    cold.run(__doc__, backup, restore)
