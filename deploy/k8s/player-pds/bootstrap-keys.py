"""Create the player PDS Secret only after backing it up to an age recipient."""

import argparse
import json
import os
from pathlib import Path
import secrets
import subprocess


NAMESPACE = "motet"
PDS = "motet-player-pds"
SECRET = f"{PDS}-keys"
DIRECTORY_JOB = f"{PDS}-directory"
P256_ORDER = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551
BASE58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def plc_rotation_key():
    scalar = 1 + secrets.randbelow(P256_ORDER - 1)
    # The pinned PDS expects a private did:key: p256-priv (0x1306) as a
    # varint, then the 32-byte big-endian scalar, encoded in base58btc.
    raw = b"\x86\x26" + scalar.to_bytes(32, "big")
    value = int.from_bytes(raw, "big")
    digits = []
    while value:
        value, digit = divmod(value, len(BASE58))
        digits.append(BASE58[digit])
    return "did:key:z" + "".join(reversed(digits))


def backup_to(backup, recipient, payload):
    encrypted = subprocess.run(
        ["age", "--encrypt", "--recipient", recipient],
        input=payload,
        stdout=subprocess.PIPE,
    )
    if encrypted.returncode:
        raise SystemExit("age encryption failed; no Secret was created.")

    fd = os.open(backup, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as handle:
        handle.write(encrypted.stdout)
        handle.flush()
        os.fsync(handle.fileno())
    fd = os.open(backup.parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kubeconfig", required=True)
    parser.add_argument("--recipient", required=True, help="public age recipient")
    parser.add_argument("--backup", type=Path, required=True, help="new .age file outside the checkout")
    args = parser.parse_args()

    backup = args.backup.expanduser().absolute()
    checkout = Path(__file__).resolve().parents[3]
    if backup.resolve().is_relative_to(checkout):
        raise SystemExit("Keep the encrypted backup outside the checkout.")
    if backup.exists() or backup.is_symlink():
        raise SystemExit("Backup already exists; recover it rather than generating new keys.")
    kubectl = ["kubectl", "--kubeconfig", args.kubeconfig]

    def get(namespace, resource, name, output="name"):
        return subprocess.check_output(
            [*kubectl, "-n", namespace, "get", resource, name,
             "--ignore-not-found", "-o", output],
            text=True,
        ).strip()

    if get(NAMESPACE, "secret", SECRET):
        raise SystemExit(f"{NAMESPACE}/{SECRET} already exists; no keys were generated.")
    if any(get(NAMESPACE, resource, PDS) for resource in ("pv", "pvc", "deployment")):
        raise SystemExit("Player PDS state exists; restore its original Secret instead.")
    if get("motet-release", "job", DIRECTORY_JOB, "jsonpath={.status.succeeded}") != "1":
        raise SystemExit(f"Complete job/{DIRECTORY_JOB} before bootstrapping keys.")

    payload = json.dumps({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {"name": SECRET, "namespace": NAMESPACE},
        "type": "Opaque",
        "stringData": {
            "PDS_JWT_SECRET": secrets.token_hex(32),
            "PDS_ADMIN_PASSWORD": secrets.token_hex(32),
            "PDS_PLC_ROTATION_KEY_PRIVATE": plc_rotation_key(),
        },
    }).encode("utf-8")
    backup_to(backup, args.recipient, payload)
    print(f"Encrypted recovery copy saved to {backup}.", flush=True)

    result = subprocess.run(
        [*kubectl, "create", "-f", "-"],
        input=payload,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    if result.returncode:
        raise SystemExit(
            "Secret creation was not confirmed. Check its name only; if absent, "
            "decrypt the recovery copy straight into kubectl create -f -."
        )
    print(f"Created {NAMESPACE}/{SECRET}.")


if __name__ == "__main__":
    main()
