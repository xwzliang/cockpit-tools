"""Check CLI sign-in without logging credentials or account usage."""
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile


SSH_STRIPPING = 'exec env -u SSH_CONNECTION -u SSH_CLIENT -u SSH_TTY "$REAL_BIN" "$@"'


def repair_legacy_launcher(path):
    """Upgrade only the launcher installed by older Cockpit versions."""
    path = Path(path)
    if path.is_symlink():
        return
    with path.open("rb") as source:
        header = source.read(4096)
    try:
        script = header.decode("utf-8")
    except UnicodeDecodeError:
        return
    if not (script.startswith("#!/usr/bin/env sh\n")
            and 'REAL_BIN="$DIR/agy.real"' in script
            and "DBUS_SESSION_BUS_ADDRESS" in script
            and SSH_STRIPPING in script):
        return
    if path.stat().st_size > 4096:
        return
    script = script.replace(SSH_STRIPPING, 'exec "$REAL_BIN" "$@"')
    script = script.replace(
        "# Bypasses agy SSH-detection that disables system keyring access on Linux.\n", "")
    fd, temporary = tempfile.mkstemp(prefix=".cockpit-agy-", dir=path.parent)
    try:
        with os.fdopen(fd, "w") as destination:
            destination.write(script)
            os.fchmod(destination.fileno(), stat.S_IMODE(path.stat().st_mode))
        os.replace(temporary, path)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def verify_cli(required=False):
    executable = shutil.which("agy")
    if executable is None:
        if required:
            raise RuntimeError("Desktop keyring unavailable and agy is not installed; sync cannot be verified.")
        return
    repair_legacy_launcher(executable)
    try:
        result = subprocess.run([executable, "usage", "--json"], stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=25, check=False)
        usage = json.loads(result.stdout) if result.returncode == 0 else None
    except (subprocess.TimeoutExpired, ValueError):
        usage = None
    if (not isinstance(usage, dict) or not usage
            or usage.get("error") or usage.get("authenticated") is False):
        raise RuntimeError("agy sign-in verification failed after sync. Check CLI authentication and network connectivity.")
    if required:
        print("cockpit-antigravity-cli-only")
        print("Desktop keyring unavailable; only CLI authentication was verified.", file=sys.stderr)
    print("cockpit-antigravity-cli-authenticated")


if __name__ == "__main__":
    try:
        verify_cli("--required" in sys.argv[1:])
    except RuntimeError as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
    except OSError:
        # Paths and child output can contain private data.
        sys.exit("Could not run agy sign-in verification.")
