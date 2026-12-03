"""Test CLI verification and launcher migration using synthetic processes only."""
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    "cli_sync", ROOT / "src-tauri/src/modules/antigravity_ssh_cli.py")
cli = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cli)


class CliTests(unittest.TestCase):
    def test_missing_cli_requires_working_keyring(self):
        with patch.object(cli.shutil, "which", return_value=None):
            cli.verify_cli()
            with self.assertRaises(RuntimeError):
                cli.verify_cli(required=True)

    def test_failures_never_report_authenticated_or_expose_output(self):
        for result in [
            subprocess.CompletedProcess([], 1, b"secret", b"private"),
            subprocess.CompletedProcess([], 0, b"{}", b""),
            subprocess.CompletedProcess([], 0, b"invalid private output", b""),
            subprocess.CompletedProcess([], 0, b"[]", b""),
            subprocess.CompletedProcess([], 0, b'{"error":"private"}', b""),
            subprocess.CompletedProcess([], 0, b'{"authenticated":false}', b""),
        ]:
            with self.subTest(result=result.returncode), patch.object(cli.shutil, "which", return_value="/fake/agy"), patch.object(cli, "repair_legacy_launcher"), patch.object(cli.subprocess, "run", return_value=result):
                with self.assertRaisesRegex(RuntimeError, "sign-in verification failed"):
                    cli.verify_cli(required=True)

    def test_timeout_is_bounded(self):
        with patch.object(cli.shutil, "which", return_value="/fake/agy"), patch.object(cli, "repair_legacy_launcher"), patch.object(cli.subprocess, "run", side_effect=subprocess.TimeoutExpired("agy", 25)) as run:
            with self.assertRaises(RuntimeError):
                cli.verify_cli()
            self.assertEqual(run.call_args.kwargs["timeout"], 25)

    def test_launcher_preserves_ssh_and_arguments(self):
        with tempfile.TemporaryDirectory() as tmp:
            launcher = Path(tmp) / "agy"
            launcher.write_text(
                '#!/usr/bin/env sh\nDBUS_SESSION_BUS_ADDRESS=unused\n'
                'DIR="$(dirname "$0")"\nREAL_BIN="$DIR/agy.real"\n' + cli.SSH_STRIPPING + '\n')
            launcher.chmod(0o700)
            real = Path(tmp) / "agy.real"
            real.write_text('#!/bin/sh\n[ "$SSH_CONNECTION" = test ] && [ "$1" = "two words" ]\n')
            real.chmod(0o700)
            cli.repair_legacy_launcher(launcher)
            cli.repair_legacy_launcher(launcher)
            result = subprocess.run([str(launcher), "two words"], env=dict(os.environ, SSH_CONNECTION="test"))
            self.assertEqual(result.returncode, 0)
            self.assertEqual(launcher.stat().st_mode & 0o777, 0o700)

    def test_keyring_reports_locked_separately_without_secret_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            dbus = Path(tmp) / "dbus.py"
            dbus.write_text("""
import os
class DBusException(Exception):
    def get_dbus_name(self):
        return os.environ["FAKE_DBUS_ERROR"]
class bus:
    @staticmethod
    def BusConnection(address):
        raise DBusException("synthetic-secret-must-not-be-logged")
""")
            helper = ROOT / "src-tauri/src/modules/antigravity_ssh_keyring.py"
            for name, code in [("org.freedesktop.Secret.Error.IsLocked", 11),
                               ("org.freedesktop.DBus.Error.AccessDenied", 1)]:
                result = subprocess.run(
                    [sys.executable, str(helper)], input=b"fake-payload", capture_output=True,
                    env=dict(os.environ, PYTHONPATH=tmp, DBUS_SESSION_BUS_ADDRESS="fake",
                             FAKE_DBUS_ERROR=name))
                self.assertEqual(result.returncode, code)
                self.assertNotIn(b"synthetic-secret", result.stderr)
                self.assertNotIn(b"fake-payload", result.stderr)

    def test_unrelated_launcher_is_unchanged(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "agy"
            path.write_text("#!/bin/sh\necho custom\n")
            cli.repair_legacy_launcher(path)
            self.assertEqual(path.read_text(), "#!/bin/sh\necho custom\n")


if __name__ == "__main__":
    unittest.main()
