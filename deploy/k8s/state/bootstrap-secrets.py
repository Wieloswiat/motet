"""Create state and application credentials before first deployment."""

import argparse
import base64
import json
import secrets
import subprocess


P256_ORDER = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551


def encoded_key():
    return base64.b64encode(secrets.token_bytes(32)).decode("ascii")


def signing_key():
    scalar = 1 + secrets.randbelow(P256_ORDER - 1)
    return base64.b64encode(scalar.to_bytes(32, "big")).decode("ascii")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kubeconfig", required=True)
    args = parser.parse_args()
    kubectl = ["kubectl", "--kubeconfig", args.kubeconfig]

    def get(namespace, resource, name, output="name"):
        return subprocess.check_output(
            [*kubectl, "-n", namespace, "get", resource, name,
             "--ignore-not-found", "-o", output],
            text=True,
        ).strip()

    def create(namespace, name, values):
        secret = {
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {"name": name, "namespace": namespace},
            "type": "Opaque",
            "stringData": values,
        }
        subprocess.run(
            [*kubectl, "create", "-f", "-"],
            input=json.dumps(secret),
            text=True,
            check=True,
        )

    def read_secret(namespace, name, key):
        encoded = get(namespace, "secret", name, f"jsonpath={{.data.{key}}}")
        value = base64.b64decode(encoded, validate=True).decode("ascii")
        if not value:
            raise SystemExit(f"{namespace}/{name} is missing {key}.")
        return value

    for namespace in ("motet", "motet-tap"):
        if not get(namespace, "namespace", namespace):
            raise SystemExit(f"Apply the {namespace} namespace before bootstrapping secrets.")

    names = (
        "motet-postgres-admin", "motet-postgres", "motet-tap-db",
        "motet-appview-s3", "motet-tenor-s3",
        "motet-appview-keys", "motet-tenor-keys", "motet-tap-auth",
    )
    missing = {name for name in names if not get("motet", "secret", name)}
    if missing and any(
        get("motet", resource, name)
        for resource in ("pvc", "pv")
        for name in ("motet-postgres", "motet-seaweedfs")
    ):
        raise SystemExit(
            "State volumes already exist: restore missing credentials from backup, "
            "do not generate new ones against existing state."
        )
    for name in names:
        if name not in missing:
            continue
        password = secrets.token_hex(32)
        if name == "motet-postgres":
            values = {
                "password": password,
                "database-url": f"postgres://motet:{password}@postgres/motet",
            }
        elif name.endswith("-s3"):
            values = {"access-key": secrets.token_hex(10), "secret-key": password}
        elif name == "motet-appview-keys":
            values = {
                "oauth-signing-key": signing_key(),
                "session-key": encoded_key(),
            }
        elif name == "motet-tenor-keys":
            values = {"master-key": encoded_key()}
        elif name == "motet-tap-auth":
            values = {"admin-password": password}
        else:
            values = {"password": password}
        create("motet", name, values)

    if not get("motet-tap", "secret", "motet-tap-db"):
        password = read_secret("motet", "motet-tap-db", "password")
        if len(password) != 64 or any(c not in "0123456789abcdef" for c in password):
            raise SystemExit("motet/motet-tap-db has no valid bootstrap password.")
        url = f"postgres://tap:{password}@postgres.motet.svc.cluster.local/tap"
        create("motet-tap", "motet-tap-db", {"database-url": url})

    password = read_secret("motet", "motet-tap-auth", "admin-password")
    if not get("motet-tap", "secret", "motet-tap-auth"):
        create("motet-tap", "motet-tap-auth", {"admin-password": password})
    elif read_secret("motet-tap", "motet-tap-auth", "admin-password") != password:
        raise SystemExit("The two motet-tap-auth Secrets differ; restore the matching values.")


if __name__ == "__main__":
    main()
