"""Update an existing Cockpit-managed OAuth profile without restarting Codex."""

import base64
import hashlib
import json
import os
import pathlib
import re
import sys
import tempfile
from datetime import datetime


def principal(id_token):
    try:
        claims = id_token.split(".")[1]
        claims = json.loads(base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4)))
        if claims.get("iss") and claims.get("sub"):
            return claims["iss"], claims["sub"]
    except (AttributeError, IndexError, ValueError):
        pass
    return None


def same_account(current, incoming):
    if current.get("account_id") != incoming.get("account_id"):
        return False
    current_id = current.get("id_token")
    incoming_id = incoming.get("id_token")
    if current_id and current_id == incoming_id:
        return True
    identity = principal(current_id)
    return identity is not None and identity == principal(incoming_id)


def refresh_time(auth):
    value = auth.get("last_refresh")
    if not value:
        return None
    # Older Python versions accept up to six fractional digits.
    value = re.sub(r"(\.\d{6})\d+", r"\1", value)
    return datetime.fromisoformat(value.replace("Z", "+00:00"))


def update_credentials(home, incoming):
    auth_file = home / "auth.json"
    marker_file = home / ".cockpit_codex_auth.json"
    try:
        original_auth = auth_file.read_bytes()
        original_marker = marker_file.read_bytes()
    except FileNotFoundError:
        return None

    auth, marker = json.loads(original_auth), json.loads(original_marker)
    new_marker = incoming["marker"]
    if (marker.get("writer") != "cockpit"
            or marker.get("account_id") != new_marker["account_id"]
            or marker.get("token_generation", 0) > new_marker["token_generation"]):
        return None

    tokens = auth.get("tokens")
    new_auth = incoming["auth"]
    new_tokens = new_auth["tokens"]
    if (auth.get("auth_mode") not in (None, "chatgpt") or auth.get("OPENAI_API_KEY")
            or not isinstance(tokens, dict) or not same_account(tokens, new_tokens)):
        return None

    if any(tokens.get(key) != value for key, value in new_tokens.items()):
        old_time = refresh_time(auth)
        new_time = refresh_time(new_auth)
        if new_time is None or (old_time is not None and old_time >= new_time):
            return None
        tokens.update(new_tokens)
        auth["last_refresh"] = new_auth["last_refresh"]
        auth_bytes = json.dumps(auth, indent=2).encode("utf-8")
    else:
        auth_bytes = original_auth

    files = ((auth_file, auth_bytes), (marker_file, json.dumps(new_marker, indent=2).encode("utf-8")))
    with tempfile.TemporaryDirectory(dir=home, prefix=".cockpit-codex-refresh-") as scratch:
        staged = []
        for target, data in files:
            source = pathlib.Path(scratch) / target.name
            source.write_bytes(data)
            source.chmod(0o600)
            staged.append((source, target))
        # Codex may have saved a refresh or signed out while we staged the update.
        if auth_file.read_bytes() != original_auth or marker_file.read_bytes() != original_marker:
            return None
        for source, target in staged:
            os.replace(source, target)

    bundle_hash = hashlib.sha256()
    for target, data in files:
        if target.read_bytes() != data:
            raise OSError("Credential verification failed")
        bundle_hash.update(target.name.encode() + b"\0")
        bundle_hash.update(hashlib.sha256(data).hexdigest().encode() + b"\0")
    return bundle_hash.hexdigest()


if __name__ == "__main__":
    try:
        result = update_credentials(pathlib.Path(os.environ["CODEX_HOME"]),
                                    json.loads(base64.b64decode(payload)))
    except (AttributeError, KeyError, OSError, TypeError, ValueError):
        sys.exit("Could not update or verify remote Codex credentials")
    if result is None:
        print("cockpit-codex-refresh-skipped")
    else:
        print("cockpit-codex-refresh-verified", result)
