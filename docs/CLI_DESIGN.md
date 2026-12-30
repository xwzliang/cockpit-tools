# Cockpit Tools CLI — Complete Architecture & Design Specification

> **Goal**: Design a first-class CLI (`cockpit`) with **100% settings and operational parity** with the Cockpit Tools GUI (`v1.3.59`), sharing one decoupled core crate and the same `~/.antigravity_cockpit` data directory without duplicating business logic or regressing the desktop app.

---

## Status

- Repository baseline: `main` at `87315953`, Cockpit Tools `v1.3.59`.
- State: **Design approved**; implementation has not yet started.
- Build constraint note: `src-tauri/build.rs` links macOS Swift native menu code (`libMacosNativeMenuSwift.a`), which must remain strictly in `src-tauri` when extracting `cockpit-core`. Sidecar rebuilds can be skipped during Rust iteration with `COCKPIT_SKIP_CLIPROXY_BUILD=1` when the binary already exists.

---

## 1. Executive Summary & Current State Audit

### 1.1 Codebase Surface Area (Verified)

| Surface | Count | Source of Truth |
| --- | ---: | --- |
| Registered Tauri commands | **770** (48 handler groups, 0 unregistered) | [lib.rs](../src-tauri/src/lib.rs) |
| `UserConfig` fields | **186** | [config.rs](../src-tauri/src/modules/config.rs) |
| Supported platform IDs / variants | **18** (15 distinct services + 3 Trae variants) | [tray_layout.rs](../src-tauri/src/modules/tray_layout.rs) |
| Instance-capable platforms | **15** (14 standard + `antigravity-legacy`) | `src-tauri/src/commands/*_instance.rs` |
| Backend Rust modules | **237** `.rs` files (**56** reference Tauri) | `src-tauri/src/modules/` |
| Backend models | **20** `.rs` files | `src-tauri/src/models/` |
| Frontend pages / routes | **28** `Page` routes (+ `FloatingCardWindow`) | [App.tsx](../src/App.tsx) |
| Go sidecar | `cockpit-cliproxy` (multi-arch binary) | `sidecars/cockpit-cliproxy/` |

### 1.2 Existing `crates/cockpit-core` & `crates/cockpit-cli` Audit

An early CLI scaffold already exists in the Cargo workspace, **but it is a heavily drifted fork** and cannot be extended safely as-is:

| Dimension | `crates/cockpit-core` | `src-tauri/src` | Finding |
| --- | ---: | ---: | --- |
| `modules/*.rs` | 74 | 237 | Only **12 identical**, **46 drifted**, **179 missing**, **16 core-only** legacy splits |
| `models/*.rs` | 15 | 20 | Missing `claude.rs`, `codex_local_access.rs`, `grok.rs`, `ssh_server.rs`, `zcode.rs` |
| Tauri coupling | Still depends on `tauri` & `tauri-plugin-notification` | Direct `AppHandle` / `Emitter` / `Manager` | Not actually headless yet |
| `cockpit-cli` | 120 lines, 3 subcommands (`list`, `switch`, `quota`) | — | Only `cursor` & `copilot`; `copilot switch` and all `quota` commands are stubs |

**Architectural mandate**: **Delete the duplicate fork** in `crates/cockpit-core`, extract the canonical backend from `src-tauri/src/{models,modules,utils}` into `cockpit-core` (zero `tauri` dependency), and have both `src-tauri` (thin IPC shell) and `cockpit-cli` (thin CLI/daemon shell) depend on it.

### 1.3 Design Principles

1. **Single Source of Truth**: Zero business logic duplicated between GUI and CLI. Every setting, account mutation, OAuth flow, quota fetch, and gateway operation lives in `cockpit-core`.
2. **100% Parity (No Silent Drops)**: Every one of the 770 Tauri commands, all 186 `UserConfig` fields, every non-`UserConfig` settings file, and every frontend-only feature (2FA vault, API relay, manual, auto-reset) is explicitly mapped to a CLI command, config key, daemon task, or documented GUI-only exemption.
3. **Headless-First + Optional Daemon**: One-shot CLI commands work standalone against the shared data directory. A companion `cockpit daemon` runs all 12 background schedulers/listeners that currently depend on Tauri `setup()` and React `App.tsx`.
4. **Dual Audience (Humans & Scripts)**: Clean `table` output on TTYs, strict versioned `--json` / `--jsonl` envelopes for automation, predictable exit codes, `--dry-run`, `--no-input`, `--yes`, and shell completions.
5. **Safe Multi-Process Coexistence**: Cross-process file locks and optional IPC forwarding prevent corruption when GUI, daemon, and ad-hoc CLI commands share `~/.antigravity_cockpit`.
6. **Secret Hygiene by Default**: Secrets are masked in output unless `--reveal-secrets` is passed, accepted via stdin/env/file (never requiring secrets in argv), and stored with `0600` permissions on Unix.

---

## 2. Target Architecture & `cockpit-core` Decoupling

### 2.1 High-Level System Architecture

```mermaid
flowchart TD
    User["User / Scripts / CI"] --> CLI["cockpit (crates/cockpit-cli)"]
    DesktopUser["Desktop User"] --> GUI["Cockpit Tools GUI (src-tauri + React)"]
    Ext["VS Code Extension"] --> WS["WebSocket Server (:19528)"]
    Browser["Report Client"] --> HTTP["Web Report Server (:18081)"]
    CodexClient["Codex / API Clients"] --> Sidecar["cockpit-cliproxy (Go Sidecar)"]

    CLI -->|"direct (when daemon/GUI idle)"| Core["cockpit-core (zero Tauri dep)"]
    CLI -->|"IPC (daemon.sock / Named Pipe)"| Daemon["cockpit daemon (headless host)"]
    Daemon --> Core
    GUI --> Core
    GUI -.->|"optional client mode if daemon active"| Daemon

    Daemon --> WS
    Daemon --> HTTP
    Daemon --> Sidecar
    Core --> Locks["Cross-Process StoreFileLock + Atomic Write"]
    Locks --> DataDir["~/.antigravity_cockpit (shared state)"]
```

### 2.2 Workspace Crate Layout

| Crate / Binary | Role | Tauri Dep? |
| --- | --- | :---: |
| `crates/cockpit-core` | Canonical models, storage, locking, crypto, OAuth, quota refresh, switching, instance management, wakeup engines, auto-resume, task queue, pelican runner, local-access gateway orchestration, backup/WebDAV, SSH sync, MFA vault, API relay, manual content, remote config, announcements, update checker | **No** |
| `crates/cockpit-cli` (binary: `cockpit`) | `clap` v4 command tree, TTY/JSON/YAML/JSONL formatters, secret masking, interactive prompts, `cockpit daemon` runtime, Unix-socket/Named-Pipe IPC client & server, `launchd`/`systemd`/Task-Scheduler service installer, shell completions | **No** |
| `src-tauri` | Thin desktop host: Tauri command wrappers, WebView windows, tray, macOS menu bar, floating card, native dialogs, deep links, Tauri updater plugin, React frontend | Yes |
| `sidecars/cockpit-cliproxy` | Existing Go proxy sidecar (unchanged binary protocol, enhanced discovery path) | No |

*(Optionally, `cockpit-tui` can be added later as a separate crate on top of `cockpit-core` + daemon IPC without touching core or CLI.)*

### 2.3 Breaking Tauri Coupling Across the 56 Coupled Modules

Static audit shows **only 56 of 237** backend modules reference `tauri::`, `AppHandle`, `WebviewWindow`, `get_app_handle`, or `.emit(`. They cleanly divide into three tiers:

| Tier | Count | Modules | Migration Strategy |
| --- | ---: | --- | --- |
| **Tier A — Notification / Tray / Event Only** | 44 | `account`, `announcement`, `antigravity_auto_resume`, `auto_local_import`, `auto_restore_countdown`, `claude_account_*`, `codebuddy_account`, `codebuddy_cn_account`, `codex_account_*`, `codex_app_injection*`, `codex_auto_resume`, `codex_local_access_*`, `codex_oauth`, `codex_pelican`, `codex_quota_refresh_scheduler`, `codex_task_queue`, `codex_temp_login`, `codex_wakeup*`, `import`, `oauth_server`, `provider_token_keeper`, `ssh_server`, `wakeup_*`, `websocket`, `workbuddy_account`, `workbuddy_auto_checkin`, `zcode_oauth` | Replace `AppHandle` parameters and `get_app_handle()` with `&dyn HostRuntime` (event sink, notifier, tray-refresh hook, auto-launch hook, browser opener hook). |
| **Tier B — Optional GUI Integration** | 3 | `external_import`, `main_window_state`, `linux_updater` (runtime info vs Tauri progress) | Keep pure parsing/logic (`external_import` URL parsing & fetch, `linux_updater` metadata/AppImage check) in `cockpit-core`; inject UI hooks from `src-tauri`. |
| **Tier C — Truly GUI / WebView Only** | 9 | `floating_card_window`, `tray`, `macos_native_menu`, `macos_native_menu_actions`, `macos_native_menu_quota`, `macos_native_menu_types`, `renderer_recovery`, `workbuddy_webview`, `codex_pelican_preview` | Stay in `src-tauri`. CLI provides headless alternatives or reports explicit `ERR_GUI_REQUIRED`. |

#### `HostRuntime` Trait Contract

```rust
pub trait HostRuntime: Send + Sync {
    /// Emit structured lifecycle/progress events (no-op, stdout JSONL, daemon broadcast, or Tauri emit).
    fn emit(&self, event: DomainEvent);

    /// Show a user notification (OS toast on GUI; optional OS notify/webhook/stderr/log in daemon).
    fn notify(&self, notice: NotificationRequest);

    /// Refresh desktop tray menu if one exists (no-op in CLI/daemon).
    fn request_tray_refresh(&self);

    /// Prompt or open an external URL/browser (interactive open, print URL in headless/no-browser mode).
    fn open_url(&self, url: &str) -> Result<(), String>;

    /// Manage OS auto-launch registration (Tauri autostart in GUI; LaunchAgent/systemd/registry in CLI).
    fn set_auto_launch(&self, enabled: bool) -> Result<(), String>;
    fn get_auto_launch(&self) -> Result<bool, String>;

    /// Optional macOS dock/tray icon hooks (no-op outside GUI).
    fn apply_platform_appearance(&self, _change: AppearanceChange) {}
}
```

Implementations:
- `TauriHostRuntime` (in `src-tauri`)
- `DaemonHostRuntime` (in `cockpit-cli` daemon: broadcasts `DomainEvent` over `daemon.sock` + optional webhook/OS notifications)
- `CliHostRuntime` (in `cockpit-cli` one-shot: streams progress to stderr or JSONL stdout, prints URLs when `--no-browser` or headless)
- `NoopHostRuntime` (for unit tests)

### 2.4 Multi-Process Concurrency & Locking

Currently, cross-process file locks exist **only** for:
- `config.json.lock` ([config.rs](../src-tauri/src/modules/config.rs))
- `grok-store` & per-profile `token-refresh` ([grok_account.rs](../src-tauri/src/modules/grok_account.rs))
- Codex per-account token refresh locks ([codex_account_storage_locks.rs](../src-tauri/src/modules/codex_account_storage_locks.rs))

All other stores (`accounts`, `*_accounts.json`, `*_instances.json`, `group_settings.json`, `tray_layout.json`, `ui_preferences.json`, `user_memory.json`, `wakeup_tasks.json`, `workbuddy_auto_checkin_*`) only use in-process `Mutex<()>`.

**Fix in `cockpit-core`**:
1. Add a shared `StoreFileLock` (POSIX `flock` / Windows `LockFileEx`, stale-safe, timeout-bounded) alongside existing `atomic_write::write_string_atomic`.
2. Wrap every read-modify-write across all account indexes, instance stores, and config/settings files in `StoreFileLock`.
3. **Daemon / GUI routing**: When `daemon.sock` exists and responds to `ping`, stateful operations that own long-lived runtime state (OAuth callback listeners, local-access sidecar control, WS server, wakeup cancellation, task queue dispatch, pelican runner) **automatically forward over IPC** unless `--no-daemon` is passed. If the GUI is running without a standalone daemon, CLI can optionally detect `server.json` (`ws_port` + `auth_token`) for live Antigravity events or operate safely through `StoreFileLock`.
4. **Reload-on-write**: Any long-lived process (`daemon` or GUI) watches or checks mtime/inode before mutating stores so CLI writes are never clobbered by stale in-memory caches.

