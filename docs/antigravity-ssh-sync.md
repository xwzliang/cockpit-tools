# Antigravity CLI account sync

Cockpit account switches sync credentials to both the legacy
`jetski-standalone-oauth-token` file and
`antigravity-cli/antigravity-oauth-token` under the configured Antigravity
home. Files use mode 0600 and their directories use mode 0700. The payload
includes the account email required by current CLI token profiles.

The SSH host needs Python 3. Cockpit preserves native SSH detection and repairs
its older launcher if that launcher strips SSH environment variables.

On Linux, a locked Secret Service keyring or a missing session bus can use the
CLI file storage. This succeeds only when the installed `agy usage --json`
command completes successfully and returns a nonempty JSON object within
25 seconds. Cockpit logs that only CLI authentication was verified and leaves
the desktop process running. It does not unlock the desktop keyring.
Other D-Bus failures remain errors. Hosts using the secret-tool fallback
still require an accessible keyring.

CLI failures, malformed responses, and timeouts fail sync verification.
Credential contents, usage responses, and CLI error output are not logged.
The usage check confirms authenticated CLI access, but does not independently
prove account identity. File hashes verify that the selected account payload
was delivered. An end-to-end identity check against the real CLI remains
necessary when qualifying a new CLI version.

Background renewal checks both credential files. It preserves newer remote
tokens, a changed remote login, and removal of the CLI credential after a
version 2 projection. Explicit account switches replace both files.

## Local tests

These commands use synthetic credentials and processes.

```sh
python3 scripts/test_antigravity_ssh_cli.py
cargo test --release -p cockpit-tools --lib modules::ssh_server::tests --offline
```

## Live check

Run from the Mac checkout to sync the account selected by Cockpit's current
account/server policy to the saved SSH entry named `server`. This changes remote
authentication and can reload the remote desktop when its keyring is available.

```sh
cd /Users/broliang/git/cockpit-tools
cargo test --release -p cockpit-tools --lib \
  modules::ssh_server::tests::live_ssh_server_syncs_current_antigravity_account \
  -- --ignored --exact --test-threads=1
```

This check is ignored by default. It uses the real Cockpit store and asserts
that the result matches the Mac's current Cockpit account. An independent
remote account policy can select another account and cause that assertion
to fail. The live check was not executed as part of the local compatibility fix.
