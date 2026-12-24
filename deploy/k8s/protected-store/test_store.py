"""Offline BusyBox checks. Use disposable files only; never contact Kubernetes."""

import base64
import json
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path

import bootstrap


class ProtectedVolume(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.source = root / "input"
        self.state = root / "state"
        self.client = root / "client"
        self.source.mkdir()
        (self.state / "weed").mkdir(parents=True)
        self.client.mkdir()
        fingerprint, manifest = bootstrap.new_archive()
        (self.state / "binding").write_text(fingerprint + "\n")
        for name, value in manifest["data"].items():
            target = self.source / name
            target.write_bytes(base64.b64decode(value, validate=True))
            target.chmod(0o440)

    def stage(self):
        script = Path(__file__).with_name("stage.sh")
        return subprocess.run(
            ["busybox", "sh", script, self.source, self.state, self.client],
            check=False,
            capture_output=True,
        )

    def test_group_readable_projection_becomes_owner_only_without_changing_the_archive(self):
        result = self.stage()
        self.assertEqual(result.returncode, 0, result.stderr)
        config = json.loads((self.client / "archive.json").read_bytes())
        master = self.client / config["masterKeyFile"]
        namespace = self.client / config["namespaceFile"]
        self.assertNotEqual(master.read_bytes(), namespace.read_bytes())
        for path in (master, namespace):
            self.assertEqual(path.stat().st_size, 32)
            self.assertEqual(path.read_bytes(), (self.source / path.name).read_bytes())
        for path in (master, namespace, self.client / "archive.json"):
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)

    def test_mixed_credentials_cannot_open_an_existing_archive_or_replace_its_binding(self):
        self.assertEqual(self.stage().returncode, 0)
        binding = (self.state / "binding").read_bytes()
        _, other = bootstrap.new_archive()
        for name, data in other["data"].items():
            with self.subTest(field=name):
                field = self.source / name
                original = field.read_bytes()
                field.chmod(0o600)
                field.write_bytes(base64.b64decode(data))
                self.assertNotEqual(self.stage().returncode, 0)
                self.assertEqual((self.state / "binding").read_bytes(), binding)
                if (self.client / name).exists():
                    self.assertEqual((self.client / name).read_bytes(), original)
                field.write_bytes(original)


if __name__ == "__main__":
    unittest.main()