### 2.5 Sidecar Binary Resolution (`cockpit-cliproxy`)

Currently [codex_local_access_sidecar_config.rs](../src-tauri/src/modules/codex_local_access_sidecar_config.rs) checks `env!("CARGO_MANIFEST_DIR")/../sidecars/cockpit-cliproxy/bin`, exe parent, and `../Resources`. For standalone CLI installs (Homebrew, Cargo, tarball, `/usr/local/bin`), extend candidate lookup order to:
1. `COCKPIT_SIDECAR_PATH` (explicit override)
2. Same directory as `cockpit` executable
3. `../lib/cockpit/cockpit-cliproxy` and `../libexec/cockpit-cliproxy`
4. `../Resources/cockpit-cliproxy` (macOS app bundle)
5. Installed GUI bundle default paths (e.g., `/Applications/Cockpit Tools.app/Contents/MacOS/cockpit-cliproxy`)
6. `PATH` lookup (`cockpit-cliproxy`)
7. Dev fallback (`sidecars/cockpit-cliproxy/bin`)

### 2.6 Environment Variables

**Preserved existing variables**:
`COCKPIT_TOOLS_DATA_DIR`, `COCKPIT_TOOLS_TEST_DATA_DIR`, `COCKPIT_TEST_DATA_DIR`, `COCKPIT_TOOLS_PROFILE`, `COCKPIT_COMMAND_TRACE`, `COCKPIT_DISABLE_ERROR_REPORTING`, `COCKPIT_SENTRY_DSN`, `SENTRY_DSN`, `COCKPIT_CHILD_DETACH`, `COCKPIT_CHILD_LOGS`, `COCKPIT_CODEX_CLOSE_RESOURCE_CLEANUP`, `COCKPIT_LIVE_SSH_OWN_SYNC`, `CODEX_CLI_PATH`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `HERMES_HOME`, `OPENCLAW_CLI_PATH`, `OPENCLAW_REPO_DIR`, `ZCODE_CREDENTIAL_SECRET`, `AG_STRICT_PROCESS_DETECT`, `AG_WAKEUP_*`, `AG_LOAD_CODE_ASSIST_NODE_VERSION`, `NO_PROXY`/`no_proxy`.

**New CLI variables**:
| Variable | Purpose |
| --- | --- |
| `COCKPIT_FORMAT` | Default output format (`table`, `json`, `jsonl`, `yaml`, `plain`) |
| `COCKPIT_NO_COLOR` / `NO_COLOR` | Disable ANSI colors |
| `COCKPIT_NO_INPUT` | Disable interactive prompts (same as `--no-input`) |
| `COCKPIT_PRIVACY` | Mask account emails/IDs in output (same as `--mask`) |
| `COCKPIT_DAEMON_SOCK` | Override IPC socket / named pipe path |
| `COCKPIT_NO_DAEMON` | Bypass daemon forwarding and run directly |
| `COCKPIT_SIDECAR_PATH` | Override `cockpit-cliproxy` binary location |
| `COCKPIT_API_KEY` | Supply API key without placing it in argv |
| `COCKPIT_WEBDAV_PASSWORD` | Supply WebDAV password without placing it in argv |
| `COCKPIT_REPORT_TOKEN` | Supply report HTTP token without placing it in argv |

---

## 3. Data Storage & Frontend-Only State Migration

### 3.1 Shared Data Directory

Default: `~/.antigravity_cockpit` (or `~/.antigravity_cockpit_dev` when `COCKPIT_TOOLS_PROFILE=dev`). Overridable via `--data-dir` or `COCKPIT_TOOLS_DATA_DIR`.

Existing disk stores (shared transparently by CLI, daemon, and GUI):
- **Core**: `config.json`, `config.json.lock`, `server.json`, `secure-account-storage.key`, `account-token.key`, `sync_settings.json`, `ui_preferences.json`, `user_memory.json`, `tray_layout.json`, `group_settings.json`, `provider_current_accounts.json`
- **Accounts (18 platforms)**: `accounts.json` + `accounts/`, `codex_accounts` (via `codex_account_index`), `claude_accounts.json` + `claude_desktop_profiles/`, `github_copilot_accounts.json`, `windsurf_accounts.json`, `kiro_accounts.json`, `cursor_accounts.json`, `grok_accounts.json` + `grok_profiles/`, `codebuddy_accounts.json`, `codebuddy_cn_accounts.json`, `workbuddy_accounts.json`, `qoder_accounts.json`, `zed_accounts.json`, `zcode_accounts.json`, `trae_accounts.json` + `trae_accounts/`
- **Instances (15 stores)**: `instances.json`, `antigravity_legacy_instances.json`, `codex_instances.json`, `claude_instances.json`, `github_copilot_instances.json`, `windsurf_instances.json`, `kiro_instances.json`, `cursor_instances.json`, `grok_instances.json`, `codebuddy_instances.json`, `codebuddy_cn_instances.json`, `qoder_instances.json`, `zcode_instances.json`, `trae_instances.json`, `workbuddy_instances.json`
- **Codex advanced**: `codex_account_groups.json`, `codex_model_providers.json`, `codex_local_access.json`, `codex_local_access_stats.json`, `codex_local_access_logs.sqlite`, `codex_local_access_takeover_backups.json`, `codex_api_service_speed.json`, `codex_task_queue.json`, `codex_task_queue_config.json`, `codex_wakeup_tasks.json`, `codex_wakeup_history.json`, `codex_wakeup_runtime_config.json`, `codex_auto_resume_*.json`, `codex_history_reasoning_sanitize.json`, `codex_session_usage.sqlite`, `codex_ssh_servers.json`, `codex_pelican/`
- **Antigravity / Wakeup / Check-in**: `antigravity_switch_history.json`, `antigravity_auto_switch_hold.json`, `antigravity_auto_resume_*.json`, `wakeup_tasks.json`, `wakeup_history.json`, `wakeup_verification_state.json`, `workbuddy_auto_checkin_config.json`, `workbuddy_auto_checkin_logs.json`
- **SSH / Updates / Remote / Logs**: `ssh_servers.json`, `pending_update_notes.json`, `announcement_cache.json`, `announcement_read_ids.json`, `announcements.local.json`, `announcement_force_refresh_attempt_versions.json`, `remote_config_cache.json`, `remote-config.local.json`, `sponsor_route_sync_state.json`, `main_window_state.json`, `logs/{app,codex-api,codex-auth-diagnostic,codex-cdp-diagnostic}.log*`

### 3.2 Frontend-Only `localStorage` → Shared Disk Files Migration

Auditing the React frontend revealed critical state and features that currently exist **only in WebView `localStorage`**. For true CLI parity (and GUI↔CLI sync), promote them into shared files in `~/.antigravity_cockpit` (with one-time GUI import on startup):

| Current `localStorage` Key(s) | New Disk File / Store | Owner |
| --- | --- | --- |
| `agtools.mfa.vault.v2` (+ legacy `v1`, `two_factor_auth.saved.v2`) & `agtools.2fa.query.history.v1` (+ legacy `two_factor_auth.history.v2`) | `mfa_vault.json` (encrypted with `secure-account-storage.key` envelope!) | `cockpit-core::mfa_vault` |
| `apikey_fun_managed_keys` | `apikey_fun_keys.json` (encrypted secret field) | `cockpit-core::api_relay` |
| `agtools.codex.auto_reset_armed_accounts[.<profile>]` | `codex_auto_reset.json` | `cockpit-core::codex_auto_reset` |
| `agtools.wakeup.enabled`, `agtools.wakeup.tasks`, `agtools.wakeup.official_ls_version_mode` | `wakeup_tasks.json` (make disk canonical, drop dual-source!) | `cockpit-core::wakeup_scheduler` |
| `agtools.trae.auto_checkin_config`, `agtools.trae.auto_checkin_logs`, `agtools.trae.checkin_device_id` | `trae_auto_checkin_config.json`, `trae_auto_checkin_logs.json` | `cockpit-core::trae_auto_checkin` |
| `agtools.current_account_refresh_minutes.v1`, `agtools.account_refresh_overrides.v1` | `config.json` or `refresh_overrides.json` | `cockpit-core::config` |
| `agtools.claude.quota_display_remaining.v1` | Unify into existing `UserConfig.claude_quota_display_remaining` | `cockpit-core::config` |
| `agtools.unlock.antigravity_seamless_switch.v1` | `user_memory.json` flag `antigravity.seamless_switch_unlocked` | `cockpit-core::user_memory` |
| `agtools.privacy_mode_enabled`, `agtools.antigravity.runtime_target.v1`, `agtools.codex_show_code_review_quota`, `agtools.codex_show_additional_quota`, `agtools.codex_plan_badge_style`, `agtools.codex.local_access.address_kind.v1`, `agtools.codex.api_service.request_log_page_size.v1`, `agtools.codex.import.sync_api_service.v1`, `agtools.codex.wakeup.model_selection`, `agtools.side_nav.store.v2`, `agtools.platform_layout.v1` (+ custom icons), `compactGroupOrder`/`Colors`/`HiddenGroups`, overview filters/sort/view modes | `ui_preferences.json` (already disk-backed with `_layoutUpdatedAt` revision check!) | `cockpit-core::ui_preferences` |
| `agtools.*.cache`, `*.flow_notice_collapsed`, `*_collapsed`, `agtools.breakout.*` | *Stay ephemeral in GUI `localStorage`* | GUI-only (N/A for CLI) |

> **Bug discovered during audit**: [dataTransferService.ts](../src/services/dataTransferService.ts) exports/imports `agtools.mfa.vault.history`, whereas [mfaVault.ts](../src/utils/mfaVault.ts) actually stores history under `agtools.2fa.query.history.v1`. The migration fixes this mismatch.

---

## 4. CLI UX, Global Flags, Output Contracts & Exit Codes

### 4.1 Binary Name & Grammar

- Binary: `cockpit` (keep `cockpit-cli` as a cargo bin alias/symlink for compatibility with existing package scripts).
- Grammar: `cockpit [GLOBAL FLAGS] <command> [subcommand] [args] [flags]`
- Aliases are short and intuitive: e.g. `ghcp` for `github-copilot`, `ag` for `antigravity`, `cb` for `codebuddy`, `cbcn` for `codebuddy-cn`, `wb` for `workbuddy`, `ls` for `list`, `rm` for `delete`.

### 4.2 Global Flags

| Flag | Env | Description |
| --- | --- | --- |
| `--profile <prod\|dev>` | `COCKPIT_TOOLS_PROFILE` | Select production (`~/.antigravity_cockpit`) or dev (`~/.antigravity_cockpit_dev`) data dir |
| `--data-dir <PATH>` | `COCKPIT_TOOLS_DATA_DIR` | Explicit data directory override |
| `-o, --format <FMT>` | `COCKPIT_FORMAT` | `table` (default on TTY), `json`, `jsonl`, `yaml`, `plain`, `quiet` |
| `--json` | — | Shorthand for `--format json` |
| `--no-color` | `NO_COLOR` | Disable ANSI colors |
| `--no-input` | `COCKPIT_NO_INPUT` | Never prompt; fail with exit code `2` if input is required |
| `-y, --yes` | — | Skip confirmation prompts for destructive operations |
| `--dry-run` | — | Print planned mutations without modifying disk, processes, or remote services |
| `--mask` / `--privacy` | `COCKPIT_PRIVACY` | Mask emails, account IDs, and endpoints in output (mirrors GUI privacy mode) |
| `--reveal-secrets` | — | Print unmasked tokens/API keys/WebDAV passwords/TOTP secrets (never enabled by default) |
| `--timeout <SECS>` | — | Override network/IPC timeout |
| `--daemon-sock <PATH>` | `COCKPIT_DAEMON_SOCK` | Override daemon IPC socket / named pipe |
| `--no-daemon` | `COCKPIT_NO_DAEMON` | Bypass daemon IPC forwarding and execute directly |
| `-v, --verbose` / `-q, --quiet` | — | Increase/decrease stderr diagnostic verbosity (`-vv` enables trace) |

