"""Capture the stopped Motet player PDS or check a recovery copy offline."""

import argparse
import base64
import hashlib
import json
import os
import re
import shutil
import sqlite3
import subprocess
import tarfile
from contextlib import closing, contextmanager
from pathlib import Path

PDS = "motet-player-pds"
READER = f"{PDS}-backup"
SECRET = f"{PDS}-keys"
KEY_FIELDS = ("PDS_ADMIN_PASSWORD", "PDS_JWT_SECRET", "PDS_PLC_ROTATION_KEY_PRIVATE")
STATE = "state.tar.age"
KEYS = "keys.json.age"
P256_KEY = rb"did:key:z42[tu][1-9A-HJ-NP-Za-km-z]{44}"
K256_KEY = rb"did:key:z3vL[1-9A-HJ-NP-Za-km-z]{44}"


@contextmanager
def destination(directory):
    if directory.resolve().is_relative_to(Path(__file__).resolve().parents[3]):
        raise SystemExit("Use a new private directory outside the checkout.")
    directory.mkdir(mode=0o700)
    try:
        yield
        for path in (directory, directory.parent):
            descriptor = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(descriptor)
            finally:
                os.close(descriptor)
    except BaseException:
        shutil.rmtree(directory)
        raise


def require_stopped(deployment, pods):
    if deployment["spec"]["replicas"] != 0:
        raise SystemExit("Stop the player PDS before capture.")
    reader = None
    for pod in pods["items"]:
        for volume in pod["spec"].get("volumes", []):
            claim = volume.get("persistentVolumeClaim", {})
            if claim.get("claimName") != PDS:
                continue
            if pod["metadata"]["name"] != READER or not claim.get("readOnly"):
                raise SystemExit("Another pod still holds the player PDS claim.")
            if pod["spec"]["nodeName"] != "kourai-ovh" or pod["status"]["phase"] != "Running":
                raise SystemExit("The reader must be running on kourai-ovh.")
            (container,) = pod["spec"]["containers"]
            if not any(
                mount["name"] == volume["name"]
                and mount["mountPath"] == "/state"
                and mount.get("readOnly")
                for mount in container["volumeMounts"]
            ):
                raise SystemExit("The reader must mount the stopped claim read-only at /state.")
            reader = pod["metadata"]["uid"]
    if not reader:
        raise SystemExit("Create the read-only backup pod first.")
    return deployment["metadata"]["uid"], deployment["metadata"]["generation"], reader


def check_keys(data):
    password, jwt, rotation = [base64.b64decode(data[field], validate=True) for field in KEY_FIELDS]
    if not (
        re.fullmatch(rb"[0-9a-f]{64}", password)
        and re.fullmatch(rb"[0-9a-f]{64}", jwt)
        and re.fullmatch(P256_KEY, rotation)
    ):
        raise SystemExit("Incomplete or unexpected bootstrap keys.")


def digest(handle):
    return hashlib.file_digest(handle, "sha256").hexdigest()


def capture(directory, recipient, source, snapshot):
    guard, data = snapshot()
    check_keys(data)
    encrypt = ["age", "--encrypt", "--recipient", recipient]
    state = directory / STATE
    # age can successfully encrypt a short stream when tar or kubectl fails.
    with state.open("xb") as archive, subprocess.Popen(source, stdout=subprocess.PIPE) as reader:
        with reader.stdout:
            subprocess.run(encrypt, stdin=reader.stdout, stdout=archive, check=True)
        if reader.wait():
            raise SystemExit("Reading the stopped volume failed.")
        os.fsync(archive.fileno())
    if snapshot() != (guard, data):
        raise SystemExit("The deployment, reader or keys changed during capture.")
    with state.open("rb") as archive:
        payload = {"state_sha256": digest(archive), "data": data}
    with (directory / KEYS).open("xb") as keys:
        subprocess.run(encrypt, input=json.dumps(payload).encode(), stdout=keys, check=True)
        os.fsync(keys.fileno())


def backup(args):
    if not args.kubeconfig.is_file():
        raise SystemExit("Specify the OVH kubeconfig file.")
    kubectl = ["kubectl", "--kubeconfig", args.kubeconfig, "-n", "motet"]

    def get(resource):
        return json.loads(subprocess.check_output([*kubectl, "get", resource, "-o", "json"]))

    def snapshot():
        guard = require_stopped(get(f"deployment/{PDS}"), get("pods"))
        secret = get(f"secret/{SECRET}")
        return guard, {key: secret["data"][key] for key in KEY_FIELDS}

    source = [
        *kubectl,
        "exec",
        READER,
        "-c",
        "reader",
        "--",
        "sh",
        "-ec",
        "cd /state; test -s accounts.sqlite; test -d keys; exec tar -cf - .",
    ]
    capture(args.output, args.recipient, source, snapshot)
    return "Encrypted candidate only. Check it with restore before relying on it."


def extract(stream, root):
    # The PDS uses only ordinary files and directories. Never follow links,
    # honor ownership from tar, or merge two entries with the same name.
    with tarfile.open(fileobj=stream, mode="r|", stream=True) as archive:
        for member in archive:
            path = Path(member.name)
            if path.is_absolute() or ".." in path.parts or member.mode & ~0o777:
                raise SystemExit("Unsafe archive path or permissions.")
            target = root / path
            if member.isdir():
                if member.mode & 0o700 != 0o700:
                    raise SystemExit("Inaccessible directory in archive.")
                target.mkdir()
                target.chmod(member.mode)
            elif member.isreg() and not member.issparse():
                with archive.extractfile(member) as source, target.open("xb") as handle:
                    shutil.copyfileobj(source, handle)
                    os.fchmod(handle.fileno(), member.mode)
            else:
                raise SystemExit("Unexpected archive member.")
        # tarfile stops at the first zero block. Drain through age's final tag.
        if archive.fileobj.read(512) != bytes(512) or archive.fileobj.read(1):
            raise SystemExit("Expected a complete BusyBox archive.")


