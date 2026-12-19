"""Offline state recovery drills. initdb writes a fixture but no service starts."""

import base64
import filecmp
import json
import secrets
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import recovery_common as cold
import state_recovery


def encoded(data):
    return base64.b64encode(data).decode()


def credentials():
    app = secrets.token_hex(32)
    tap = secrets.token_hex(32)
    admin = secrets.token_hex(32)
    values = {
        "motet/motet-postgres-admin": {"password": secrets.token_hex(32)},
        "motet/motet-postgres": {
            "password": app,
            "database-url": f"postgres://motet:{app}@postgres/motet",
        },
        "motet/motet-tap-db": {"password": tap},
        "motet-tap/motet-tap-db": {
            "database-url": f"postgres://tap:{tap}@postgres.motet.svc.cluster.local/tap"
        },
        "motet/motet-tap-auth": {"admin-password": admin},
        "motet-tap/motet-tap-auth": {"admin-password": admin},
        "motet/motet-appview-keys": {
            "oauth-signing-key": encoded(secrets.token_bytes(32)),
            "session-key": encoded(secrets.token_bytes(32)),
        },
        "motet/motet-tenor-keys": {"master-key": encoded(secrets.token_bytes(32))},
    }
    for user in ("appview", "tenor"):
        values[f"motet/motet-{user}-s3"] = {
            "access-key": secrets.token_hex(10),
            "secret-key": secrets.token_hex(32),
        }
    return {path: {k: encoded(v.encode()) for k, v in fields.items()} for path, fields in values.items()}


def filer_fixture(root):
    for number in range(8):
        path = root / "filerldb2" / f"{number:02}"
        path.mkdir(parents=True)
        (path / "CURRENT").write_text("MANIFEST-000007\n")
        (path / "MANIFEST-000007").write_bytes(secrets.token_bytes(256))
        (path / "000008.ldb").write_bytes(secrets.token_bytes(1024))
    for extension in ("dat", "idx"):
        (root / f"motet-tenor_3.{extension}").write_bytes(secrets.token_bytes(512))


class StateRecovery(unittest.TestCase):
    def test_round_trip_keeps_pg_wal_filer_data_and_both_namespaces(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            pgdata = root / "postgres/18/docker"
            pgdata.mkdir(parents=True)
            subprocess.run(
                [
                    "initdb",
                    "-D",
                    pgdata,
                    "--no-sync",
                    "--locale=C",
                    "--auth-local=peer",
                    "--auth-host=reject",
                ],
                check=True,
                stdout=subprocess.DEVNULL,
            )
            filer_fixture(root / "seaweedfs")
            sources = {
                store: ["busybox", "tar", "-C", root / store, "-cf", "-", "."]
                for store in ("postgres", "seaweedfs")
            }
            identity = root / "identity"
            subprocess.run(["age-keygen", "-o", identity], check=True, stderr=subprocess.PIPE)
            recipient = subprocess.check_output(["age-keygen", "-y", identity], text=True).strip()
            data = credentials()
            backup = root / "backup"
            with cold.destination(backup):
                cold.capture(backup, recipient, sources, lambda: (1, data), state_recovery.check_secrets)
            destination = root / "restore"

            def restore(output):
                return subprocess.run(
                    [
                        sys.executable,
                        "-B",
                        state_recovery.__file__,
                        "--output",
                        output,
                        "restore",
                        "--backup",
                        backup,
                        "--identity",
                        identity,
                    ],
                    check=False,
                    capture_output=True,
                )

            result = restore(destination)
            self.assertEqual(result.returncode, 0, result.stderr)
            recovered = destination / "state"
            for source in (root / "seaweedfs", pgdata / "pg_wal"):
                for path in source.rglob("*"):
                    if path.is_file():
                        self.assertTrue(
                            filecmp.cmp(recovered / path.relative_to(root), path, shallow=False)
                        )
            items = json.loads((recovered / "keys.json").read_bytes())["items"]
            restored = {
                item["metadata"]["namespace"] + "/" + item["metadata"]["name"]: item["data"]
                for item in items
            }
            self.assertEqual(restored, data)
            # Unchanged file size and names alone cannot attest to intact pages.
            with (recovered / "postgres/18/docker/global/1262").open("r+b") as catalog:
                catalog.seek(100)
                original = catalog.read(1)[0]
                catalog.seek(100)
                catalog.write(bytes([original ^ 1]))
            with self.assertRaises(SystemExit):
                state_recovery.check_postgres(recovered / "postgres")
            # A damaged second volume must not leave the first ready to install.
            (backup / "seaweedfs.tar.age").write_bytes(b"truncated")
            self.assertNotEqual(restore(root / "incomplete").returncode, 0)
            self.assertFalse((root / "incomplete").exists())

    def test_volume_data_alone_cannot_replace_the_filer_manifest(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            filer_fixture(root)
            (root / "filerldb2/06/MANIFEST-000007").write_bytes(b"")
            with self.assertRaises(SystemExit):
                state_recovery.check_seaweedfs(root)

    def test_missing_tenor_master_key_or_mismatched_tap_credentials_block_capture(self):
        data = credentials()
        del data["motet/motet-tenor-keys"]["master-key"]
        with self.assertRaises(SystemExit):
            state_recovery.check_secrets(data)
        data = credentials()
        data["motet-tap/motet-tap-db"] = credentials()["motet-tap/motet-tap-db"]
        with self.assertRaises(SystemExit):
            state_recovery.check_secrets(data)


if __name__ == "__main__":
    unittest.main()
