use clap::Subcommand;
use cockpit_core::modules::{
    announcement, atomic_write, auto_local_import, external_import, remote_config, update_checker,
};
use cockpit_core::store_lock::StoreFileLock;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;

use crate::output::{CliContext, CliError};

const RELAY_KEYS_FILE: &str = "apikey_fun_keys.json";

#[derive(Subcommand)]
pub enum UpdateCmd {
    /// Show update settings and version-jump state
    Status,
    /// Check GitHub release history
    History {
        #[arg(long, default_value = "en")]
        lang: String,
    },
    /// Enable or disable automatic update checks
    SetAutoCheck { enabled: bool },
}

#[derive(Subcommand)]
pub enum AnnounceCmd {
    /// List announcements, unread state, and top-right ad state
    List {
        #[arg(long)]
        refresh: bool,
    },
    /// Mark one announcement ID as read
    Read { id: String },
    /// Mark all announcements as read
    ReadAll,
    /// Show sponsor module state
    Sponsor {
        #[arg(long)]
        refresh: bool,
    },
}

#[derive(Subcommand)]
pub enum RemoteConfigCmd {
    /// Show remote configuration state
    Show,
    /// Force-refresh remote configuration from upstream
    Refresh,
}

#[derive(Subcommand)]
pub enum ImportCmd {
    /// Handle an external `cockpit://` / deep-link import URL
    Url { url: String },
    /// Show and clear any pending external import payload
    Pending,
    /// Trigger an immediate local IDE auto-import scan
    ScanLocal,
}

#[derive(Subcommand)]
pub enum RelayCmd {
    /// List managed API relay keys (secrets redacted by default)
    #[command(alias = "ls")]
    List,
    /// Add a managed API relay key entry
    Add {
        #[arg(long)]
        name: String,
        #[arg(long)]
        base_url: String,
        #[arg(long)]
        api_key: String,
    },
    /// Delete a managed API relay key entry
    #[command(alias = "rm")]
    Delete { id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayKeyEntry {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RelayKeyStore {
    pub keys: Vec<RelayKeyEntry>,
}

fn relay_path(ctx: &CliContext) -> Result<PathBuf, CliError> {
    Ok(ctx.resolve_data_dir()?.join(RELAY_KEYS_FILE))
}

fn load_relay_store(path: &std::path::Path) -> Result<RelayKeyStore, CliError> {
    if !path.exists() {
        return Ok(RelayKeyStore::default());
    }
    let raw = std::fs::read_to_string(path).map_err(|e| CliError::general(e.to_string()))?;
    serde_json::from_str(&raw).map_err(|e| CliError::general(e.to_string()))
}

fn save_relay_store(path: &std::path::Path, store: &RelayKeyStore) -> Result<(), CliError> {
    let lock_path = StoreFileLock::lock_path_for(path);
    let _lock = StoreFileLock::lock_blocking(&lock_path).map_err(|e| CliError::general(e.to_string()))?;
    let raw = serde_json::to_string_pretty(store).map_err(|e| CliError::general(e.to_string()))?;
    atomic_write::write_string_atomic(path, &raw).map_err(CliError::general)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn run_update(ctx: &CliContext, cmd: UpdateCmd) -> Result<(), CliError> {
    match cmd {
        UpdateCmd::Status => {
            let settings = update_checker::load_update_settings().map_err(CliError::general)?;
            let should_check = update_checker::should_check_for_updates(&settings);
            let version_jump = update_checker::check_version_jump().map_err(CliError::general)?;
            ctx.emit_ok(
                "update.status",
                &json!({
                    "current_version": env!("CARGO_PKG_VERSION"),
                    "settings": settings,
                    "should_check": should_check,
                    "version_jump": version_jump,
                }),
            )
        }
        UpdateCmd::History { lang } => {
            let history = update_checker::get_release_history(Some(lang.as_str()), Some(30))
                .map_err(CliError::general)?;
            ctx.emit_ok("update.history", &history)
        }
        UpdateCmd::SetAutoCheck { enabled } => {
            let updated = update_checker::patch_update_settings(|s| {
                s.auto_check = enabled;
            })
            .map_err(CliError::general)?;
            ctx.emit_ok("update.set_auto_check", &updated)
        }
    }
}

pub async fn run_announce(ctx: &CliContext, cmd: AnnounceCmd) -> Result<(), CliError> {
    match cmd {
        AnnounceCmd::List { refresh } => {
            let state = if refresh {
                announcement::force_refresh_announcements().await
            } else {
                announcement::get_announcement_state().await
            }
            .map_err(CliError::network)?;
            ctx.emit_ok("announce.list", &state)
        }
        AnnounceCmd::Read { id } => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "announce.read", json!({ "id": id })).await?
            {
                return ctx.emit_ok("announce.read", &val);
            }
            announcement::mark_announcement_as_read(&id)
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("announce.read", &json!({ "id": id, "read": true }))
        }
        AnnounceCmd::ReadAll => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "announce.read_all", json!({})).await?
            {
                return ctx.emit_ok("announce.read_all", &val);
            }
            announcement::mark_all_announcements_as_read()
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("announce.read_all", &json!({ "ok": true }))
        }
        AnnounceCmd::Sponsor { refresh } => {
            let state = if refresh {
                announcement::force_refresh_sponsor_module().await
            } else {
                announcement::get_sponsor_module_state().await
            }
            .map_err(CliError::network)?;
            ctx.emit_ok("announce.sponsor", &state)
        }
    }
}

