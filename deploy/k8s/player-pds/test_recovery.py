"""Disposable PDS recovery drills. No kubeconfig or running services needed."""

import base64
import hashlib
import json
import runpy
import secrets
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from contextlib import closing
from pathlib import Path

import recovery

new_key = runpy.run_path(str(Path(__file__).with_name("bootstrap-keys.py")))["plc_rotation_key"]


class Recovery(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.identity = root / "identity"
        subprocess.run(["age-keygen", "-o", self.identity], check=True, stderr=subprocess.PIPE)
        self.recipient = subprocess.check_output(["age-keygen", "-y", self.identity], text=True).strip()
        self.candidate = root / "backup"
        self.output = root / "restore"
        self.keys = {
            key: base64.b64encode(value.encode()).decode()
            for key, value in {
                "PDS_ADMIN_PASSWORD": secrets.token_hex(32),
                "PDS_JWT_SECRET": secrets.token_hex(32),
                "PDS_PLC_ROTATION_KEY_PRIVATE": new_key(),
            }.items()
        }
        self.state = root / "source"
        (self.state / "keys").mkdir(parents=True)
        (self.state / "actors").mkdir()
        refs = []
        for _ in range(4):
            name = secrets.token_hex(16)
            refs.append(f"file:{name}")
            path = self.state / "keys" / f"{name}.key"
            path.write_text(new_key())
            path.chmod(0o600)
        self.issuer = self.state / "keys" / f"{refs[0][5:]}.key"
        did = "did:plc:disposable"
        with closing(sqlite3.connect(self.state / "accounts.sqlite")) as db:
            db.execute("CREATE TABLE pds_setting (key, value)")
            db.execute("INSERT INTO pds_setting VALUES ('pds_signing_key_ref', ?)", refs[:1])
            db.execute(
                "CREATE TABLE account (did, signing_key_ref, rotation_key_ref, kem_key_ref, pds_managed_rotation)"
            )
            db.execute("INSERT INTO account VALUES (?, ?, ?, ?, 1)", (did, *refs[1:]))
            db.commit()
        self.actor = self.state / "actors" / (hashlib.sha256(did.encode()).hexdigest() + ".sqlite")
        self.blob = secrets.token_bytes(128_000)
        # Leave committed data in the WAL with no concurrent writer.
        db = sqlite3.connect(self.actor)
        self.addCleanup(db.close)
        db.executescript("""
            PRAGMA journal_mode=WAL;
            CREATE TABLE commit_obj (cid);
            INSERT INTO commit_obj VALUES ('head');
            CREATE TABLE repo_blob (cid, size, data, external);
            CREATE TABLE repo_blob_ref (blob_cid);
            CREATE TABLE space_blob_ref (blob_cid);
            INSERT INTO space_blob_ref VALUES ('photo');
        """)
        db.execute("INSERT INTO repo_blob VALUES ('photo', ?, ?, 0)", (len(self.blob), self.blob))
        db.commit()
        self.tar = ["busybox", "tar", "-C", self.state, "-cf", "-", "."]

    def capture(self):
        with recovery.destination(self.candidate):
            recovery.capture(self.candidate, self.recipient, self.tar, lambda: (1, self.keys))

    def restore(self, *options, success=False):
        result = subprocess.run(
            [
                sys.executable,
                "-B",
                recovery.__file__,
                "--output",
                self.output,
                "restore",
                "--backup",
                self.candidate,
                "--identity",
                self.identity,
                *options,
            ],
            capture_output=True,
            check=False,
        )
        self.assertEqual(result.returncode == 0, success, result.stderr)

    def test_round_trip_preserves_issuer_account_secret_and_wal_only_private_blob(self):
        self.capture()
        self.restore(success=True)
        self.assertEqual((self.output / "keys.json").stat().st_mode & 0o777, 0o600)
        self.assertEqual(json.loads((self.output / "keys.json").read_bytes())["data"], self.keys)
        restored = self.output / "state"
        for src in (self.state / "keys").iterdir():
            self.assertEqual((restored / "keys" / src.name).read_bytes(), src.read_bytes())
        with closing(sqlite3.connect(restored / "actors" / self.actor.name)) as actor:
            self.assertEqual(actor.execute("SELECT data FROM repo_blob").fetchone(), (self.blob,))

    def test_retry_cannot_overwrite_existing_backup_or_restore(self):
        self.capture()
        with self.assertRaises(FileExistsError):
            self.capture()
        self.restore(success=True)
        sentinel = self.output / "keys.json"
        sentinel.write_bytes(b"keep")
        self.restore()
        self.assertEqual(sentinel.read_bytes(), b"keep")

    def test_ciphertext_from_different_capture_cannot_be_paired_with_old_keys(self):
        self.capture()
        previous = (self.candidate / "keys.json.age").read_bytes()
        self.candidate = self.candidate.with_name("second")
        self.capture()
        (self.candidate / "keys.json.age").write_bytes(previous)
        self.restore()
        self.assertFalse(self.output.exists())

    def test_producer_failure_and_writer_restart_discard_even_encryptable_streams(self):
        with self.assertRaises(SystemExit), recovery.destination(self.candidate):
            recovery.capture(
                self.candidate,
                self.recipient,
                [sys.executable, "-c", "print(1); exit(1)"],
                lambda: (1, self.keys),
            )
        self.assertFalse(self.candidate.exists())
        epochs = iter([1, 2])
        with self.assertRaises(SystemExit), recovery.destination(self.candidate):
            recovery.capture(self.candidate, self.recipient, self.tar, lambda: (next(epochs), self.keys))
        self.assertFalse(self.candidate.exists())

    def test_empty_account_directory_cannot_pass_as_a_populated_store(self):
        with closing(sqlite3.connect(self.state / "accounts.sqlite")) as db:
            db.execute("DELETE FROM account")
            db.commit()
        self.capture()
        self.restore()
        self.restore("--allow-empty", success=True)

    def test_missing_private_blob_fails_even_when_sqlite_integrity_passes(self):
        with closing(sqlite3.connect(self.actor)) as db:
            db.execute("DELETE FROM repo_blob")
            db.commit()
        self.capture()
        self.restore()
        self.assertFalse(self.output.exists())

    def test_missing_issuer_key_blocks_silent_signing_identity_change(self):
        self.issuer.unlink()
        self.capture()
        self.restore()
        self.assertFalse(self.output.exists())

    def test_corrupt_extra_database_cannot_hide_behind_healthy_accounts(self):
        (self.state / "extra.sqlite").write_bytes(b"corrupt")
        self.capture()
        self.restore()
        self.assertFalse(self.output.exists())

    def test_archive_cannot_install_a_link_outside_the_restore(self):
        (self.state / "redirect").symlink_to(self.identity)
        self.capture()
        self.restore()
        self.assertFalse(self.output.exists())


class StoppedWriter(unittest.TestCase):
    def test_zero_replicas_is_not_enough_while_a_terminating_pod_holds_the_claim(self):
        deployment = {"metadata": {"uid": "pds", "generation": 3}, "spec": {"replicas": 0}}
        volume = {"name": "state", "persistentVolumeClaim": {"claimName": "motet-player-pds"}}
        mounted = {"name": "state", "mountPath": "/state", "readOnly": True}
        reader = {
            "metadata": {"name": "motet-player-pds-backup", "uid": "reader"},
            "status": {"phase": "Running"},
            "spec": {
                "nodeName": "kourai-ovh",
                "containers": [{"volumeMounts": [mounted]}],
                "volumes": [
                    {
                        "name": "state",
                        "persistentVolumeClaim": {
                            "claimName": "motet-player-pds",
                            "readOnly": True,
                        },
                    }
                ],
            },
        }
        writer = {"metadata": {"name": "pds-1"}, "spec": {"volumes": [volume]}}
        recovery.require_stopped(deployment, {"items": [reader]})
        with self.assertRaises(SystemExit):
            recovery.require_stopped(deployment, {"items": [reader, writer]})


if __name__ == "__main__":
    unittest.main()
