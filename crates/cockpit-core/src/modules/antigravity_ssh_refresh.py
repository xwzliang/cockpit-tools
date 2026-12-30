"""Check that a background update still targets the last synced login."""

import base64
import hashlib
import json
import re
import sys
from datetime import datetime
from pathlib import Path


SKIPPED = 10
TOKEN_FILE = "jetski-standalone-oauth-token"
CLI_TOKEN_FILE = "antigravity-cli/antigravity-oauth-token"


def read_token(payload):
    document = json.loads(payload)
    token = document.get("token")
    if document.get("auth_method") != "consumer" or not isinstance(token, dict):
        raise ValueError("Unexpected credential format")
    if not all(isinstance(token.get(key), str) and token[key] for key in
               ("refresh_token", "access_token", "expiry")):
        raise ValueError("Incomplete credential")
    return token


def expires_at(token):
    value = re.sub(r"(\.\d{6})\d+", r"\1", token["expiry"])
    return datetime.fromisoformat(value.replace("Z", "+00:00"))


def may_refresh_keyring(stored, previous, incoming):
    """Keep another login or a newer credential already obtained by this host."""
    try:
        current, old, new = map(read_token, (stored, previous, incoming))
        if current["refresh_token"] == new["refresh_token"] and current["access_token"] == new["access_token"]:
            return expires_at(current) <= expires_at(new)
        return (current["refresh_token"] == old["refresh_token"]
                and expires_at(current) < expires_at(new))
    except (AttributeError, TypeError, ValueError):
        return False


def read_projection(home, expected_account, expected_hash, incoming):
    try:
        marker = json.loads((home / ".cockpit_antigravity_auth.json").read_bytes())
        if marker.get("source") != "cockpit-tools" or marker.get("account_id") != expected_account:
            return None
        previous = (home / TOKEN_FILE).read_bytes()
    except FileNotFoundError:
        return None

    snapshots = [(TOKEN_FILE, previous)]
    try:
        snapshots.append((CLI_TOKEN_FILE, (home / CLI_TOKEN_FILE).read_bytes()))
    except FileNotFoundError:
        if marker.get("projection_version", 1) >= 2:
            # A removed CLI credential may indicate a deliberate logout.
            return None
    digest = hashlib.sha256()
    for name, payload in snapshots:
        digest.update(name.encode() + b"\0" + hashlib.sha256(payload).hexdigest().encode() + b"\0")
    baseline = previous if digest.hexdigest() == expected_hash else incoming
    if all(may_refresh_keyring(payload, baseline, incoming) for _, payload in snapshots):
        return previous
    return None


if __name__ == "__main__":
    try:
        if sys.argv[1] == "snapshot":
            home, account, bundle_hash, incoming_file = sys.argv[2:]
            previous = read_projection(Path(home), base64.b64decode(account).decode(),
                                       bundle_hash, Path(incoming_file).read_bytes())
            if previous is None:
                sys.exit(SKIPPED)
            sys.stdout.buffer.write(previous)
        else:
            stored, previous, incoming = (Path(path).read_bytes() for path in sys.argv[2:])
            if not may_refresh_keyring(stored, previous, incoming):
                sys.exit(SKIPPED)
    except (AttributeError, OSError, TypeError, ValueError):
        sys.exit("Could not verify the remote Antigravity credential before refreshing")
