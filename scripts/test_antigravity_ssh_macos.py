"""Exercise the macOS SSH desktop handoff with disposable profiles."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src-tauri/src/modules"))
import antigravity_ssh_macos as desktop


class MacSessionTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.profile = self.home / "profile"
        self.profile.mkdir()
        self.storage = self.profile / "app_storage.json"
        self.selector = self.home / "antigravity-unified-session"
        self.scope = self.profile / "credential-user-scope"
        self.token = self.home / "jetski-standalone-oauth-token"
        (self.home / ".cockpit_antigravity_auth.json").write_text(json.dumps({
            "source": "cockpit-tools", "account_id": "expected", "account_email": "new@example.test",
        }))
        self.token.write_text(json.dumps({"id_token_email": "new@example.test"}))

    def select(self, verify=False):
        desktop.select_personal_login(self.home, self.profile, "expected", verify)

    def test_recreated_scope_is_normal_but_unified_login_invalidates_verification(self):
        self.selector.touch()
        self.scope.write_text("old scope")
        self.select()
        self.assertFalse(self.scope.exists())
        self.assertFalse(self.storage.exists())
        self.scope.write_text("new scope")
        self.select(verify=True)
        self.selector.touch()
        with self.assertRaises(ValueError):
            self.select(verify=True)
        self.assertTrue(self.selector.exists())
        self.assertEqual(self.scope.read_text(), "new scope")

    def test_existing_acknowledgments_only_and_read_only_verification(self):
        old = {key: value for prefix in ("agy", "jetski") for key, value in (
            (prefix + ".onboarding.lastLoginUsername", "previous@example.test"),
            (prefix + ".onboarding.lastLoginIsGcpTos", "true"),
        )}
        self.storage.write_text(json.dumps(old))
        self.select()
        data = json.loads(self.storage.read_text())
        for key in old:
            self.assertEqual(data[key], "new@example.test" if key.endswith("Username") else old[key])
        self.storage.write_text(json.dumps(old))
        with self.assertRaises(ValueError):
            self.select(verify=True)
        self.assertEqual(json.loads(self.storage.read_text()), old)

    def test_failed_storage_update_restores_selectors(self):
        self.selector.touch()
        self.scope.write_text("old scope")
        self.storage.write_text(json.dumps({"agy.onboarding.lastLoginUsername": "old",
                                            "agy.onboarding.lastLoginIsGcpTos": "false"}))
        replace = desktop.replace_file

        def fail_storage(path, payload):
            if path == self.storage:
                raise OSError("read-only profile")
            replace(path, payload)

        with patch.object(desktop, "replace_file", side_effect=fail_storage):
            with self.assertRaises(OSError):
                self.select()
        self.assertEqual(self.selector.read_bytes(), b"")
        self.assertEqual(self.scope.read_text(), "old scope")

    def test_symlink_or_concurrent_account_change_stops_before_removal(self):
        self.selector.touch()
        self.scope.symlink_to(self.token)
        with self.assertRaises(ValueError):
            self.select()
        self.assertTrue(self.selector.exists())
        self.scope.unlink()
        self.token.write_text(json.dumps({"id_token_email": "different@example.test"}))
        with self.assertRaises(ValueError):
            self.select()
        self.assertTrue(self.selector.exists())


if __name__ == "__main__":
    unittest.main()
