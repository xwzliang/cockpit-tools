"""Select the synced personal login after the macOS desktop has exited."""

import base64
import json
import os
from pathlib import Path
import stat
import sys
import tempfile


def read_optional(path):
    try:
        mode = path.lstat().st_mode
    except FileNotFoundError:
        return None
    if not stat.S_ISREG(mode):
        raise ValueError("Expected a regular file")
    return path.read_bytes()


def replace_file(path, payload):
    fd, temporary = tempfile.mkstemp(dir=path.parent, prefix=".cockpit-session-")
    try:
        with os.fdopen(fd, "wb") as output:
            output.write(payload)
        os.replace(temporary, path)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def select_personal_login(home, profile, account_id, verify=False):
    marker = json.loads(read_optional(home / ".cockpit_antigravity_auth.json"))
    email = marker.get("account_email")
    credential = json.loads(read_optional(home / "jetski-standalone-oauth-token"))
    if (marker.get("source") != "cockpit-tools" or marker.get("account_id") != account_id
            or not email or credential.get("id_token_email") != email):
        raise ValueError("The synced account changed")

    selectors = [home / "antigravity-unified-session",
                 home / "jetski-standalone-oauth-token-unified-session"]
    # Antigravity recreates the per-user scope on launch, even for personal logins.
    if not verify:
        selectors.append(profile / "credential-user-scope")
    snapshots = [(path, read_optional(path)) for path in selectors]
    storage = profile / "app_storage.json"
    original = read_optional(storage)
    data = json.loads(original) if original is not None else {}
    changed = False
    for prefix in ("agy.onboarding.", "jetski.onboarding."):
        username = prefix + "lastLoginUsername"
        previous = data.get(username)
        if (isinstance(previous, str) and previous and previous != email
                and data.get(prefix + "lastLoginIsGcpTos") in ("true", "false")):
            data[username] = email
            changed = True

    if verify:
        if changed or any(payload is not None for _, payload in snapshots):
            raise ValueError("Desktop session changed after launch")
        return

    removed = []
    try:
        for path, payload in snapshots:
            if payload is not None:
                path.unlink()
                removed.append((path, payload))
        if changed:
            replace_file(storage, json.dumps(data, ensure_ascii=False).encode())
    except OSError:
        for path, payload in reversed(removed):
            if not os.path.lexists(path):
                replace_file(path, payload)
        raise


if __name__ == "__main__":
    try:
        select_personal_login(Path(os.path.expandvars(sys.argv[1])).expanduser(),
                              Path.home() / "Library/Application Support/Antigravity",
                              base64.b64decode(sys.argv[2]).decode(), sys.argv[3] == "verify")
    except (AttributeError, OSError, TypeError, ValueError):
        sys.exit("Could not confirm the synced Antigravity desktop session on macOS")