### 4.3 Unified Selector Conventions

Every `<account>` argument accepts (resolved deterministically in order):
1. Exact account `id`
2. Literal `current` (active account for that platform/instance)
3. Exact email / username / login (case-insensitive)
4. Exact alias / display name / label
5. Unique prefix of `id` or `email` (ambiguous prefix → exit code `2` with candidates)
6. Optional `@<index>` matching the 1-based index from `list`

Every `<instance>` argument accepts: `default`, exact instance `id`, exact `name`, or unique prefix.

Every `<platform>` argument accepts all **18 canonical IDs** plus ergonomic aliases:
`antigravity` (`ag`), `codex`, `claude` (`claude_manager` in `tray_layout.json`), `github-copilot` (`copilot`, `ghcp`), `windsurf`, `kiro`, `cursor`, `grok`, `codebuddy` (`cb`), `codebuddy-cn` (`cbcn`, `codebuddy_cn`), `workbuddy` (`wb`), `qoder`, `zed`, `zcode`, `trae`, `trae-solo` (`trae_solo`), `trae-cn` (`trae_cn`), `trae-solo-cn` (`trae_solo_cn`).

### 4.4 Machine-Readable Output Envelope

For `--json` (single response):
```json
{
  "schema_version": 1,
  "ok": true,
  "command": "codex.account.list",
  "data": [ /* ... */ ],
  "warnings": []
}
```
On error (still written to stdout in `--json` mode, or stderr in `table` mode):
```json
{
  "schema_version": 1,
  "ok": false,
  "command": "codex.account.switch",
  "error": {
    "code": "ERR_APP_PATH_MISSING",
    "message": "Codex executable not found",
    "hint": "Run: cockpit config set codex.app_path /path/to/Codex",
    "details": { "platform": "codex" }
  }
}
```
For streaming commands (`daemon start`, `logs -f`, `oauth login`, `codex api chat-test --stream`, `codex pelican start --watch`, `mfa code --watch`), `--format jsonl` emits one self-contained JSON event per line (`{"schema_version":1,"event":"...","ts":"...","data":{...}}`).

### 4.5 Exit Codes

| Code | Meaning |
| ---: | --- |
| `0` | Success |
| `1` | General / unexpected error |
| `2` | Invalid arguments, unknown selector, ambiguous match, missing input under `--no-input` |
| `3` | Resource not found (account, instance, task, backup, SSH server, API key) |
| `4` | Authentication / OAuth / token refresh failure |
| `5` | Network / proxy / WebDAV / SSH / upstream error (including `external_network_enabled=false` block) |
| `6` | Concurrency / lock timeout / port already in use |
| `7` | External dependency missing (app binary, `codex` CLI, `node`, `grok` CLI, `cockpit-cliproxy` sidecar) |
| `8` | Feature requires GUI / WebView (e.g., `workbuddy webview open`, `codex pelican browser`) |
| `9` | Partial batch failure (some items succeeded, some failed — check JSON output) |
| `10` | Precondition failed / dry-run diff detected / corrupted file requires action |
| `130` | Interrupted by `SIGINT` / cancelled |

### 4.6 Interactive vs Non-Interactive Behavior

- Destructive commands (`delete`, `clear`, `empty-trash`, `kill-port`, `uninstall`, `backup change-dir`, `transfer import`) prompt for confirmation on a TTY; require `--yes` when `--no-input` or non-TTY.
- OAuth logins on a TTY display the auth URL, optionally open the system browser (`--no-browser` suppresses), wait for localhost callback, **and** accept pasted callback URLs via prompt or `--callback-url`. On headless servers, `login --print-url` prints the URL & pending state ID, and `login-complete` / `submit-callback` completes it in a second call.
- File pickers / save dialogs in GUI become explicit `--file`, `--out`, `-` (stdin/stdout) flags.

---

## 5. Complete Command Hierarchy (100% Parity)

### 5.1 Top-Level Commands

```text
cockpit
├── status / dashboard         Overview of all 18 platforms, quotas, active accounts, daemon/WS/report/sidecar/SSH/auto-restore
├── daemon                     Headless background service (replaces Tauri setup() + App.tsx loops)
├── account                    Unified cross-platform account operations (all 18 platforms)
├── instance                   Unified cross-platform instance manager (all 15 instance platforms)
├── antigravity (ag)           Antigravity IDE full namespace (accounts, wakeup, auto-resume, legacy-instance)
├── codex                      Codex full namespace (accounts, api, provider, wakeup, queue, auto-resume, pelican, instance, session)
├── claude                     Claude full namespace (accounts, desktop-gateway, cli, instance)
├── github-copilot (ghcp)      GitHub Copilot accounts + instances
├── windsurf                   Windsurf (Devin) accounts + instances
├── kiro                       Kiro accounts + instances
├── cursor                     Cursor accounts + instances
├── grok                       Grok CLI status/install + accounts + instances
├── codebuddy (cb)             CodeBuddy accounts + sessions + instances
├── codebuddy-cn (cbcn)        CodeBuddy CN accounts + WorkBuddy sync + instances
├── workbuddy (wb)             WorkBuddy accounts + check-in + auto-check-in + instances
├── qoder                      Qoder accounts + instances
├── zed                        Zed accounts + default session runtime control
├── zcode                      ZCode accounts + instances
├── trae                       Trae suite (--variant trae|trae-solo|trae-cn|trae-solo-cn) + aliases: trae-solo, trae-cn, trae-solo-cn
├── group                      Model quota display groups + Antigravity/Codex account groups
├── ssh                        SSH servers + config host discovery + Codex/Antigravity sync
├── mfa                        2FA / MFA Vault (TOTP, otpauth://, Google Auth batch migration, QR image scan, history)
├── relay                      API Relay (ApiKeyFun managed keys, quota/models probe, prefill to Codex/Claude)
├── backup                     Local auto-backup + backup dir migration + WebDAV sync
├── transfer                   Full export/import of config, instance stores, MFA vault, relay keys, preferences
├── config                     Typed get/set/unset/list/diff/edit/reset/schema/validate (ALL 186 fields + extra stores)
├── logs                       List, tail, follow (-f), filter, snapshot, open dir
├── update                     Check, settings, skip-version, release history, version jump, Linux install
├── announce                   Announcements, top-right ad, sponsor module, sponsor route sync
├── remote-config              Remote config state + force refresh
├── import                     External deep-link URL import, old-tools migration, auto-local-import scan
├── system                     Data dir, downloads dir, open path, terminals, corrupted files, auto-restores, doctor, diagnostics
├── manual                     Searchable offline CLI rendering of ManualPage (8 sections)
├── completions                Generate shell completions (bash, zsh, fish, powershell, elvish)
└── schema                     Emit JSON Schema for config, output envelopes, and command tree
```

---

### 5.2 `cockpit status` & `cockpit daemon`

- **`cockpit status`** (`--platform <p>...`, `--refresh`, `--compact`, `--watch [secs]`):
  - Aggregates active account, quota summary, error badges, running instances, daemon status, WS server port (`server.json`), web report port/URL, Codex local-access gateway status, SSH selected servers, pending auto-restore countdowns (`get_pending_auto_restores`), and pending Antigravity switch countdown (`antigravity_get_switch_countdown`).
  - Mirrors `DashboardPage.tsx` (including API relay key count).
- **`cockpit daemon`**:
  - `start [--foreground] [--no-ws] [--no-report] [--no-gateways] [--no-schedulers]`
  - `stop [--force]`
  - `restart`
  - `status` (PID, uptime, active loops, bound ports, IPC socket, connected WS clients)
  - `reload` (hot-reload `config.json`, refresh schedules, restart WS/report if ports/tokens changed)
  - `events [--filter <glob>]` (stream `DomainEvent` as JSONL from daemon IPC)
  - `install-service [--enable]` / `uninstall-service` (`launchd` plist on macOS, `systemd --user` unit on Linux, Task Scheduler/Run key on Windows)

---

### 5.3 Unified `cockpit account` (All 18 Platforms)

Every platform supports the uniform verb set via `cockpit account <verb> <platform> ...` **and** via the platform shorthand `cockpit <platform> <verb> ...`:

| Subcommand | Description | Key Flags |
| --- | --- | --- |
| `list` (`ls`) | List accounts with plan, quota, tags, active marker | `--tag`, `--group`, `--search`, `--sort`, `--remaining` |
| `current` | Show current active account | `--instance <id>` |
| `show <account>` | Inspect full account details & quota | `--reveal-secrets` |
| `switch <account>` | Switch active account (writes auth, optionally restarts/injects app, syncs OpenCode/OpenClaw/Hermes/SSH/WSL) | `--instance`, `--no-restart`, `--no-launch`, `--seamless` (Antigravity), `--cancel` |
| `delete <account>...` (`rm`) | Delete one or more accounts | `--yes`, `--dry-run` |
| `refresh [<account>\|--all\|--current]` | Refresh quota/tokens | `--force`, `--concurrency <n>`, `--batch` |
| `login` | Start OAuth login flow (prints URL, optional browser open, awaits callback or prints pending ID) | `--no-browser`, `--device` (Codex), `--incognito` (Codex), `--print-url`, `--peek`, `--callback-url`, `--timeout` |
| `login-complete` / `login-cancel` / `login-peek` | Manage pending OAuth session (parity for `*_oauth_login_{peek,complete,cancel}` and `*_submit_callback_url`) | `--state`, `--callback-url` |
| `add-token` | Add account using token (stdin / `--token-file` / `--token-env` / `--token`) | `--email`, `--label`, `--refresh-token` |
| `add-api-key` | Add API-key account (Codex, Claude, ZCode, Grok) | `--api-key-env`, `--base-url`, `--provider`, `--name` |
| `import-local` | Import currently logged-in local client account | `--instance`, `--sync-api-service` |
| `import-json <file\|->` | Import accounts from JSON | `--dry-run`, `--merge` |
| `import-files <path>...` | Batch import from files | `--confirm`, `--preview`, `--resume`, `--cancel` |
| `export [<account>...]` | Export accounts JSON to stdout or file | `--all`, `--out <file>`, `--format json` |
| `tags <account>` | View/add/remove/set tags | `--set a,b`, `--add c`, `--remove d` |
| `note <account>` | View/set note (`set --text`, `clear`, `mail-url`) | `--text`, `--stdin` |
| `index-path` | Print `*_accounts.json` path on disk | — |

---

### 5.4 Platform-Specific Account Extensions

Operations beyond the unified set, mapping **every** platform-specific Tauri command:

- **`cockpit antigravity` (`ag`)**:
  - `add` (`add_account`), `create-pending` (`create_pending_oauth_account`), `set-current` (`set_current_account`), `reorder <id>...` (`reorder_accounts`)
  - `sync-from-client` (`sync_current_from_client`), `sync-from-extension` (`sync_from_extension`)
  - `switch-history` (`list`, `clear`)
  - `notes <account> --text ...` / `mail-url <account>` (`update_account_notes`, `update_account_note`, `fetch_account_note_mail_url`)
  - `import-old-tools` (`import_from_old_tools`)
  - `groups` (`list`/`save` — `load_account_groups`, `save_account_groups`)
  - `auto-switch` (`countdown`, `cancel`, `resume` — `antigravity_get_switch_countdown`, `antigravity_cancel_pending_switch`, `antigravity_resume_auto_switch`)
  - `auto-resume` (`detect`, `resume <id>`, `list`, `clear`, `delete <id>`, `exclude list|add|remove <id>`)
  - `wakeup` (see §5.7)
  - `legacy-instance` (all 9 instance commands for `antigravity_legacy_instance`)

