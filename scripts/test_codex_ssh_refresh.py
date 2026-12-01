"""Exercise the shipped SSH credential refresh helper with synthetic tokens."""

import base64
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest


SCRIPT = (Path(__file__).resolve().parents[1] /
          "src-tauri/src/modules/codex_ssh_refresh.py").read_text()
OLD_TIME = "2026-03-02T00:00:00Z"
NEW_TIME = "2026-03-09T00:00:00Z"


def auth(generation, refreshed_at, subject="user", workspace="workspace"):
    claims = {"iss": "https://example.test", "sub": subject, "iat": generation}
    jwt = base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip("=")
    return {
        "auth_mode": "chatgpt",
        "last_refresh": refreshed_at,
        "tokens": {
            "account_id": workspace,
            "id_token": f"header.{jwt}.signature",
            "access_token": f"access-{generation}",
            "refresh_token": f"refresh-{generation}",
        },
    }


def marker(generation, account="local-account"):
    return {"writer": "cockpit", "account_id": account, "token_generation": generation}


class RefreshTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.home = Path(scratch.name)
        self.auth_file = self.home / "auth.json"
        self.marker_file = self.home / ".cockpit_codex_auth.json"
        self.config_file = self.home / "config.toml"
        self.config_file.write_text('model = "keep-this"\n')
        self.write_snapshot(auth(1, OLD_TIME), marker(1))

    def write_snapshot(self, auth_doc, marker_doc):
        self.auth_file.write_text(json.dumps(auth_doc))
        self.marker_file.write_text(json.dumps(marker_doc))

    def run_refresh(self):
        incoming = {"auth": auth(2, NEW_TIME), "marker": marker(2)}
        encoded = base64.b64encode(json.dumps(incoming).encode()).decode()
        return subprocess.run(
            [sys.executable, "-"], input=f"payload = {encoded!r}\n{SCRIPT}",
            env={**os.environ, "CODEX_HOME": str(self.home)},
            capture_output=True, text=True, check=True,
        ).stdout.strip()

    def test_updates_existing_oauth_and_keeps_other_fields(self):
        original = auth(1, OLD_TIME)
        original["custom"] = True
        original["tokens"]["custom_token_metadata"] = True
        self.write_snapshot(original, marker(1))

        self.assertRegex(self.run_refresh(), r"^cockpit-codex-refresh-verified [0-9a-f]{64}$")
        expected = auth(2, NEW_TIME)
        expected["custom"] = True
        expected["tokens"]["custom_token_metadata"] = True
        self.assertEqual(json.loads(self.auth_file.read_text()), expected)
        self.assertEqual(json.loads(self.marker_file.read_text()), marker(2))
        self.assertEqual(self.config_file.read_text(), 'model = "keep-this"\n')
        for path in (self.auth_file, self.marker_file):
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)

    def test_preserves_remote_login_changes_and_newer_tokens(self):
        for snapshot, projection in (
            (auth(1, OLD_TIME, subject="another-user"), marker(1)),
            (auth(1, OLD_TIME, workspace="another-workspace"), marker(1)),
            (auth(1, OLD_TIME), marker(1, account="different-local-account")),
            (auth(3, "2026-03-09T00:00:00.123456789Z"), marker(1)),
            (auth(3, NEW_TIME), marker(3)),
        ):
            with self.subTest(snapshot=snapshot, projection=projection):
                self.write_snapshot(snapshot, projection)
                self.assertEqual(self.run_refresh(), "cockpit-codex-refresh-skipped")
                self.assertEqual(json.loads(self.auth_file.read_text()), snapshot)
                self.assertEqual(json.loads(self.marker_file.read_text()), projection)

    def test_retry_after_auth_was_written_completes_marker_update(self):
        self.write_snapshot(auth(2, NEW_TIME), marker(1))
        self.assertRegex(self.run_refresh(), r"^cockpit-codex-refresh-verified [0-9a-f]{64}$")
        self.assertEqual(json.loads(self.marker_file.read_text()), marker(2))

    def test_respects_remote_logout(self):
        self.auth_file.unlink()
        self.assertEqual(self.run_refresh(), "cockpit-codex-refresh-skipped")
        self.assertFalse(self.auth_file.exists())


if __name__ == "__main__":
    unittest.main()