def check_key(root, reference):
    if not re.fullmatch(r"file:[0-9a-f]{32}", reference):
        raise SystemExit("Unexpected PDS key reference.")
    path = root / "keys" / (reference.removeprefix("file:") + ".key")
    if path.stat().st_size != 56 or not re.fullmatch(P256_KEY + b"|" + K256_KEY, path.read_bytes()):
        raise SystemExit("Invalid PDS key file.")


def database(path):
    # immutable=1 would silently skip committed transactions in a copied WAL.
    return closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True))


def check_state(root, *, allow_empty):
    for path in root.rglob("*.sqlite"):
        if not path.is_file():
            raise SystemExit("Expected a SQLite file.")
        with database(path) as db:
            if not path.stat().st_size or db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
                raise SystemExit("SQLite integrity check failed.")
    with database(root / "accounts.sqlite") as db:
        row = db.execute("SELECT value FROM pds_setting WHERE key='pds_signing_key_ref'").fetchone()
        if not row:
            raise SystemExit("Missing issuer key reference.")
        check_key(root, row[0])
        if not allow_empty and not db.execute("SELECT 1 FROM account LIMIT 1").fetchone():
            raise SystemExit("No accounts found. Use --allow-empty only for an initialized test host.")
        accounts = db.execute("""
            SELECT did, signing_key_ref, rotation_key_ref, kem_key_ref, pds_managed_rotation FROM account
        """)
        for did, signing, rotation, kem, managed in accounts:
            check_key(root, signing)
            if managed or rotation is not None:
                check_key(root, rotation)
            check_key(root, kem)
            filename = hashlib.sha256(did.encode()).hexdigest() + ".sqlite"
            with database(root / "actors" / filename) as actor:
                if not actor.execute("SELECT 1 FROM commit_obj LIMIT 1").fetchone():
                    raise SystemExit("Missing actor repository.")
                if actor.execute(
                    "SELECT 1 FROM repo_blob WHERE external OR size != length(data) LIMIT 1"
                ).fetchone():
                    raise SystemExit("Missing local blob data.")
                missing = actor.execute("""
                    SELECT 1 FROM (
                        SELECT blob_cid FROM repo_blob_ref UNION ALL SELECT blob_cid FROM space_blob_ref
                    ) AS ref WHERE NOT EXISTS (SELECT 1 FROM repo_blob WHERE cid = ref.blob_cid) LIMIT 1
                """)
                if missing.fetchone():
                    raise SystemExit("Missing referenced blob.")


def restore(args):
    if args.output.resolve().is_relative_to(args.backup.resolve()):
        raise SystemExit("Keep plaintext out of the backup directory.")
    decrypt = ["age", "--decrypt", "--identity", args.identity]
    with (args.backup / KEYS).open("rb") as keys:
        if os.fstat(keys.fileno()).st_size > 64 * 1024:
            raise SystemExit("Unexpectedly large encrypted key file.")
        payload = json.loads(subprocess.check_output(decrypt, stdin=keys))
    data = {field: payload["data"][field] for field in KEY_FIELDS}
    check_keys(data)
    scratch = args.output.resolve() / ".checking"
    with (args.backup / STATE).open("rb") as source:
        if payload["state_sha256"] != digest(source):
            raise SystemExit("Wrong or damaged state archive.")
        source.seek(0)
        with subprocess.Popen(decrypt, stdin=source, stdout=subprocess.PIPE) as age:
            with age.stdout:
                extract(age.stdout, scratch)
            if age.wait():
                raise SystemExit("State decryption failed.")
    check_state(scratch, allow_empty=args.allow_empty)
    secret = {
        "apiVersion": "v1",
        "kind": "Secret",
        "type": "Opaque",
        "data": data,
        "metadata": {"name": SECRET, "namespace": "motet"},
    }
    with (args.output / "keys.json").open("x") as handle:
        json.dump(secret, handle)
    scratch.rename(args.output / "state")
    return "Offline checks passed. Check the restored PDS identity, sign-in, repo and blobs separately."


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new directory outside the checkout")
    commands = parser.add_subparsers(required=True)
    save = commands.add_parser("backup")
    save.set_defaults(action=backup)
    save.add_argument("--kubeconfig", type=Path, required=True)
    save.add_argument("--recipient", required=True, help="public age recipient")
    load = commands.add_parser("restore")
    load.set_defaults(action=restore)
    load.add_argument("--backup", type=Path, required=True)
    load.add_argument("--identity", required=True, help="path to age identity")
    load.add_argument("--allow-empty", action="store_true", help="permit a test host with no accounts")
    args = parser.parse_args()
    try:
        with destination(args.output):
            message = args.action(args)
        print(message)
    except (
        OSError,
        ValueError,
        TypeError,
        KeyError,
        sqlite3.Error,
        tarfile.TarError,
        subprocess.SubprocessError,
    ):
        # Exception messages can contain key material, DIDs and filenames.
        raise SystemExit(
            "Recovery command failed. Check paths, permissions, inputs and storage."
        ) from None


if __name__ == "__main__":
    main()