- **`cockpit codex`** (153 core + 40 instance + 13 pelican + 2 preview commands):
  - **Accounts extras**:
    - `switch <account>` / `switch-cancel` (`codex_cancel_account_switch`)
    - `rename <account> <name>` (`update_codex_account_name`)
    - `add-from-grok <grok-account>` (`add_codex_account_from_grok`)
    - `create-pending` (`create_pending_codex_oauth_account`)
    - `refresh-profile <account>` / `force-refresh-tokens <account>` / `refresh-subscription <account>` / `clear-client-auth-obs <account>`
    - `batch-delete` (`start`, `status`, `pause`, `resume`, `retry-failed`, `clear`)
    - `batch-import` (`start <files>...`, `preview`, `confirm`, `resume`, `cancel`)
    - `temp-login` (`start`, `auth-url`, `cancel`, `cleanup`)
    - `oauth-port` (`status`, `close` — `is_codex_oauth_port_in_use`, `close_codex_oauth_port`)
    - `api-key` (`update-credentials`, `sync-provider-accounts`, `bind-oauth <account> <oauth-id>`, `model-mappings <account>`)
    - `instance-access <account>` (`update_codex_account_instance_access`)
    - `reset-credits <account>` (`list`, `consume --id <credit-id>`)
    - `auto-reset` (`list`, `arm <account> --threshold <0|1>`, `disarm <account>`) — parity for frontend `codexAutoReset.ts`!
    - `mail-url <account>`
  - **Config & speed**:
    - `config-toml path|open|show` (`get_codex_config_toml_path`, `open_codex_config_toml`)
    - `quick-config get|set` (`get_codex_quick_config`, `save_codex_quick_config`)
    - `context-management set` (`save_codex_context_management`)
    - `model-catalog set` (`save_codex_model_catalog`)
    - `takeover restore` (`restore_codex_active_takeover_if_enabled`)
    - `app-speed get|set|account-set <account>` (`get/save_codex_app_speed*`, `update_codex_account_app_speed`)
    - `api-service-speed get|set` (`get/save_codex_api_service_app_speed*`)
  - **Local Access API Service (`cockpit codex api`)** — all **44** `codex_local_access_*` commands:
    - `status` (`codex_local_access_get_state`)
    - `enable` / `disable` / `activate` (`set_enabled`, `activate`)
    - `port set <port>` / `port kill` (`update_port`, `kill_port`)
    - `sidecar prepare-restart|restart` (`prepare_restart`, `restart_sidecar`)
    - `accounts list|set|append|remove|recover` (`save_accounts`, `append_accounts`, `remove_account`, `recover_accounts`)
    - `bind-oauth <oauth-account|none>` (`update_bound_oauth_account`)
    - `key rotate` (`rotate_api_key`)
    - `keys list|create|update|delete|rotate|set-priority` (`create/update/delete/rotate_named_api_key`, `set_api_key_account_priority`)
    - `routing strategy <auto|random|single_account|quota_high_first|quota_low_first|plan_high_first|plan_low_first|expiry_soon_first|custom>`
    - `routing custom-rules set --file <json>` (`update_custom_routing`)
    - `routing account-model-rules set --file <json>` (`update_account_model_rules`)
    - `routing model-rules set --file <json>` (`update_model_rules`)
    - `routing options set` (flags for `session_affinity`, `session_affinity_ttl_ms`, `responses_websockets_enabled`, `max_retry_credentials`, `max_retry_interval_ms`, `disable_cooling`, `restrict_free_accounts`, `immediate_sse_response`, `max_concurrent_image_requests`, `max_account_concurrency`, `account_concurrency_wait_ms`, etc.)
    - `pricing get|set --file <json>|reprice-logs` (`update_model_pricings`, `reprice_request_logs`)
    - `timeouts get|set` (`update_timeouts`)
    - `timeout-presets list|set --file <json>` (`update_timeout_presets`)
    - `upstream-proxy set <url|none>` (`update_upstream_proxy_config`)
    - `gateway-mode <legacy|sidecar>` (`update_gateway_mode`)
    - `debug-logs <on|off>` (`update_debug_logs`)
    - `image-gen model <name>|accounts set|mode <enabled|images_only|disabled>` (`update_image_generation_model`, `update_image_generation_accounts`)
    - `access-scope <localhost|lan>` (`update_access_scope`)
    - `client-host <localhost|127.0.0.1>` (`update_client_base_url_host`)
    - `stats query|account-window|clear` (`query_stats`, `query_account_window_stats`, `clear_stats`)
    - `logs query [--limit --offset --account --model --api-key --status --since --until]` (`query_request_logs`)
    - `test` / `chat-test --model <m> --prompt <p> [--stream]` (`test`, `chat_test`, `chat_test_stream`)
    - `instance-gateways list|stop <instance> <kind>|restart <instance> <kind>` (`codex_{list,stop,restart}_instance_gateway`)
  - **Model Providers (`cockpit codex provider`)** — 10 commands:
    - `list` / `save --file <json>` (`load/save_codex_model_providers`)
    - `groups list|save --file <json>` (`load/save_codex_account_groups`)
    - `test <provider>` (`codex_test_model_provider_connection`)
    - `chat-test-batch --file <json>` / `cancel` (`codex_model_provider_chat_test_batch`, `codex_cancel_model_provider_chat_test`)
    - `models <provider>` (`codex_list_model_provider_models`)
    - `usage <provider>` (`codex_query_model_provider_usage`)
    - `openai-usage --admin-key-env <ENV> [--api-key-id --project-id --range]` (`codex_query_openai_api_usage`)
    - `managed-lb-id` (`codex_managed_lb_provider_id`)
  - **Wakeup (`cockpit codex wakeup`)** — 12 commands:
    - `cli-status`, `runtime-config set --codex-cli <p> --node <p>`, `overview`, `state get|save --file`, `history list|clear`, `cancel <scope>`, `release <scope>`, `test`, `run <task-id>`, `run-enabled`
  - **Task Queue (`cockpit codex queue`)** — 11 commands:
    - `status`, `add --title --prompt --cwd [--source local|ssh --server --thread --model --delivery wait|steer --start-at]`, `update <id>`, `delete <id>`, `reorder <id>...`, `retry <id>`, `clear-completed`, `config get|set [--mode sequential|concurrent --max <n> --auto-dispatch <bool>]`, `projects`, `threads [--cwd]`, `dispatch`
  - **Auto-Resume (`cockpit codex auto-resume`)** — 7 commands:
    - `detect`, `resume <id>`, `list`, `clear`, `delete <id>`, `exclude list|add|remove <id>`
  - **Pelican (`cockpit codex pelican`)** — 15 commands:
    - `start --file <json>` / flags, `retry <batch> <item>`, `active`, `get <batch>`, `history [--offset --limit]`, `retention get|set <days>`, `cleanup-expired`, `clear-all`, `cancel <batch>`, `dismiss <batch>`, `artifact <batch> <item> [--out <file>]`, `delete <batch>`, `preview <batch> <item>` (writes HTML/prints path or opens system browser; returns `ERR_GUI_REQUIRED` in headless mode without `--out`).

- **`cockpit claude`**:
  - `plan <account> <plan>`, `note <account> --text ...`, `desktop-login start|complete|cancel`, `desktop-component storage|uninstall`
  - `gateway import|update|list-models` (`import/update_claude_desktop_gateway`, `claude_desktop_gateway_list_models`)
  - `cli launch-command|exec|launch` (`claude_{get,execute}_cli_launch_command`, `claude_launch_cli`)
  - `verify-window` (opens system browser or prints URL; notes GUI window fallback)

- **`cockpit windsurf`**: `add-password` / `add-passwords-batch --file <txt|json>` (reads passwords from stdin/file, never argv required!), `submit-callback`, `inject-vscode`.
- **`cockpit kiro`**: `submit-callback`, `inject-vscode`, OAuth start options.
- **`cockpit cursor`**: `add-token`, `inject`.
- **`cockpit github-copilot` (`ghcp`)**: `add-token`, `inject-vscode`.
- **`cockpit grok`**: `cli status|install|set-path <p>`, `working-dir <account> <dir>`, `force-refresh <account>`, `instance launch-command|exec`.
- **`cockpit codebuddy` (`cb`)**: `sessions list`, `inject-vscode`.
- **`cockpit codebuddy-cn` (`cbcn`)**: `sync-to-workbuddy`, `inject-vscode`.
- **`cockpit workbuddy` (`wb`)**: `sync-to-codebuddy-cn`, `checkin status|run`, `auto-checkin config get|set|migrate|logs list|logs clear|run-now`, `webview status` (prints `supported: false` / GUI-only note in CLI).
- **`cockpit qoder`**: `login-peek`, `inject`.
- **`cockpit zed`**: `login-peek`, `submit-callback`, `logout`, `runtime status|start|stop|restart|focus`.
- **`cockpit zcode`**: `add-api-key`, `submit-callback`, `open-window` (prints URL in headless mode), `inject`.
- **`cockpit trae`** (and alias commands `trae-solo`, `trae-cn`, `trae-solo-cn`): `--variant <v>`, `refresh --platform <v>`, `checkin status|claim`, `auto-checkin config|logs|run` (migrated from frontend `traeAutoCheckinService.ts`).

---

### 5.5 Unified `cockpit instance` (All 15 Instance Platforms)

Covers all 15 platforms (`antigravity`, `antigravity-legacy`, `codex`, `claude`, `github-copilot`, `windsurf`, `kiro`, `cursor`, `grok`, `codebuddy`, `codebuddy-cn`, `qoder`, `zcode`, `trae`, `workbuddy`):

| Subcommand | Description |
| --- | --- |
| `defaults <platform>` | Show default instance settings (`*_get_instance_defaults`) |
| `list <platform>` | List profiles, bound accounts, PIDs, launch mode, paths |
| `create <platform> --name <n> [--dir <d> --bind <acc> --extra-args <s> --mode <m> --working-dir <w>]` | Create instance profile |
| `update <platform> <instance> [...]` | Update profile settings |
| `delete <platform> <instance>` | Delete instance profile |
| `start <platform> <instance>` / `cancel-start` (Codex) | Start instance (and optional bound account/gateway) |
| `stop <platform> <instance>` | Stop instance |
| `open-window <platform> <instance>` | Open/focus instance window (best-effort OS focus; warns if headless) |
| `close-all <platform>` | Close all running instances for platform |
| `launch-command <platform> <instance> [--preview]` | Print launch command (`codex`, `claude`, `grok`) |
| `exec-launch <platform> <instance>` | Execute CLI launch command (`codex`, `claude`, `grok`) |

**Codex-only instance & session subcommands (`cockpit codex instance ...` / `cockpit codex session ...`)**:
- `quick-config get|set <instance>`, `context-management set <instance>`, `model-catalog set <instance>`, `configure <instance> --file <json>`, `config-toml open <instance>`, `focus-runtime-owner <instance>`
- `session list [--instance] [--search] [--provider]` (`codex_list_sessions_across_instances`)
- `session token-stats` (`codex_get_session_token_stats_across_instances`)
- `session usage query|sync` (`codex_query_session_usage`, `codex_sync_session_usage`)
- `session sync-threads` / `sync-to <target-instance>` (`codex_sync_threads_across_instances`, `codex_sync_sessions_to_instance`)
- `session visibility repair|providers|instances` (`codex_repair_session_visibility_across_instances`, etc.)
- `session trash move <ids>|list|restore <ids>|delete <ids>|empty`
- `session export [--preview] --out <path>` / `session import [--preview] --file <path>`
- `session open-location <id>` / `session open-rollout <id>` (prints path in `--no-gui`/headless mode)

---

### 5.6 `cockpit group` & `cockpit ssh`

- **`cockpit group`**:
  - `get`, `save --file <json>`, `set-model <model-id> <group-id>`, `remove-model <model-id>`, `rename <group-id> <name>`, `delete <group-id>`, `reorder <group-id>...`, `display` (top 3 display groups)
  - `account list|save --platform antigravity|codex --file <json>`
- **`cockpit ssh`**:
  - `list`, `config-hosts` (`~/.ssh/config` discovery), `add`/`update` (`upsert_ssh_server`), `delete <id>`, `select <id|none> [--platform codex|antigravity]`, `test <id>`
  - `sync-codex [--server <id>]`, `sync-antigravity [--server <id>] [--account <acc>]`
  - *(Legacy `codex_ssh_*` commands transparently alias into `cockpit ssh`.)*

