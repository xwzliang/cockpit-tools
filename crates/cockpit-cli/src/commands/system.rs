use clap::Subcommand;
use cockpit_core::ipc;
use cockpit_core::modules::{
    account, auto_restore_countdown, codex_local_access, config, logger, websocket,
};
use serde_json::json;
use std::path::PathBuf;

use crate::cli_host::open_with_os;
use crate::output::{CliContext, CliError};

#[derive(Subcommand)]
pub enum SystemCmd {
    /// Print (or open) the active data directory
    DataDir {
        #[arg(long)]
        open: bool,
    },
    /// Print the user Downloads directory
    DownloadsDir,
    /// Open a local path or URL with the OS handler
    Open { target: String },
    /// Write text from stdin to a file atomically
    SaveTextFile { path: PathBuf },
    /// Delete a corrupted JSON file after confirmation
    DeleteCorrupted { path: PathBuf },
    /// List pending automatic restore countdowns
    PendingAutoRestores,
    /// Toggle the wakeup override flag broadcast via WebSocket
    WakeupOverride {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Run a comprehensive environment & health check
    Doctor,
}

pub fn run(ctx: &CliContext, cmd: SystemCmd) -> Result<(), CliError> {
    match cmd {
        SystemCmd::DataDir { open } => {
            let dir = account::get_data_dir().map_err(CliError::general)?;
            if open {
                open_with_os(&dir.to_string_lossy()).map_err(CliError::general)?;
            }
            if ctx.is_machine_output() {
                return ctx.emit_ok("system.data_dir", &json!({ "path": dir, "opened": open }));
            }
            println!("{}", dir.display());
            Ok(())
        }
        SystemCmd::DownloadsDir => {
            let dir = dirs::download_dir()
                .ok_or_else(|| CliError::not_found("Downloads directory not available"))?;
            if ctx.is_machine_output() {
                return ctx.emit_ok("system.downloads_dir", &json!({ "path": dir }));
            }
            println!("{}", dir.display());
            Ok(())
        }
        SystemCmd::Open { target } => {
            open_with_os(&target).map_err(CliError::general)?;
            ctx.emit_ok("system.open", &json!({ "opened": target }))
        }
        SystemCmd::SaveTextFile { path } => {
            use std::io::Read;
            let mut content = String::new();
            std::io::stdin()
                .read_to_string(&mut content)
                .map_err(|e| CliError::general(e.to_string()))?;
            cockpit_core::modules::atomic_write::write_string_atomic(&path, &content)
                .map_err(CliError::general)?;
            ctx.emit_ok(
                "system.save_text_file",
                &json!({ "path": path, "bytes": content.len() }),
            )
        }
        SystemCmd::DeleteCorrupted { path } => {
            if !path.exists() {
                return Err(CliError::not_found(format!("File not found: {}", path.display())));
            }
            if !ctx.confirm(&format!("Delete corrupted file `{}`?", path.display()))? {
                return Ok(());
            }
            if !ctx.dry_run {
                std::fs::remove_file(&path).map_err(|e| CliError::general(e.to_string()))?;
            }
            ctx.emit_ok(
                "system.delete_corrupted",
                &json!({ "path": path, "deleted": !ctx.dry_run }),
            )
        }
        SystemCmd::PendingAutoRestores => {
            let pending = auto_restore_countdown::get_pending_auto_restores();
            ctx.emit_ok("system.pending_auto_restores", &pending)
        }
        SystemCmd::WakeupOverride { state } => {
            let enabled = state == "on";
            websocket::broadcast_wakeup_override(enabled);
            ctx.emit_ok("system.wakeup_override", &json!({ "enabled": enabled }))
        }
        SystemCmd::Doctor => {
            let data_dir = account::get_data_dir().map_err(CliError::general)?;
            let config_path = config::get_user_config_path().map_err(CliError::general)?;
            let config_ok = if config_path.exists() {
                config::load_user_config().is_ok()
            } else {
                true
            };
            let log_dir = logger::get_log_dir().ok();
            let key_exists = data_dir.join("secure-account-storage.key").exists();
            let server_json = data_dir.join("server.json");
            let server_status = if server_json.exists() {
                std::fs::read_to_string(&server_json)
                    .ok()
                    .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            } else {
                None
            };
            let sidecar = codex_local_access::sidecar_binary_path().ok();
            let transport = ipc::resolve_transport_target(
                &data_dir,
                ctx.no_daemon,
                ctx.daemon_sock.as_deref(),
            );
            let codex_cli = which("codex");
            let node_cli = which("node");
            let grok_cli = which("grok");

            let report = json!({
                "version": env!("CARGO_PKG_VERSION"),
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "data_dir": data_dir,
                "data_dir_exists": data_dir.exists(),
                "config_path": config_path,
                "config_valid": config_ok,
                "log_dir": log_dir,
                "secure_storage_key_present": key_exists,
                "transport_target": format!("{transport:?}"),
                "server_status": server_status,
                "sidecar_binary": sidecar,
                "dependencies": {
                    "codex": codex_cli,
                    "node": node_cli,
                    "grok": grok_cli,
                },
            });
            ctx.emit_ok("system.doctor", &report)
        }
    }
}

fn which(bin: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    let out = std::process::Command::new("where.exe").arg(bin).output().ok()?;
    #[cfg(not(target_os = "windows"))]
    let out = std::process::Command::new("which").arg(bin).output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}
