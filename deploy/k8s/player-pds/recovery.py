"""Capture the stopped Motet player PDS or check a recovery copy offline."""

import base64
import hashlib
import json
import re
import sqlite3
import sys
from contextlib import closing
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "state"))
import recovery_common as cold

destination = cold.destination

PDS = "motet-player-pds"
READER = f"{PDS}-backup"
SECRET = f"{PDS}-keys"
KEY_FIELDS = ("PDS_ADMIN_PASSWORD", "PDS_JWT_SECRET", "PDS_PLC_ROTATION_KEY_PRIVATE")
P256_KEY = rb"did:key:z42[tu][1-9A-HJ-NP-Za-km-z]{44}"
K256_KEY = rb"did:key:z3vL[1-9A-HJ-NP-Za-km-z]{44}"


def require_stopped(deployment, pods):
    return cold.require_stopped(deployment, pods, PDS, READER)


def check_keys(data):
    password, jwt, rotation = [base64.b64decode(data[field], validate=True) for field in KEY_FIELDS]
    if not (
        re.fullmatch(rb"[0-9a-f]{64}", password)
        and re.fullmatch(rb"[0-9a-f]{64}", jwt)
        and re.fullmatch(P256_KEY, rotation)
    ):
        raise SystemExit("Incomplete or unexpected bootstrap keys.")


def capture(directory, recipient, source, snapshot):
    return cold.capture(directory, recipient, {"state": source}, snapshot, check_keys)


def backup(args):
    cluster = cold.Cluster(args.kubeconfig)

    def snapshot():
        guard = require_stopped(cluster.get(f"deployment/{PDS}"), cluster.get("pods"))
        secret = cluster.get(f"secret/{SECRET}")
        return guard, {key: secret["data"][key] for key in KEY_FIELDS}

    source = cluster.tar(READER, "reader", "test -s accounts.sqlite; test -d keys")
    return capture(args.output, args.recipient, source, snapshot)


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
    payload = cold.read_keys(args)
    data = {field: payload["data"][field] for field in KEY_FIELDS}
    check_keys(data)
    scratch = args.output.resolve() / ".checking"
    cold.restore_volume(args, payload, "state", scratch)
    check_state(scratch, allow_empty=args.allow_empty)
    with (args.output / "keys.json").open("x") as handle:
        json.dump(cold.secret("motet", SECRET, data), handle)
    scratch.rename(args.output / "state")
    return "Offline checks passed. Check the restored PDS identity, sign-in, repo and blobs separately."


if __name__ == "__main__":
    cold.run(__doc__, backup, restore, allow_empty=True)