---

### 5.7 `cockpit wakeup` (Antigravity Wakeup & Verification)

Maps all 17 `commands::wakeup::*` commands (with unified disk-backed `wakeup_tasks.json`):
- `runtime-ready` (`wakeup_ensure_runtime_ready`)
- `ls-version-mode get|set <mode>` (`wakeup_set_official_ls_version_mode`)
- `models` (`fetch_available_models`)
- `crontab validate <expr>` (`wakeup_validate_crontab`)
- `trigger [--account --model --prompt --max-tokens]` (`trigger_wakeup`)
- `task list|add|update|enable|disable|delete|sync --file <json>` (`wakeup_sync_state`)
- `run-enabled` (`wakeup_run_enabled_tasks`)
- `history list|add|clear` (`wakeup_{load,add,clear}_history`)
- `confirm <task-id>` / `cancel <task-id>` / `check-timeouts`
- `verification status|history list|history delete <id>|run-batch [--file|--accounts]`

---

### 5.8 `cockpit mfa` (2FA / MFA Vault — Full Parity for `TwoFactorAuthPage.tsx`)

- `list` (`--sort asc|desc`, `--search`)
- `code <id|name|secret>` (`--watch` 1s ticker with remaining countdown, `--copy` optional clipboard)
- `add <secret-or-otpauth-uri>` (`--name`, `--remark`, `--stdin`)
- `import-migration <otpauth-migration-uri>` (decodes Google Authenticator protobuf batch; `--save-all` or interactive select)
- `scan-qr <image-file>` (decodes QR via Rust `rqrr` / `image` crate — replaces browser canvas + `jsqr`!)
- `rename <id> <new-name>`, `remark <id> <text>`, `delete <id>...`
- `import <json-file|->`, `export [--out <file>]` (compatible with `twofa_saved_export_YYYY-MM-DD.json`)
- `history list|clear|reload <id>`

### 5.9 `cockpit relay` (Full Parity for `ApiKeyFunPage.tsx`)

- `list`, `add --name <n> [--key-env|--stdin]`, `rename <id> <name>`, `delete <id>`, `show <id> [--reveal-secrets]`
- `usage <id>` (queries `sub2api` usage endpoint)
- `models <id>` (lists available models and indicates Codex/Claude compatibility)
- `add-to-codex <id>` / `add-to-claude <id>` (creates provider/account directly — replaces GUI prefill event!)

---

### 5.10 `cockpit backup` & `cockpit transfer`

- **`cockpit backup local`**:
  - `settings get|set [--enabled --include-accounts --include-config --retention-days]`
  - `list`, `create [--note]` (`write_auto_backup_file` + `update_auto_backup_last_run`), `read <name>`, `copy <name> <dest>`, `delete <name>`, `cleanup`, `cleanup-behavior`, `usage`, `open-dir`
  - `dir preview <new-dir>|set <new-dir>|cancel` (`preview/change/cancel_backup_directory_change`)
- **`cockpit backup webdav`**:
  - `settings get|set [--enabled --url --username --password-env|--password-stdin --remote-dir --retention-days]`
  - `test`, `upload [<file>]`, `list`, `download <remote-name> [--out <file>]`, `delete <remote-name>`
- **`cockpit transfer`**:
  - `export [--out <file>] [--include-config --include-instances --include-accounts --include-mfa --include-relay --include-prefs]`
  - `import <file> [--dry-run] [--preserve-webdav]` *(preserves WebDAV settings/history by default, matching `data_transfer_apply_user_config`!)*
  - `config get|apply <file>`, `instances get <platform>|replace <platform> <file>`

---

### 5.11 `cockpit config`, `logs`, `update`, `announce`, `remote-config`, `import`, `system`, `manual`

- **`cockpit config`**:
  - `list [--section <s>] [--modified]`, `get <key>`, `set <key> <value>`, `unset <key>`, `reset [<key>|--all]`, `diff`, `edit` (`$EDITOR` with validation on save), `validate`, `schema`
  - Also exposes dedicated helper subcommands:
    - `config network get|set` (`ws`, `report`, `proxy`)
    - `config diagnostics get|set` (`error_reporting_enabled`, `error_reporting_debug`)
    - `config refresh get|set [<platform> <minutes>]` (all 18 refresh intervals + current-account overrides!)
    - `config tray-layout get|set --file <json>` (`tray_layout.json`)
    - `config ui-prefs get|set|unset <key>` (`ui_preferences.json`)
    - `config memory list|dismiss <flag>|set-list <key> <items>` (`user_memory.json`)
    - `config terminals list` (`get_available_terminals`)
    - `config paths detect [<platform>]|scan [<platform>]|scan-claude-desktop|set <platform> <path>|set-scan-roots <claude|trae*> <roots>`
    - `config antigravity-version [--full]` (`get_antigravity_installed_version_info`)
    - `config auto-launch <on|off|status>`
- **`cockpit logs`**:
  - `list`, `tail [--file <name>] [-n <lines>]`, `follow` (`-f`, `--file`), `snapshot [--lines <n>]`, `open-dir`
- **`cockpit update`**:
  - `check [--force]`, `status`, `settings get|set [--auto-check --interval-hours --auto-install --remind --skip-version]`, `history [--locale --limit]`, `version-jump`, `pending-notes set`, `runtime-info`, `install-linux [--expected-version]`, `log <level> <msg>`
- **`cockpit announce`**:
  - `list`, `mark-read <id>`, `mark-all-read`, `refresh`, `top-right-ad [--refresh]`, `sponsor [--refresh]`, `sync-sponsor-routes`
- **`cockpit remote-config`**: `get`, `refresh`
- **`cockpit import`**:
  - `url <cockpit://...|zcode://...>` (`external_import` parsing/fetch/dispatch)
  - `pending` (`external_import_take_pending`)
  - `old-tools` (`import_from_old_tools`)
  - `scan-local` (`scan_auto_local_import`)
- **`cockpit system`**:
  - `data-dir [--open]`, `downloads-dir`, `open <path>`, `save-text-file <path>`, `delete-corrupted <path>`, `pending-auto-restores`, `wakeup-override <on|off>`, `windows-elevated-close <pids...>`, `diagnostics capture <event>`
  - `doctor` (checks permissions, file locks, corrupted JSONs, sidecar binary, `codex`/`node`/`grok` CLIs, WS/report ports, proxy reachability, daemon health, encryption key presence, disk space)
- **`cockpit manual`**: `[<section>] [--search <q>]` (offline rendering of all 8 `ManualPage.tsx` sections: `quick-start`, `dashboard`, `antigravity`, `providers`, `instances`, `wakeup`, `settings`, `data-and-privacy`)
- **`cockpit completions <shell>`** & **`cockpit schema [--target config|commands|envelope]`**

---

## 6. Complete Settings Reference Matrix

### 6.1 All 186 `UserConfig` Fields → `cockpit config` Dot-Keys

Every single field in [config.rs](../src-tauri/src/modules/config.rs) maps 1:1 to a typed CLI key (plus original `snake_case` accepted as an alias):

#### Network, Proxy, WebSocket, Report & External Network (10 fields)
| `UserConfig` field | CLI key | Type | Default | Scope |
| --- | --- | --- | --- | --- |
| `ws_enabled` | `network.ws.enabled` | `bool` | `true` | Daemon / GUI |
| `ws_port` | `network.ws.port` | `u16` | `19528` | Daemon / GUI |
| `report_enabled` | `network.report.enabled` | `bool` | `false` | Daemon / GUI |
| `report_port` | `network.report.port` | `u16` | `18081` | Daemon / GUI |
| `report_token` | `network.report.token` | `String` | `"change-this-token"` | Daemon / GUI (masked) |
| `global_proxy_enabled` | `network.proxy.enabled` | `bool` | `false` | CLI + Daemon + GUI |
| `global_proxy_url` | `network.proxy.url` | `String` | `""` | CLI + Daemon + GUI |
| `global_proxy_no_proxy` | `network.proxy.no_proxy` | `String` | `"127.0.0.1,localhost,::1"` | CLI + Daemon + GUI |
| `external_network_enabled` | `network.external_enabled` | `bool` | `true` | CLI + Daemon + GUI |
| `webdav_allowed_domains` | `webdav.allowed_domains` | `String` | `""` | CLI + Daemon + GUI |

#### Diagnostics, General & Appearance (10 fields)
| `UserConfig` field | CLI key | Type | Default | Scope |
| --- | --- | --- | --- | --- |
| `diagnostics_error_reporting_enabled` | `diagnostics.error_reporting.enabled` | `bool` | `true` | CLI + Daemon + GUI |
| `diagnostics_error_reporting_debug` | `diagnostics.error_reporting.debug` | `bool` | `false` | CLI + Daemon + GUI |
| `language` | `general.language` | `String` | `"zh-cn"` | CLI + GUI |
| `default_terminal` | `general.default_terminal` | `String` | `"system"` | CLI + GUI |
| `theme` | `ui.theme` | `String` | `"system"` | Shared (GUI visual) |
| `theme_color` | `ui.theme_color` | `String` | `"default"` | Shared (GUI visual) |
| `reduced_motion_enabled` | `ui.reduced_motion` | `bool` | `false` | Shared (GUI visual) |
| `ui_scale` | `ui.scale` | `f64` | `1.0` | Shared (GUI visual, 0.3–2.0) |
| `top_right_ad_visible` | `ui.top_right_ad_visible` | `bool` | `true` | Shared (GUI visual) |
| `startup_page` | `ui.startup_page` | `String` | `"last"` | Shared (GUI visual) |

#### Window, Tray, Menu Bar & Floating Card (12 fields)
| `UserConfig` field | CLI key | Type | Default | Scope |
| --- | --- | --- | --- | --- |
| `close_behavior` | `window.close_behavior` | `ask\|minimize\|quit` | `ask` | Shared (GUI) |
| `minimize_behavior` | `window.minimize_behavior` | `dock_and_tray\|tray_only` | `dock_and_tray` | Shared (GUI, macOS) |
| `hide_dock_icon` | `window.hide_dock_icon` | `bool` | `false` | Shared (GUI, macOS) |
| `tray_icon_style` | `tray.icon_style` | `template\|color` | `template` | Shared (GUI, macOS) |
| `menu_bar_quota_enabled` | `menu_bar.quota_enabled` | `bool` | `false` | Shared (GUI, macOS) |
| `menu_bar_show_account_prefix` | `menu_bar.show_account_prefix` | `bool` | `true` | Shared (GUI, macOS) |
| `menu_bar_quota_platform` | `menu_bar.quota_platform` | `String` | `"codex"` | Shared (GUI, macOS) |
| `floating_card_show_on_startup` | `floating_card.show_on_startup` | `bool` | `false` | Shared (GUI) |
| `floating_card_always_on_top` | `floating_card.always_on_top` | `bool` | `false` | Shared (GUI) |
| `floating_card_confirm_on_close` | `floating_card.confirm_on_close` | `bool` | `true` | Shared (GUI) |
| `floating_card_position_x` | `floating_card.position_x` | `Option<i32>` | `None` | Shared (GUI) |
| `floating_card_position_y` | `floating_card.position_y` | `Option<i32>` | `None` | Shared (GUI) |

#### Startup, Lifecycle & Background Services (10 fields)
| `UserConfig` field | CLI key | Type | Default | Scope |
| --- | --- | --- | --- | --- |
| `startup_minimized` | `window.startup_minimized` | `bool` | `false` | Shared (GUI) |
| `startup_minimized_default_off_migrated` | `window.startup_minimized_migrated` | `bool` | `true` | Internal migration |
| `remember_main_window_state` | `window.remember_state` | `bool` | `false` | Shared (GUI) |
| `app_auto_launch_enabled` | `lifecycle.auto_launch` | `bool` | `false` | CLI + GUI |
| `token_keeper_enabled` | `services.token_keeper` | `bool` | `true` | Daemon + GUI |
| `auto_import_from_local_enabled` | `services.auto_import_local` | `bool` | `false` | Daemon + GUI |
| `antigravity_startup_wakeup_enabled` | `antigravity.startup_wakeup.enabled` | `bool` | `false` | Daemon + GUI |
| `antigravity_startup_wakeup_delay_seconds` | `antigravity.startup_wakeup.delay_seconds` | `i32` | `0` | Daemon + GUI (0–86400) |
| `codex_startup_wakeup_enabled` | `codex.startup_wakeup.enabled` | `bool` | `false` | Daemon + GUI |
| `codex_startup_wakeup_delay_seconds` | `codex.startup_wakeup.delay_seconds` | `i32` | `0` | Daemon + GUI (0–86400) |

