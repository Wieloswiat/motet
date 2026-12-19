"""Operator-only cold backups. Never print Secret data or archive members."""

import argparse
import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import tarfile
from contextlib import contextmanager
from pathlib import Path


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


class Cluster:
    def __init__(self, kubeconfig):
        if not kubeconfig.is_file():
            raise SystemExit("Specify the OVH kubeconfig file.")
        self.cmd = ["kubectl", "--kubeconfig", kubeconfig]

    def get(self, resource, namespace="motet"):
        return json.loads(
            subprocess.check_output([*self.cmd, "-n", namespace, "get", resource, "-o", "json"])
        )

    def tar(self, pod, container, preflight):
        return [
            *self.cmd,
            "-n",
            "motet",
            "exec",
            pod,
            "-c",
            container,
            "--",
            "sh",
            "-ec",
            f"cd /state; {preflight}; exec tar -cf - .",
        ]


def require_stopped(deployment, pods, claim_name, reader_name, container_name=None):
    if deployment["spec"]["replicas"] != 0:
        raise SystemExit("Stop the writer before capture.")
    reader = None
    for pod in pods["items"]:
        for volume in pod["spec"].get("volumes", []):
            claim = volume.get("persistentVolumeClaim", {})
            if claim.get("claimName") != claim_name:
                continue
            if pod["metadata"]["name"] != reader_name or not claim.get("readOnly"):
                raise SystemExit("Another pod still holds the claim.")
            if pod["spec"]["nodeName"] != "kourai-ovh" or pod["status"]["phase"] != "Running":
                raise SystemExit("The reader must be running on kourai-ovh.")
            containers = pod["spec"]["containers"]
            if container_name is None and len(containers) != 1:
                raise SystemExit("Expected a single reader container.")
            if not any(
                mount["name"] == volume["name"]
                and mount["mountPath"] == "/state"
                and mount.get("readOnly")
                for container in containers
                if container_name is None or container["name"] == container_name
                for mount in container["volumeMounts"]
            ):
                raise SystemExit("The reader must mount the stopped claim read-only at /state.")
            reader = pod["metadata"]["uid"]
    if not reader:
        raise SystemExit("Create the read-only backup pod first.")
    return deployment["metadata"]["uid"], deployment["metadata"]["generation"], reader


def digest(handle):
    return hashlib.file_digest(handle, "sha256").hexdigest()


def capture(directory, recipient, sources, snapshot, validate):
    guard, data = snapshot()
    validate(data)
    encrypt = ["age", "--encrypt", "--recipient", recipient]
    payload = {"data": data}
    for name, source in sources.items():
        state = directory / f"{name}.tar.age"
        # age can successfully encrypt a short stream when tar or kubectl fails.
        with state.open("xb") as archive, subprocess.Popen(source, stdout=subprocess.PIPE) as reader:
            with reader.stdout:
                subprocess.run(encrypt, stdin=reader.stdout, stdout=archive, check=True)
            if reader.wait():
                raise SystemExit("Reading the stopped volume failed.")
            os.fsync(archive.fileno())
        with state.open("rb") as archive:
            payload[f"{name}_sha256"] = digest(archive)
    if snapshot() != (guard, data):
        raise SystemExit("The deployment, reader or keys changed during capture.")
    with (directory / "keys.json.age").open("xb") as keys:
        subprocess.run(encrypt, input=json.dumps(payload).encode(), stdout=keys, check=True)
        os.fsync(keys.fileno())
    return "Encrypted candidate only. Check it with restore before relying on it."


def extract(stream, root):
    # These stores use only ordinary files and directories. Never follow links,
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


def read_keys(args):
    if args.output.resolve().is_relative_to(args.backup.resolve()):
        raise SystemExit("Keep plaintext out of the backup directory.")
    decrypt = ["age", "--decrypt", "--identity", args.identity]
    with (args.backup / "keys.json.age").open("rb") as keys:
        if os.fstat(keys.fileno()).st_size > 64 * 1024:
            raise SystemExit("Unexpectedly large encrypted key file.")
        return json.loads(subprocess.check_output(decrypt, stdin=keys))


def restore_volume(args, payload, name, scratch):
    decrypt = ["age", "--decrypt", "--identity", args.identity]
    with (args.backup / f"{name}.tar.age").open("rb") as source:
        if payload[f"{name}_sha256"] != digest(source):
            raise SystemExit("Wrong or damaged state archive.")
        source.seek(0)
        with subprocess.Popen(decrypt, stdin=source, stdout=subprocess.PIPE) as age:
            with age.stdout:
                extract(age.stdout, scratch)
            if age.wait():
                raise SystemExit("State decryption failed.")


def secret(namespace, name, data):
    return {
        "apiVersion": "v1",
        "kind": "Secret",
        "type": "Opaque",
        "data": data,
        "metadata": {"name": name, "namespace": namespace},
    }


def run(description, backup, restore, *, allow_empty=False):
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=description)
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
    if allow_empty:
        load.add_argument(
            "--allow-empty", action="store_true", help="permit a test host with no accounts"
        )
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