pub async fn run_remote_config(ctx: &CliContext, cmd: RemoteConfigCmd) -> Result<(), CliError> {
    if matches!(cmd, RemoteConfigCmd::Refresh) {
        if let Some(val) =
            crate::ipc_client::maybe_forward(ctx, "remote_config.refresh", json!({})).await?
        {
            return ctx.emit_ok("remote_config", &val);
        }
    }
    let state = match cmd {
        RemoteConfigCmd::Show => remote_config::get_remote_config_state().await,
        RemoteConfigCmd::Refresh => remote_config::force_refresh_remote_config_state().await,
    }
    .map_err(CliError::network)?;
    ctx.emit_ok("remote_config", &state)
}

pub async fn run_import(ctx: &CliContext, cmd: ImportCmd) -> Result<(), CliError> {
    match cmd {
        ImportCmd::Url { url } => {
            let handled = external_import::handle_external_import_args(&[url], "cli");
            ctx.emit_ok("import.url", &json!({ "handled": handled }))
        }
        ImportCmd::Pending => {
            let pending = external_import::take_pending_external_import();
            ctx.emit_ok("import.pending", &pending)
        }
        ImportCmd::ScanLocal => {
            let res = auto_local_import::scan_now()
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("import.scan_local", &res)
        }
    }
}

pub fn run_relay(ctx: &CliContext, cmd: RelayCmd) -> Result<(), CliError> {
    let path = relay_path(ctx)?;
    match cmd {
        RelayCmd::List => {
            let store = load_relay_store(&path)?;
            ctx.emit_ok("relay.list", &store.keys)
        }
        RelayCmd::Add {
            name,
            base_url,
            api_key,
        } => {
            let entry = RelayKeyEntry {
                id: uuid::Uuid::new_v4().to_string(),
                name,
                base_url,
                api_key,
                created_at: chrono::Utc::now().timestamp_millis(),
            };
            if !ctx.dry_run {
                let mut store = load_relay_store(&path)?;
                store.keys.push(entry.clone());
                save_relay_store(&path, &store)?;
            }
            ctx.emit_ok("relay.add", &entry)
        }
        RelayCmd::Delete { id } => {
            let mut store = load_relay_store(&path)?;
            let before = store.keys.len();
            store.keys.retain(|k| k.id != id && k.name != id);
            if store.keys.len() == before {
                return Err(CliError::not_found(format!("Relay key `{id}` not found")));
            }
            if !ctx.dry_run {
                save_relay_store(&path, &store)?;
            }
            ctx.emit_ok("relay.delete", &json!({ "deleted": id }))
        }
    }
}