#### Auto-Backup & WebDAV Sync (17 fields)
| `UserConfig` field | CLI key | Type | Default | Scope |
| --- | --- | --- | --- | --- |
| `auto_backup_enabled` | `backup.enabled` | `bool` | `true` | Daemon + GUI |
| `auto_backup_include_accounts` | `backup.include_accounts` | `bool` | `true` | CLI + Daemon + GUI |
| `auto_backup_include_config` | `backup.include_config` | `bool` | `true` | CLI + Daemon + GUI |
| `auto_backup_retention_days` | `backup.retention_days` | `i32` | `15` | CLI + Daemon + GUI |
| `auto_backup_retention_days_migrated` | `backup.retention_days_migrated` | `bool` | `true` | Internal migration |
| `auto_backup_last_backup_at` | `backup.last_backup_at` | `Option<String>` | `None` | Read-only / auto |
| `backup_directory` | `backup.directory` | `String` | `""` | CLI + Daemon + GUI |
| `webdav_sync_enabled` | `webdav.enabled` | `bool` | `true` | CLI + Daemon + GUI |
| `webdav_sync_url` | `webdav.url` | `String` | `"https://dav.jianguoyun.com/dav/"` | CLI + Daemon + GUI |
| `webdav_sync_username` | `webdav.username` | `String` | `""` | CLI + Daemon + GUI |
| `webdav_sync_password` | `webdav.password` | `String` | `""` | CLI + Daemon + GUI (masked) |
| `webdav_sync_remote_dir` | `webdav.remote_dir` | `String` | `"cockpit-tools"` | CLI + Daemon + GUI |
| `webdav_sync_retention_days` | `webdav.retention_days` | `i32` | `15` | CLI + Daemon + GUI |
| `webdav_sync_last_upload_at` | `webdav.last_upload_at` | `Option<String>` | `None` | Read-only / auto |
| `webdav_sync_last_upload_file_name` | `webdav.last_upload_file_name` | `Option<String>` | `None` | Read-only / auto |
| `webdav_sync_last_download_at` | `webdav.last_download_at` | `Option<String>` | `None` | Read-only / auto |
| `webdav_sync_last_download_file_name` | `webdav.last_download_file_name` | `Option<String>` | `None` | Read-only / auto |

#### Auto-Refresh Intervals (18 fields — `-1` disables, `>0` minutes)
| `UserConfig` field | CLI key | Default |
| --- | --- | ---: |
| `auto_refresh_minutes` | `refresh.antigravity` | `10` |
| `codex_auto_refresh_minutes` | `refresh.codex` | `10` |
| `zed_auto_refresh_minutes` | `refresh.zed` | `10` |
| `ghcp_auto_refresh_minutes` | `refresh.github_copilot` | `10` |
| `windsurf_auto_refresh_minutes` | `refresh.windsurf` | `10` |
| `kiro_auto_refresh_minutes` | `refresh.kiro` | `10` |
| `cursor_auto_refresh_minutes` | `refresh.cursor` | `10` |
| `grok_auto_refresh_minutes` | `refresh.grok` | `10` |
| `claude_auto_refresh_minutes` | `refresh.claude` | `10` |
| `codebuddy_auto_refresh_minutes` | `refresh.codebuddy` | `10` |
| `codebuddy_cn_auto_refresh_minutes` | `refresh.codebuddy_cn` | `10` |
| `workbuddy_auto_refresh_minutes` | `refresh.workbuddy` | `10` |
| `qoder_auto_refresh_minutes` | `refresh.qoder` | `10` |
| `zcode_auto_refresh_minutes` | `refresh.zcode` | `10` |
| `trae_auto_refresh_minutes` | `refresh.trae` | `10` |
| `trae_solo_auto_refresh_minutes` | `refresh.trae_solo` | `10` |
| `trae_cn_auto_refresh_minutes` | `refresh.trae_cn` | `10` |
| `trae_solo_cn_auto_refresh_minutes` | `refresh.trae_solo_cn` | `10` |

#### Quota Alerts & Display (37 fields)
| Platform | Enabled field / key (`bool`, default `false`) | Threshold field / key (`i32`, default `20`) | Extra |
| --- | --- | --- | --- |
| Antigravity | `quota_alert_enabled` → `alert.antigravity.enabled` | `quota_alert_threshold` → `alert.antigravity.threshold` | — |
| Codex | `codex_quota_alert_enabled` → `alert.codex.enabled` | `codex_quota_alert_threshold` → `alert.codex.threshold` | `codex_quota_alert_primary_threshold` (`alert.codex.primary_threshold`, `20`), `codex_quota_alert_secondary_threshold` (`alert.codex.secondary_threshold`, `20`) |
| Zed | `zed_quota_alert_enabled` → `alert.zed.enabled` | `zed_quota_alert_threshold` → `alert.zed.threshold` | — |
| GitHub Copilot | `ghcp_quota_alert_enabled` → `alert.github_copilot.enabled` | `ghcp_quota_alert_threshold` → `alert.github_copilot.threshold` | — |
| Windsurf | `windsurf_quota_alert_enabled` → `alert.windsurf.enabled` | `windsurf_quota_alert_threshold` → `alert.windsurf.threshold` | — |
| Kiro | `kiro_quota_alert_enabled` → `alert.kiro.enabled` | `kiro_quota_alert_threshold` → `alert.kiro.threshold` | — |
| Cursor | `cursor_quota_alert_enabled` → `alert.cursor.enabled` | `cursor_quota_alert_threshold` → `alert.cursor.threshold` | — |
| Grok | `grok_quota_alert_enabled` → `alert.grok.enabled` | `grok_quota_alert_threshold` → `alert.grok.threshold` | — |
| Claude | `claude_quota_alert_enabled` → `alert.claude.enabled` | `claude_quota_alert_threshold` → `alert.claude.threshold` | `claude_quota_display_remaining` (`claude.quota_display_remaining`, `false`) |
| CodeBuddy | `codebuddy_quota_alert_enabled` → `alert.codebuddy.enabled` | `codebuddy_quota_alert_threshold` → `alert.codebuddy.threshold` | — |
| CodeBuddy CN | `codebuddy_cn_quota_alert_enabled` → `alert.codebuddy_cn.enabled` | `codebuddy_cn_quota_alert_threshold` → `alert.codebuddy_cn.threshold` | — |
| Qoder | `qoder_quota_alert_enabled` → `alert.qoder.enabled` | `qoder_quota_alert_threshold` → `alert.qoder.threshold` | — |
| Trae | `trae_quota_alert_enabled` → `alert.trae.enabled` | `trae_quota_alert_threshold` → `alert.trae.threshold` | — |
| Trae Solo | `trae_solo_quota_alert_enabled` → `alert.trae_solo.enabled` | `trae_solo_quota_alert_threshold` → `alert.trae_solo.threshold` | — |
| Trae CN | `trae_cn_quota_alert_enabled` → `alert.trae_cn.enabled` | `trae_cn_quota_alert_threshold` → `alert.trae_cn.threshold` | — |
| Trae Solo CN | `trae_solo_cn_quota_alert_enabled` → `alert.trae_solo_cn.enabled` | `trae_solo_cn_quota_alert_threshold` → `alert.trae_solo_cn.threshold` | — |
| WorkBuddy | `workbuddy_quota_alert_enabled` → `alert.workbuddy.enabled` | `workbuddy_quota_alert_threshold` → `alert.workbuddy.threshold` | — |

#### Application Paths & Scan Roots (25 fields — all `String` default `""` except `grok_cli_path: Option<String>`)
`opencode_app_path`, `antigravity_app_path`, `codex_app_path`, `codex_specified_app_path`, `grok_cli_path`, `claude_app_path`, `claude_app_scan_roots`, `zed_app_path`, `vscode_app_path`, `windsurf_app_path`, `kiro_app_path`, `cursor_app_path`, `codebuddy_app_path`, `codebuddy_cn_app_path`, `qoder_app_path`, `zcode_app_path`, `trae_app_path`, `trae_solo_app_path`, `trae_cn_app_path`, `trae_solo_cn_app_path`, `trae_app_scan_roots`, `trae_solo_app_scan_roots`, `trae_cn_app_scan_roots`, `trae_solo_cn_app_scan_roots`, `workbuddy_app_path` → mapped to `paths.<platform>` and `paths.<platform>.scan_roots`.

#### Platform Switch, Sync, Session Sharing & Integration Behavior (29 fields)
| `UserConfig` field | CLI key | Type | Default |
| --- | --- | --- | --- |
| `codex_sync_wsl` | `codex.sync_wsl` | `bool` | `false` |
| `codex_wsl_config_dir` | `codex.wsl_config_dir` | `String` | `""` |
| `codex_app_ui_injection_enabled` | `codex.app_ui_injection` | `bool` | `true` |
| `codex_oauth_app_version` | `codex.oauth_app_version` | `String` | `""` |
| `codex_launch_on_switch` | `codex.launch_on_switch` | `bool` | `true` |
| `codex_auto_restore_takeover_on_launch` | `codex.auto_restore_takeover_on_launch` | `bool` | `true` |
| `codex_restart_specified_app_on_switch` | `codex.restart_specified_app_on_switch` | `bool` | `false` |
| `codex_local_access_entry_visible` | `codex.local_access_entry_visible` | `bool` | `true` |
| `codex_hide_relay_quota` | `codex.hide_relay_quota` | `bool` | `false` |
| `codex_auto_apply_reset_before_expiration_enabled` | `codex.auto_apply_reset_before_expiration` | `bool` | `true` |
| `opencode_sync_on_switch` | `codex.opencode.sync_on_switch` | `bool` | `false` |
| `opencode_auth_overwrite_on_switch` | `codex.opencode.auth_overwrite_on_switch` | `bool` | `false` |
| `openclaw_auth_overwrite_on_switch` | `codex.openclaw.auth_overwrite_on_switch` | `bool` | `false` |
| `hermes_auth_overwrite_on_switch` | `codex.hermes.auth_overwrite_on_switch` | `bool` | `false` |
| `antigravity_launch_on_switch` | `antigravity.launch_on_switch` | `bool` | `true` |
| `antigravity_dual_switch_no_restart_enabled` | `antigravity.dual_switch_no_restart` | `bool` | `false` |
| `ghcp_opencode_sync_on_switch` | `github_copilot.opencode.sync_on_switch` | `bool` | `false` |
| `ghcp_opencode_auth_overwrite_on_switch` | `github_copilot.opencode.auth_overwrite_on_switch` | `bool` | `false` |
| `ghcp_launch_on_switch` | `github_copilot.launch_on_switch` | `bool` | `true` |
| `grok_sync_official_auth_on_switch` | `grok.sync_official_auth_on_switch` | `bool` | `false` |
| `grok_opencode_sync_on_switch` | `grok.opencode.sync_on_switch` | `bool` | `false` |
| `grok_opencode_auth_overwrite_on_switch` | `grok.opencode.auth_overwrite_on_switch` | `bool` | `false` |
| `codebuddy_share_sessions_on_switch` | `codebuddy.share_sessions_on_switch` | `bool` | `false` |
| `codebuddy_cn_share_sessions_on_switch` | `codebuddy_cn.share_sessions_on_switch` | `bool` | `false` |
| `workbuddy_share_sessions_on_switch` | `workbuddy.share_sessions_on_switch` | `bool` | `true` |
| `trae_share_sessions_on_switch` | `trae.share_sessions_on_switch` | `bool` | `false` |
| `trae_solo_share_sessions_on_switch` | `trae_solo.share_sessions_on_switch` | `bool` | `false` |
| `trae_cn_share_sessions_on_switch` | `trae_cn.share_sessions_on_switch` | `bool` | `false` |
| `trae_solo_cn_share_sessions_on_switch` | `trae_solo_cn.share_sessions_on_switch` | `bool` | `false` |

