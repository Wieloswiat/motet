"""Provision one new protected archive on kourai-ovh. Never replace existing state."""

import argparse
import base64
import hashlib
import json
import secrets
import subprocess
from pathlib import Path

NAME = "motet-protected-store"
BUCKET = "motet-protected"
JOB = f"{NAME}-directory"


def new_archive():
    access = secrets.token_hex(10)
    secret = secrets.token_hex(32)
    client = {
        "endpoint": "http://127.0.0.1:8334",
        "allowHttp": True,
        "region": "us-east-1",
        "bucket": BUCKET,
        "accessKeyId": access,
        "secretAccessKey": secret,
        "masterKeyFile": "master.raw",
        "namespaceFile": "namespace.raw",
    }
    principal = {
        "name": "appview-protected",
        "credentials": [{"accessKey": access, "secretKey": secret}],
        "actions": [f"{action}:{BUCKET}" for action in ("Read", "Write", "List")],
    }
    # stage.sh checks these exact bytes, in this order, before opening the volume.
    fields = {
        "master.raw": secrets.token_bytes(32),
        "namespace.raw": secrets.token_bytes(32),
        "archive.json": json.dumps(client).encode(),
        "s3.json": json.dumps({"identities": [principal]}).encode(),
    }
    fingerprint = hashlib.sha256(b"".join(fields.values())).hexdigest()
    return fingerprint, {
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {"name": NAME, "namespace": "motet"},
        "type": "Opaque",
        "immutable": True,
        "data": {key: base64.b64encode(value).decode() for key, value in fields.items()},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kubeconfig", required=True, type=Path)
    args = parser.parse_args()
    if not args.kubeconfig.is_file():
        raise SystemExit("Specify the OVH kubeconfig file.")
    kubectl = ["kubectl", "--kubeconfig", args.kubeconfig]
    addresses = subprocess.check_output(
        [*kubectl, "get", "node/kourai-ovh", "-o", "jsonpath={.status.addresses[*].address}"], text=True
    )
    if "51.77.216.114" not in addresses.split():
        raise SystemExit("Unexpected node address; check the OVH kubeconfig.")
    for namespace, resource in (
        ("motet", f"secret/{NAME}"),
        ("motet", f"pvc/{NAME}"),
        ("motet", f"pv/{NAME}"),
        ("motet-release", f"job/{JOB}"),
    ):
        if subprocess.check_output(
            [*kubectl, "-n", namespace, "get", resource, "--ignore-not-found", "-o", "name"]
        ):
            raise SystemExit(f"Found {resource}; preserve existing state and recover its original keys.")

    fingerprint, secret = new_archive()
    template = Path(__file__).with_name("prepare-volume.yaml").read_text()
    subprocess.run(
        [*kubectl, "create", "-f", "-"],
        input=template.replace("FINGERPRINT", fingerprint),
        text=True,
        check=True,
    )
    subprocess.run(
        [
            *kubectl,
            "-n",
            "motet-release",
            "wait",
            "--for=condition=complete",
            "--timeout=135s",
            f"job/{JOB}",
        ],
        check=True,
    )
    # Neither a failed kubectl validation nor a server error may print the payload.
    result = subprocess.run(
        [*kubectl, "create", "-f", "-"],
        input=json.dumps(secret).encode(),
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=False,
    )
    if result.returncode:
        raise SystemExit("Secret creation unconfirmed. Stop and inspect the installation; do not retry.")
    print(f"Created motet/{NAME}. This installation has no off-node backup.")


if __name__ == "__main__":
    main()