#### Auto-Switch & Auto-Resume (18 fields)
| `UserConfig` field | CLI key | Type | Default |
| --- | --- | --- | --- |
| `auto_switch_enabled` | `auto_switch.antigravity.enabled` | `bool` | `false` |
| `auto_switch_threshold` | `auto_switch.antigravity.threshold` | `i32` | `5` |
| `auto_switch_credits_enabled` | `auto_switch.antigravity.credits_enabled` | `bool` | `false` |
| `auto_switch_credits_threshold` | `auto_switch.antigravity.credits_threshold` | `i32` | `5` |
| `auto_switch_scope_mode` | `auto_switch.antigravity.scope_mode` | `any_group\|selected_groups` | `"any_group"` |
| `auto_switch_selected_group_ids` | `auto_switch.antigravity.selected_group_ids` | `Vec<String>` | `[]` |
| `auto_switch_account_scope_mode` | `auto_switch.antigravity.account_scope_mode` | `all_accounts\|selected_accounts\|excluded_accounts` | `"all_accounts"` |
| `auto_switch_selected_account_ids` | `auto_switch.antigravity.selected_account_ids` | `Vec<String>` | `[]` |
| `codex_auto_switch_enabled` | `auto_switch.codex.enabled` | `bool` | `false` |
| `codex_auto_switch_primary_threshold` | `auto_switch.codex.primary_threshold` | `i32` | `20` |
| `codex_auto_switch_secondary_threshold` | `auto_switch.codex.secondary_threshold` | `i32` | `20` |
| `codex_auto_switch_account_scope_mode` | `auto_switch.codex.account_scope_mode` | `all_accounts\|selected_accounts\|excluded_accounts` | `"all_accounts"` |
| `codex_auto_switch_selected_account_ids` | `auto_switch.codex.selected_account_ids` | `Vec<String>` | `[]` |
| `codex_auto_resume_interrupted_tasks_enabled` | `auto_resume.codex.enabled` | `bool` | `false` |
| `codex_auto_resume_sync_ssh` | `auto_resume.codex.sync_ssh` | `bool` | `true` |
| `codex_auto_resume_retry_forever` | `auto_resume.codex.retry_forever` | `bool` | `true` |
| `antigravity_auto_resume_interrupted_tasks_enabled` | `auto_resume.antigravity.enabled` | `bool` | `false` |
| `antigravity_auto_resume_sync_ssh` | `auto_resume.antigravity.sync_ssh` | `bool` | `true` |

> **Exact `UserConfig` field count verification**: `10 + 10 + 12 + 10 + 17 + 18 + 37 + 25 + 29 + 18 = 186` ✅

### 6.2 Non-`UserConfig` Settings Stores

| Store | Fields | CLI Access |
| --- | --- | --- |
| Update settings (`update_checker`) | `auto_check`, `check_interval_hours`, `auto_install`, `last_run_version`, `remind_on_update`, `skipped_version`, `last_check_time` | `cockpit update settings get\|set` |
| Model groups (`group_settings.json`) | `group_mappings`, `group_names`, `group_order`, `updated_at`, `updated_by` | `cockpit group ...` |
| Tray layout (`tray_layout.json`) | `sort_mode`, `ordered_platform_ids`, `tray_platform_ids`, `ordered_entry_ids`, `platform_groups` | `cockpit config tray-layout` |
| UI preferences (`ui_preferences.json`) | Arbitrary `BTreeMap<String, String>` incl. `agtools.platform_layout.v1` + migrated frontend prefs | `cockpit config ui-prefs` |
| User memory (`user_memory.json`) | Dismissed flags (`codex.gateway_guide`, `codex.local_access_risk_notice`, `side_nav.hide_classic_switch_prompt`), unlock flag (`antigravity.seamless_switch_unlocked`), custom sort lists | `cockpit config memory` |
| WorkBuddy auto-checkin | `enabled`, `start_time`, `end_time`, `last_checked_date`, `account_schedules` | `cockpit workbuddy auto-checkin config` |
| Trae auto-checkin *(migrated)* | `config`, `logs`, `checkin_device_id` | `cockpit trae auto-checkin config` |
| Codex task queue config | `concurrency_mode`, `max_concurrent_tasks`, `auto_dispatch` | `cockpit codex queue config` |
| Codex wakeup runtime config | `codex_cli_path`, `node_path` | `cockpit codex wakeup runtime-config` |
| Codex API service speed | `speed` (`standard\|fast`) | `cockpit codex api-service-speed` |
| Codex Local Access (`CodexLocalAccessCollection`) | `enabled`, `port`, `api_key`, `api_keys[]`, `access_scope`, `client_base_url_host`, `image_generation_{mode,model,account_policies,account_ids}`, `gateway_mode`, `upstream_proxy_url`, `routing_strategy`, `custom_routing_rules[]`, `account_model_rules[]`, `model_aliases[]`, `suppress_oauth_model_alias`, `model_pricing_version`, `model_pricings[]`, `excluded_models[]`, `session_affinity`, `session_affinity_ttl_ms`, `responses_websockets_enabled`, `max_retry_credentials`, `max_retry_interval_ms`, `timeouts` (21 fields), `active_timeout_preset_id`, `timeout_presets[]`, `disable_cooling`, `restrict_free_accounts`, `debug_logs`, `immediate_sse_response`, `max_concurrent_image_requests`, `max_account_concurrency`, `account_concurrency_wait_ms`, `bound_oauth_account_id`, `bound_oauth_quota_reserve`, `account_ids[]` | `cockpit codex api ...` |
| Codex Pelican retention | `retention_days` | `cockpit codex pelican retention` |
| Codex auto-reset *(migrated)* | Armed accounts map + threshold (`0` or `1`) per profile | `cockpit codex auto-reset` |

---

## 7. Headless Daemon Design (`cockpit daemon`)

### 7.1 Background Services Consolidated from Rust `setup()` + React `App.tsx`

| # | Background Loop | Current Owner | Daemon Task | Controlled By |
| ---: | --- | --- | --- | --- |
| 1 | WebSocket server (`:19528`) | `src-tauri/src/lib.rs` | `ws_server` | `network.ws.enabled`, `network.ws.port` |
| 2 | Web Report HTTP server (`:18081`) | `src-tauri/src/lib.rs` | `web_report_server` | `network.report.enabled`, `network.report.port`, `network.report.token` |
| 3 | Codex Local Access + instance gateways restore & watchdog | `src-tauri/src/lib.rs` + `codex_instance_gateway_watchdog` | `gateway_supervisor` | `codex_local_access.json` + instance bindings |
| 4 | Codex app injection restore | `src-tauri/src/lib.rs` | `codex_app_injection_task` | `codex.app_ui_injection` |
| 5 | Pending OAuth listeners restore (Codex, Windsurf, Kiro, Trae, Zed) | `src-tauri/src/lib.rs` | `oauth_listener_supervisor` | Pending `*_oauth_pending.json` |
| 6 | Provider token keeper | `src-tauri/src/lib.rs` | `token_keeper` | `services.token_keeper` |
| 7 | Auto local import scanner | `src-tauri/src/lib.rs` | `auto_local_import` | `services.auto_import_local` |
| 8 | Codex temp-login cleanup loop | `src-tauri/src/lib.rs` | `temp_login_gc` | Always on |
| 9 | Antigravity & Codex wakeup schedulers + startup wakeup | `src-tauri/src/lib.rs` + `App.tsx` | `wakeup_scheduler`, `codex_wakeup_scheduler` | `wakeup_tasks.json`, `*_startup_wakeup_*` |
| 10 | WorkBuddy (+ migrated Trae) auto check-in schedulers | `src-tauri/src/lib.rs` + `traeAutoCheckinService.ts` | `auto_checkin_scheduler` | `workbuddy_auto_checkin_config.json`, `trae_auto_checkin_config.json` |
| 11 | Multi-platform periodic quota refresh + failed-quota retry + Codex per-group refresh + `wakeOnReset` 2m override | **React `useAutoRefresh.ts`** | `quota_refresh_scheduler` | `refresh.*` + `refresh_overrides.json` |
| 12 | Auto-backup (hourly), wakeup timeout check (30s), update check (hourly), remote config/sponsor sync, **Codex one-shot auto-reset**, **auto-switch / auto-resume monitors** | **React `App.tsx`** + `codexAutoReset.ts` | `housekeeping_scheduler` | `backup.*`, `update.*`, `auto_switch.*`, `auto_resume.*`, `codex_auto_reset.json` |

### 7.2 Startup Housekeeping (One-Time Migrations)
Executed once by whichever host starts first (GUI or daemon), guarded by existing marker files:
- Legacy platform adapter orphan process cleanup
- Codex model management default-off migration (`.cockpit-model-management-default-off-v1`)
- Stale managed model catalog rebuild (`cockpit-model-catalog.meta.json`)
- Codex reasoning history & rollout sanitization (`codex_history_reasoning_sanitize.json`)
- `sync_settings.json` language merge
- Raise `RLIMIT_NOFILE` to `4096` on Unix

### 7.3 IPC Protocol & Single-Owner Arbitration

- **Transport**: Unix domain socket at `$DATA_DIR/daemon.sock` (mode `0600`) on macOS/Linux; named pipe `\\.\pipe\cockpit-tools-<profile-hash>` on Windows.
- **Framing**: Line-delimited JSON-RPC 2.0 (`{ "id", "method", "params" }` / `{ "id", "result" | "error" }`), plus event subscription stream (`daemon.subscribe`).
- **Owner lock**: `$DATA_DIR/daemon.lock` (OS file lock). If GUI launches while `cockpit daemon` holds the lock, GUI detects the running daemon and **skips duplicate schedulers/WS/report binds** while staying in sync via IPC events (and vice versa if GUI started first, `cockpit daemon start` reports conflict unless `--takeover` or `--no-schedulers`).
- **Graceful shutdown**: On `SIGTERM`/`SIGINT`, mirrors `lib.rs` `RunEvent::Exit`: restores mixed-model profiles, stops `codex_app_injection`, shuts down local-access gateway & sidecar cleanly, removes `daemon.sock`.

---

## 8. GUI-Only Concepts → CLI Mapping Matrix

| GUI Concept | CLI / Daemon Behavior |
| --- | --- |
| Tray icon, menu bar quota, macOS Dock icon | Settings stored/editable in `config.json` & `tray_layout.json` via `cockpit config`; live rendering N/A in CLI (live stats available via `cockpit status --watch`). |
| Floating card window & geometry | Settings editable via `cockpit config set floating_card.*`; `cockpit status --watch --compact` provides a terminal equivalent. |
| Theme, theme color, reduced motion, UI scale, side nav layout | Stored/editable in `config.json` & `ui_preferences.json`; CLI respects `NO_COLOR` and terminal colors. |
| Window close/minimize/startup-minimized | Stored/editable in `config.json`; N/A for headless process. |
| OS native notifications | Daemon writes events to log + `daemon.sock` stream; optional `--notify-os` or future webhook/command hook. |
| Clipboard copy/paste (MFA, keys, tokens) | Prints to stdout / accepts stdin (`--stdin` / `-`). Optional `--copy` uses OS clipboard (`pbcopy`/`xclip`/`wl-copy`/`clip`) when available. |
| Native file open/save dialogs | Explicit `--file <path>`, `--out <path>`, or `-` (stdin/stdout). |
| QR image upload / paste (`MfaVaultManager`) | `cockpit mfa scan-qr <image-path>` (pure Rust QR decoder). |
| WebView logins (`claude_desktop_login`, `zcode_oauth_open_window`, `workbuddy_webview`) | Browser-based flows print URL + open system browser or accept callback URL. Embedded WebView-only (`workbuddy_webview open`) exits `8` (`ERR_GUI_REQUIRED`) with clear message pointing to GUI. |
| Pelican HTML preview WebView (`codex_pelican_preview` / `browser`) | `cockpit codex pelican artifact --out <file>` writes standalone HTML/asset; `preview` prints path or opens default browser. |
| Deep links (`cockpit://`, `zcode://`) | `cockpit import url <uri>` and `cockpit zcode submit-callback <uri>`. |
| **Rocket 10-tap unlock** (`antigravity.seamless_switch`) | Explicit `cockpit config memory set antigravity.seamless_switch_unlocked true` (no fireworks). |
| **Breakout game easter egg** (20 clicks in 8s) | Intentionally omitted (N/A). |
| WebKit LocalStorage WAL cleanup & `renderer_probe_ack` | GUI-only WebView housekeeping; no-op / omitted in CLI. |

---

## 9. Complete Tauri Command → CLI Mapping Coverage (All 770 Commands)

| # | Handler Group in `lib.rs` | Cmds | CLI Target |
| ---: | --- | ---: | --- |
| 1 | `commands::codex` | 153 | `cockpit codex {account,api,provider,wakeup,queue,auto-resume,...}` |
| 2 | `commands::system` | 78 | `cockpit {config,backup,ssh,system,transfer}` (+ GUI-only floating-card settings in `config`) |
| 3 | `commands::codex_instance` | 40 | `cockpit codex {instance,session}` / `cockpit instance ... codex` |
| 4 | `commands::account` | 32 | `cockpit antigravity` / `cockpit account ... antigravity` |
| 5 | `commands::claude` | 30 | `cockpit claude` |
| 6 | `commands::workbuddy` | 24 | `cockpit workbuddy` |
| 7 | `commands::zed` | 21 | `cockpit zed` |
| 8 | `commands::grok` | 21 | `cockpit grok` |
| 9 | `commands::trae` | 19 | `cockpit trae` (and `trae-solo`, `trae-cn`, `trae-solo-cn`) |
| 10 | `commands::windsurf` | 18 | `cockpit windsurf` |
| 11 | `commands::zcode` | 18 | `cockpit zcode` |
| 12 | `commands::wakeup` | 17 | `cockpit wakeup` |
| 13 | `commands::kiro` | 16 | `cockpit kiro` |
| 14 | `commands::codebuddy_cn` | 16 | `cockpit codebuddy-cn` |
| 15 | `commands::github_copilot` | 15 | `cockpit github-copilot` |
| 16 | `commands::codebuddy` | 15 | `cockpit codebuddy` |
| 17 | `commands::qoder` | 15 | `cockpit qoder` |
| 18 | `commands::cursor` | 15 | `cockpit cursor` |
| 19 | `commands::codex_pelican` | 13 | `cockpit codex pelican` |
| 20 | `commands::claude_instance` | 11 | `cockpit instance ... claude` |
| 21 | `commands::grok_instance` | 11 | `cockpit instance ... grok` |
| 22 | `commands::update` | 10 | `cockpit update` |
| 23 | `commands::announcement` | 9 | `cockpit announce` |
| 24 | `commands::ssh_server` | 9 | `cockpit ssh` |
| 25–36 | `commands::instance` + 11 standard `*_instance` groups × 9 | 108 | `cockpit instance ... <platform>` |
| 37 | `commands::group` | 8 | `cockpit group` |
| 38 | `commands::oauth` | 5 | `cockpit antigravity login*` |
| 39 | `commands::import` | 5 | `cockpit antigravity import* / export` |
| 40 | `commands::data_transfer` | 4 | `cockpit transfer` |
| 41 | `modules::workbuddy_webview` | 4 | `cockpit workbuddy webview` (`status` ok; GUI ops → `ERR_GUI_REQUIRED`) |
| 42 | `commands::logs` | 2 | `cockpit logs` |
| 43 | `commands::remote_config` | 2 | `cockpit remote-config` |
| 44 | `modules::codex_pelican_preview` | 2 | `cockpit codex pelican preview` (file/browser fallback) |
| 45 | `modules::auto_restore_countdown` | 1 | `cockpit system pending-auto-restores` / `cockpit status` |
| 46 | `commands::provider_current` | 1 | `cockpit account current <platform>` |
| 47 | `commands::codebuddy_session` | 1 | `cockpit codebuddy sessions list` |
| 48 | `modules::renderer_recovery` | 1 | *GUI-only WebView probe (explicit exemption)* |
| **Total** | **48 handler groups** | **770** | **769 mapped + 1 explicit GUI-only exemption** |

Plus **frontend-only features** not in the 770 Tauri commands:
- **MFA / 2FA Vault** → `cockpit mfa`
- **API Relay (`ApiKeyFunPage`)** → `cockpit relay`
- **Manual (`ManualPage`)** → `cockpit manual`
- **Codex Auto-Reset (`codexAutoReset.ts`)** → `cockpit codex auto-reset` + daemon task
- **Trae Auto-Checkin (`traeAutoCheckinService.ts`)** → `cockpit trae auto-checkin` + daemon task

---

## 10. Security & Secret Handling

1. **At-rest encryption**: Reuse existing AES-256-GCM envelope ([secure_account_storage.rs](../src-tauri/src/modules/secure_account_storage.rs)) for account details **and** newly migrated `mfa_vault.json` and `apikey_fun_keys.json`. Preserve Trae AES-128-CBC and `ZCODE_CREDENTIAL_SECRET` compatibility.
2. **File permissions**: Enforce `0600` on `daemon.sock`, `server.json`, `config.json` (contains `webdav_sync_password` and `report_token`), key files, and credential exports on Unix.
3. **Secret input safety**: Every command accepting a password, token, API key, or TOTP secret supports `--*-env <ENV>`, `--*-file <PATH>`, or `--stdin` (and prompts with echo disabled on TTY). Passing raw secrets via argv triggers a stderr warning.
4. **Secret output hygiene**: Tokens, API keys, passwords, `report_token`, and TOTP secrets are redacted by default unless `--reveal-secrets` is passed. `--mask` additionally redacts emails/IDs for screen-sharing/bug reports.
5. **External network controls**: Honor `network.external_enabled` and `webdav.allowed_domains` identically across CLI, daemon, and GUI (fail with exit code `5` and hint when blocked).
6. **IPC auth**: `daemon.sock` is restricted to the owning OS user (`0600` socket inside `$DATA_DIR` / user-scoped Windows named pipe). WebSocket high-risk operations continue enforcing `server.json`'s 32-byte `auth_token`.

---

## 11. Gaps & Existing Bugs Discovered During Audit

1. **`crates/cockpit-core` is stale and still depends on Tauri**: Only 12/58 shared modules match `src-tauri`, 46 have drifted, 179 are missing, and `cockpit-core/Cargo.toml` pulls in `tauri` + `tauri-plugin-notification`.
2. **`dataTransferService.ts` MFA history key mismatch**: References `agtools.mfa.vault.history` instead of `agtools.2fa.query.history.v1` used by `mfaVault.ts`.
3. **`traeAutoCheckinService.ts` is not scheduled**: Stores config/logs in `localStorage` but is never polled in `App.tsx`.
4. **Missing cross-process locks**: Only `config.json`, `grok`, and `codex` token-refresh use cross-process file locks; all other platform account/instance stores rely on in-process `Mutex<()>`.
5. **Duplicate `claude_quota_display_remaining` storage**: Exists in both `UserConfig` and `localStorage` (`agtools.claude.quota_display_remaining.v1`).
6. **Dual wakeup source of truth**: `App.tsx` treats `localStorage['agtools.wakeup.tasks']` as canonical and pushes to `wakeup_tasks.json` via `wakeup_sync_state`. Moving `wakeup_tasks.json` to be canonical avoids split-brain between GUI and CLI.
7. **Redundant setter commands in `commands::system`**: Single-field setters (`set_codex_launch_on_switch`, `set_codex_local_access_entry_visible`, `set_app_path`, etc.) overlap with `patch_general_config`. CLI consolidates all of them under `cockpit config set`.

---

## 12. Phased Implementation Roadmap & Verification Strategy

| Phase | Scope | Exit Criteria |
| --- | --- | --- |
| **Phase 0 — Core Decoupling & Locking** | Promote `src-tauri/src/{models,modules,utils}` into `crates/cockpit-core` (remove `tauri` deps), introduce `HostRuntime` trait + `StoreFileLock`, delete stale duplicate files, update `src-tauri` to call `cockpit-core`. | `cargo check -p cockpit-core` builds with zero `tauri` deps; existing Rust + TS tests pass; GUI launches identically. |
| **Phase 1 — CLI Foundation & Full Settings** | Upgrade `crates/cockpit-cli` (`cockpit`), global flags, output envelopes, exit codes, secret masking, `config` (all 186 `UserConfig` fields + non-`UserConfig` stores), `logs`, `system`, `doctor`, `manual`, `completions`, `schema`. | Round-trip test verifies all 186 `UserConfig` fields read/write/validate cleanly; shell completions generate for all 5 shells. |
| **Phase 2 — All 18 Platforms & Instances** | Implement unified `account` + `instance` commands + platform-specific namespaces (`codex`, `claude`, `antigravity`, `grok`, `zed`, `trae`×4, `workbuddy`, `codebuddy*`, `windsurf`, `kiro`, `cursor`, `github-copilot`, `qoder`, `zcode`), OAuth headless & interactive flows, sidecar discovery. | Integration tests against isolated `COCKPIT_TOOLS_TEST_DATA_DIR` cover CRUD/import/export/switch/refresh for all 18 platforms and 15 instance stores. |
| **Phase 3 — Headless Daemon & IPC** | Build `cockpit daemon`, `daemon.sock` / Named Pipe JSON-RPC, owner lock & GUI coexistence, service installers (`launchd`/`systemd`/Windows), move all 12 background loops (incl. `useAutoRefresh`, `auto-backup`, `codex-auto-reset`, `trae-auto-checkin`) into core/daemon. | Daemon runs headless for 24h without GUI; concurrent CLI + daemon + GUI edits show zero lost writes or port conflicts. |
| **Phase 4 — Codex Suite, SSH, Groups, Backup & Transfer** | Implement `codex api` (44 cmds), `codex provider`, `codex wakeup`, `codex queue`, `codex auto-resume`, `codex pelican`, `codex session`, `ssh`, `group`, `backup` (local + WebDAV), `transfer`. | All Codex local-access config mutations match GUI JSON output; WebDAV & transfer preserve WebDAV settings on restore. |
| **Phase 5 — Frontend-Only Parity & Polish** | Migrate `mfa_vault.json`, `apikey_fun_keys.json`, `codex_auto_reset.json`, `trae_auto_checkin_*.json`, `wakeup_tasks.json` canonicalization, fix `dataTransferService.ts` key mismatch; add `cockpit mfa` (with QR decoding), `cockpit relay`, `cockpit update`, `cockpit announce`, `cockpit remote-config`. | Full export/import between GUI and CLI preserves MFA vault + history, relay keys, and wakeup tasks losslessly. |
| **Phase 6 — Automated Parity Gate** | Add CI test that parses `src-tauri/src/lib.rs` `invoke_handler!` and `UserConfig` struct fields, asserting every command and field is mapped in CLI's command/config registry (or listed in the explicit GUI-only allowlist). | CI fails automatically if a future PR adds a Tauri command or `UserConfig` field without CLI coverage or exemption. |

### Open Design Decisions for Sign-Off
1. **Binary naming**: Ship as `cockpit` (with `cockpit-cli` alias) or strictly `cockpit-cli`?
2. **Daemon coexistence default**: When GUI is running without `cockpit daemon`, should the CLI forward mutating runtime commands to GUI's WS/socket automatically, or operate purely via `StoreFileLock` + notify?
3. **Optional `cockpit tui`**: Keep strictly CLI + daemon for v1 (recommended), or include an interactive terminal dashboard (`ratatui`) in a follow-up phase?
4. **QR scanning crate**: Add `rqrr` + `image` directly to `cockpit-cli` behind a default feature (`qr`), or make it optional to keep binary size minimal?
5. **Repo placement**: Save this spec to `docs/CLI_DESIGN.md` once approved, or keep it as an artifact until implementation starts?
