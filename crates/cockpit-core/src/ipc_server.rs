//! Shared local JSON-RPC 2.0 IPC server and method dispatcher for both
//! `cockpit daemon` (`daemon.sock`) and the desktop GUI (`gui.sock`).
//!
//! When a mutating RPC succeeds, the server emits a structured `DomainEvent`
//! and requests a tray refresh through `host_runtime`, keeping any attached
//! GUI window and `daemon.subscribe` clients live in sync.

use crate::host_runtime::{self, DomainEvent};
use crate::ipc::{self, IpcRequest, IpcResponse};
use crate::models::codex_local_access::CodexLocalAccessGatewayMode;
use crate::models::ssh_server::SshServer;
use crate::models::InstanceStore;
use crate::modules::{
    account as ag_account, announcement, antigravity_legacy_instance, backup_storage,
    claude_account, claude_instance, codebuddy_account, codebuddy_cn_account,
    codebuddy_cn_instance, codebuddy_instance, codex_account, codex_auto_resume, codex_instance,
    codex_local_access, codex_pelican, codex_session_manager, codex_task_queue, codex_wakeup,
    config, cursor_account, cursor_instance, github_copilot_account, github_copilot_instance,
    grok_account, grok_instance, group_settings, instance, kiro_account, kiro_instance,
    provider_current_state, qoder_account, qoder_instance, qoder_oauth, remote_config, ssh_server,
    trae_account, trae_instance, wakeup_history, windsurf_account, windsurf_instance,
    workbuddy_account, workbuddy_ai_account, workbuddy_ai_oauth, workbuddy_instance, zcode_account,
    zcode_instance, zed_account,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{broadcast, Notify};

#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};

/// Shared runtime metadata passed into `dispatch_method`.
#[derive(Clone)]
pub struct IpcServerContext {
    pub role: &'static str,
    pub started_at: Instant,
    pub pid: u32,
    pub data_dir: PathBuf,
    pub sock_path: PathBuf,
    pub loops: Vec<&'static str>,
    pub shutdown: Arc<Notify>,
    pub events_tx: broadcast::Sender<String>,
}

/// Handle returned by [`start_unix_server`] for graceful shutdown and cleanup.
#[derive(Clone)]
pub struct IpcServerHandle {
    pub sock_path: PathBuf,
    pub shutdown: Arc<Notify>,
    pub events_tx: broadcast::Sender<String>,
}

impl IpcServerHandle {
    pub fn stop(&self) {
        self.shutdown.notify_waiters();
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(&self.sock_path);
        }
    }

    pub fn broadcast_event(&self, event: DomainEvent) {
        if let Ok(line) = serde_json::to_string(&ipc::IpcEventFrame::new(event)) {
            let _ = self.events_tx.send(line);
        }
    }
}

/// Start a Unix domain socket IPC server (`0600` permissions) in a background
/// tokio task. Returns `Ok(handle)` once bound.
#[cfg(unix)]
pub fn start_unix_server(
    data_dir: PathBuf,
    sock_path: PathBuf,
    role: &'static str,
    loops: Vec<&'static str>,
    events_tx: broadcast::Sender<String>,
    shutdown: Arc<Notify>,
) -> Result<IpcServerHandle, String> {
    if let Some(parent) = sock_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create IPC dir {}: {e}", parent.display()))?;
    }
    if sock_path.exists() {
        // Check whether another live process is actually listening before removing.
        match std::os::unix::net::UnixStream::connect(&sock_path) {
            Ok(_) => {
                return Err(format!(
                    "IPC socket {} is already active",
                    sock_path.display()
                ));
            }
            Err(_) => {
                let _ = std::fs::remove_file(&sock_path);
            }
        }
    }

    let std_listener = std::os::unix::net::UnixListener::bind(&sock_path)
        .map_err(|e| format!("Failed to bind IPC socket {}: {e}", sock_path.display()))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| format!("Failed to set nonblocking on {}: {e}", sock_path.display()))?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
    }

    let ctx = IpcServerContext {
        role,
        started_at: Instant::now(),
        pid: std::process::id(),
        data_dir,
        sock_path: sock_path.clone(),
        loops,
        shutdown: shutdown.clone(),
        events_tx: events_tx.clone(),
    };

    crate::runtime::spawn(async move {
        let listener = match UnixListener::from_std(std_listener) {
            Ok(l) => l,
            Err(e) => {
                crate::modules::logger::log_warn(&format!(
                    "[IPC] Failed to convert listener {}: {}",
                    ctx.sock_path.display(),
                    e
                ));
                return;
            }
        };
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    if let Ok((stream, _)) = accepted {
                        let client_ctx = ctx.clone();
                        crate::runtime::spawn(async move {
                            handle_unix_client(client_ctx, stream).await;
                        });
                    }
                }
                _ = ctx.shutdown.notified() => {
                    break;
                }
            }
        }
        let _ = std::fs::remove_file(&ctx.sock_path);
    });

    Ok(IpcServerHandle {
        sock_path,
        shutdown,
        events_tx,
    })
}

#[cfg(not(unix))]
pub fn start_unix_server(
    _data_dir: PathBuf,
    sock_path: PathBuf,
    _role: &'static str,
    _loops: Vec<&'static str>,
    events_tx: broadcast::Sender<String>,
    shutdown: Arc<Notify>,
) -> Result<IpcServerHandle, String> {
    Ok(IpcServerHandle {
        sock_path,
        shutdown,
        events_tx,
    })
}

#[cfg(unix)]
async fn handle_unix_client(ctx: IpcServerContext, stream: UnixStream) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    let Ok(Some(raw)) = lines.next_line().await else {
        return;
    };
    let req: IpcRequest = match serde_json::from_str(&raw) {
        Ok(r) => r,
        Err(e) => {
            let resp = IpcResponse::err(0, -32700, format!("Parse error: {e}"), None);
            if let Ok(s) = serde_json::to_string(&resp) {
                let _ = writer.write_all(format!("{s}\n").as_bytes()).await;
            }
            return;
        }
    };

    if req.method == "daemon.subscribe" {
        let mut rx = ctx.events_tx.subscribe();
        let ack = IpcResponse::ok(req.id, json!({ "subscribed": true }));
        if let Ok(s) = serde_json::to_string(&ack) {
            if writer.write_all(format!("{s}\n").as_bytes()).await.is_err() {
                return;
            }
            let _ = writer.flush().await;
        }
        while let Ok(evt_line) = rx.recv().await {
            if writer
                .write_all(format!("{evt_line}\n").as_bytes())
                .await
                .is_err()
            {
                break;
            }
        }
        return;
    }

    let resp = dispatch_method(&ctx, &req).await;
    if let Ok(s) = serde_json::to_string(&resp) {
        let _ = writer.write_all(format!("{s}\n").as_bytes()).await;
        let _ = writer.flush().await;
    }
}

fn notify_changed(ctx: &IpcServerContext, event_name: &str, payload: Value, refresh_tray: bool) {
    host_runtime::emit(event_name, &payload);
    // In GUI mode, `TauriHostRuntime` emits to WebView rather than `events_tx`,
    // so mirror the event frame to IPC `daemon.subscribe` clients here.
    if ctx.role == "gui" {
        if let Ok(line) = serde_json::to_string(&ipc::IpcEventFrame::new(DomainEvent::new(
            event_name, payload,
        ))) {
            let _ = ctx.events_tx.send(line);
        }
    }
    if refresh_tray {
        host_runtime::request_tray_refresh();
    }
}

fn req_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string param `{key}`"))
}

fn req_opt_str<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(Value::as_str)
}

fn normalize_platform(raw: &str) -> Result<&'static str, String> {
    let key = raw.trim().to_ascii_lowercase().replace('_', "-");
    match key.as_str() {
        "antigravity" | "ag" => Ok("antigravity"),
        "codex" => Ok("codex"),
        "claude" | "claude-manager" | "claude-cli" => Ok("claude"),
        "github-copilot" | "copilot" | "ghcp" => Ok("github-copilot"),
        "windsurf" | "devin" => Ok("windsurf"),
        "kiro" => Ok("kiro"),
        "cursor" => Ok("cursor"),
        "grok" => Ok("grok"),
        "codebuddy" | "cb" => Ok("codebuddy"),
        "codebuddy-cn" | "cbcn" => Ok("codebuddy-cn"),
        "workbuddy" | "wb" => Ok("workbuddy"),
        "workbuddy-ai" | "wb-ai" => Ok("workbuddy-ai"),
        "qoder" => Ok("qoder"),
        "zed" => Ok("zed"),
        "zcode" => Ok("zcode"),
        "trae" => Ok("trae"),
        "trae-solo" => Ok("trae-solo"),
        "trae-cn" => Ok("trae-cn"),
        "trae-solo-cn" => Ok("trae-solo-cn"),
        other => Err(format!("unknown platform `{other}`")),
    }
}

fn provider_key(platform: &str) -> &'static str {
    match platform {
        "antigravity" => "antigravity",
        "codex" => "codex",
        "claude" => "claude",
        "github-copilot" => "github-copilot",
        "windsurf" => "windsurf",
        "kiro" => "kiro",
        "cursor" => "cursor",
        "grok" => "grok",
        "codebuddy" => "codebuddy",
        "codebuddy-cn" => "codebuddy_cn",
        "workbuddy" => "workbuddy",
        "workbuddy-ai" => "workbuddy_ai",
        "qoder" => "qoder",
        "zed" => "zed",
        "zcode" => "zcode",
        "trae" => "trae",
        "trae-solo" => "trae_solo",
        "trae-cn" => "trae_cn",
        "trae-solo-cn" => "trae_solo_cn",
        _ => "antigravity",
    }
}

fn current_account_id(platform: &str) -> Option<String> {
    match platform {
        "antigravity" => ag_account::get_current_account_id().ok().flatten(),
        "codex" => codex_account::get_current_account().map(|a| a.id),
        other => provider_current_state::get_current_account_id(provider_key(other))
            .ok()
            .flatten(),
    }
}

fn load_instance_store(platform: &str) -> Result<InstanceStore, String> {
    match platform.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "antigravity" | "ag" => instance::load_instance_store(),
        "antigravity-legacy" | "ag-legacy" => antigravity_legacy_instance::load_instance_store(),
        "codex" => codex_instance::load_instance_store(),
        "claude" | "claude-manager" => claude_instance::load_instance_store(),
        "github-copilot" | "copilot" | "ghcp" => github_copilot_instance::load_instance_store(),
        "windsurf" | "devin" => windsurf_instance::load_instance_store(),
        "kiro" => kiro_instance::load_instance_store(),
        "cursor" => cursor_instance::load_instance_store(),
        "grok" => grok_instance::load_instance_store(),
        "codebuddy" | "cb" => codebuddy_instance::load_instance_store(),
        "codebuddy-cn" | "cbcn" => codebuddy_cn_instance::load_instance_store(),
        "qoder" => qoder_instance::load_instance_store(),
        "zcode" => zcode_instance::load_instance_store(),
        "trae" | "trae-solo" | "trae-cn" | "trae-solo-cn" => trae_instance::load_instance_store(),
        "workbuddy" | "wb" => workbuddy_instance::load_instance_store(),
        other => Err(format!("unknown instance platform `{other}`")),
    }
}

fn save_instance_store(platform: &str, store: &InstanceStore) -> Result<(), String> {
    match platform.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "antigravity" | "ag" => instance::save_instance_store(store),
        "antigravity-legacy" | "ag-legacy" => {
            antigravity_legacy_instance::save_instance_store(store)
        }
        "codex" => codex_instance::save_instance_store(store),
        "claude" | "claude-manager" => claude_instance::save_instance_store(store),
        "github-copilot" | "copilot" | "ghcp" => {
            github_copilot_instance::save_instance_store(store)
        }
        "windsurf" | "devin" => windsurf_instance::save_instance_store(store),
        "kiro" => kiro_instance::save_instance_store(store),
        "cursor" => cursor_instance::save_instance_store(store),
        "grok" => grok_instance::save_instance_store(store),
        "codebuddy" | "cb" => codebuddy_instance::save_instance_store(store),
        "codebuddy-cn" | "cbcn" => codebuddy_cn_instance::save_instance_store(store),
        "qoder" => qoder_instance::save_instance_store(store),
        "zcode" => zcode_instance::save_instance_store(store),
        "trae" | "trae-solo" | "trae-cn" | "trae-solo-cn" => {
            trae_instance::save_instance_store(store)
        }
        "workbuddy" | "wb" => workbuddy_instance::save_instance_store(store),
        other => Err(format!("unknown instance platform `{other}`")),
    }
}

fn list_accounts_value(platform: &str) -> Result<Value, String> {
    let items: Vec<Value> = match platform {
        "antigravity" => ag_account::list_accounts()?
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "codex" => codex_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "claude" => claude_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "github-copilot" => github_copilot_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "windsurf" => windsurf_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "kiro" => kiro_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "cursor" => cursor_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "grok" => grok_account::list_accounts_checked()?
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "codebuddy" => codebuddy_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "codebuddy-cn" => codebuddy_cn_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "workbuddy" => workbuddy_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "workbuddy-ai" => workbuddy_ai_account::list()?
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "qoder" => qoder_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "zed" => zed_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "zcode" => zcode_account::list_accounts_checked()?
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        "trae" | "trae-solo" | "trae-cn" | "trae-solo-cn" => {
            let target = trae_account::TraePlatformKind::parse(Some(provider_key(platform)))
                .unwrap_or(trae_account::TraePlatformKind::Trae);
            trae_account::list_accounts()
                .into_iter()
                .filter(|a| trae_account::resolve_account_platform_kind(a) == target)
                .filter_map(|a| serde_json::to_value(a).ok())
                .collect()
        }
        other => return Err(format!("unknown platform `{other}`")),
    };
    Ok(Value::Array(items))
}

async fn switch_account_impl(platform: &str, id: &str) -> Result<Value, String> {
    match platform {
        "antigravity" => {
            let acc = ag_account::switch_account_internal(id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "codex" => {
            let acc = codex_account::switch_account_managed(id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "claude" => {
            claude_account::inject_to_claude(id)?;
            provider_current_state::set_current_account_id("claude", Some(id))?;
            Ok(json!({ "platform": "claude", "switched_to": id }))
        }
        "cursor" => {
            cursor_account::inject_to_cursor(id)?;
            provider_current_state::set_current_account_id("cursor", Some(id))?;
            Ok(json!({ "platform": "cursor", "switched_to": id }))
        }
        "grok" => {
            grok_account::inject_to_default(id)?;
            provider_current_state::set_current_account_id("grok", Some(id))?;
            Ok(json!({ "platform": "grok", "switched_to": id }))
        }
        "qoder" => {
            qoder_account::inject_to_qoder(id)?;
            provider_current_state::set_current_account_id("qoder", Some(id))?;
            Ok(json!({ "platform": "qoder", "switched_to": id }))
        }
        "zed" => {
            zed_account::inject_account(id)?;
            zed_account::set_current_account_id(Some(id))?;
            Ok(json!({ "platform": "zed", "switched_to": id }))
        }
        "zcode" => {
            zcode_account::inject_to_default(id)?;
            provider_current_state::set_current_account_id("zcode", Some(id))?;
            Ok(json!({ "platform": "zcode", "switched_to": id }))
        }
        "trae" | "trae-solo" | "trae-cn" | "trae-solo-cn" => {
            let pk = provider_key(platform);
            let kind = trae_account::TraePlatformKind::parse(Some(pk))?;
            trae_account::inject_to_trae_for_platform(kind, id)?;
            provider_current_state::set_current_account_id(pk, Some(id))?;
            Ok(json!({ "platform": pk, "switched_to": id }))
        }
        other => {
            provider_current_state::set_current_account_id(provider_key(other), Some(id))?;
            Ok(json!({
                "platform": other,
                "switched_to": id,
                "note": "Active account pointer updated in provider_current_accounts.json"
            }))
        }
    }
}

fn delete_accounts_impl(platform: &str, ids: &[String]) -> Result<(), String> {
    match platform {
        "antigravity" => ag_account::delete_accounts(ids),
        "codex" => {
            for id in ids {
                codex_account::delete_account_file(id)?;
            }
            Ok(())
        }
        "claude" => claude_account::remove_accounts(ids),
        "github-copilot" => github_copilot_account::remove_accounts(ids),
        "windsurf" => windsurf_account::remove_accounts(ids),
        "kiro" => kiro_account::remove_accounts(ids),
        "cursor" => cursor_account::remove_accounts(ids),
        "grok" => grok_account::remove_accounts(ids),
        "codebuddy" => codebuddy_account::remove_accounts(ids),
        "codebuddy-cn" => codebuddy_cn_account::remove_accounts(ids),
        "workbuddy" => workbuddy_account::remove_accounts(ids),
        "workbuddy-ai" => workbuddy_ai_account::delete(ids.to_vec()),
        "qoder" => qoder_account::remove_accounts(ids),
        "zed" => zed_account::remove_accounts(ids),
        "zcode" => zcode_account::remove_accounts(ids),
        "trae" | "trae-solo" | "trae-cn" | "trae-solo-cn" => trae_account::remove_accounts(ids),
        other => Err(format!("unknown platform `{other}`")),
    }
}

fn set_tags_impl(platform: &str, id: &str, tags: Vec<String>) -> Result<(), String> {
    match platform {
        "antigravity" => ag_account::update_account_tags(id, tags).map(|_| ()),
        "codex" => codex_account::update_account_tags(id, tags).map(|_| ()),
        "claude" => claude_account::update_account_tags(id, tags).map(|_| ()),
        "github-copilot" => github_copilot_account::update_account_tags(id, tags).map(|_| ()),
        "windsurf" => windsurf_account::update_account_tags(id, tags).map(|_| ()),
        "kiro" => kiro_account::update_account_tags(id, tags).map(|_| ()),
        "cursor" => cursor_account::update_account_tags(id, tags).map(|_| ()),
        "grok" => grok_account::update_tags(id, tags).map(|_| ()),
        "codebuddy" => codebuddy_account::update_account_tags(id, tags).map(|_| ()),
        "codebuddy-cn" => codebuddy_cn_account::update_account_tags(id, tags).map(|_| ()),
        "workbuddy" => workbuddy_account::update_account_tags(id, tags).map(|_| ()),
        "workbuddy-ai" => workbuddy_ai_account::update_tags(id, tags).map(|_| ()),
        "qoder" => qoder_account::update_account_tags(id, tags).map(|_| ()),
        "zed" => zed_account::update_account_tags(id, tags).map(|_| ()),
        "zcode" => zcode_account::update_account_tags(id, tags).map(|_| ()),
        "trae" | "trae-solo" | "trae-cn" | "trae-solo-cn" => {
            trae_account::update_account_tags(id, tags).map(|_| ())
        }
        other => Err(format!("unknown platform `{other}`")),
    }
}

async fn import_json_impl(platform: &str, content: &str) -> Result<Value, String> {
    let count = match platform {
        "antigravity" => {
            let items: Vec<crate::models::Account> =
                serde_json::from_str(content).map_err(|e| e.to_string())?;
            let n = items.len();
            for acc in items {
                ag_account::save_account(&acc)?;
            }
            n
        }
        "codex" => codex_account::import_from_json(content).await?.len(),
        "claude" => claude_account::import_from_json(content)?.len(),
        "github-copilot" => github_copilot_account::import_from_json(content)?.len(),
        "windsurf" => windsurf_account::import_from_json(content)?.len(),
        "kiro" => kiro_account::import_from_json(content)?.len(),
        "cursor" => cursor_account::import_from_json(content)?.len(),
        "grok" => grok_account::import_from_json(content)?.len(),
        "codebuddy" => codebuddy_account::import_from_json(content)?.len(),
        "codebuddy-cn" => codebuddy_cn_account::import_from_json(content)?.len(),
        "workbuddy" => workbuddy_account::import_from_json(content)?.len(),
        "workbuddy-ai" => workbuddy_ai_account::import_json(content)?.len(),
        "qoder" => qoder_account::import_from_json(content)?.len(),
        "zed" => zed_account::import_from_json(content)?.len(),
        "zcode" => zcode_account::import_from_json(content)?.len(),
        "trae" | "trae-solo" | "trae-cn" | "trae-solo-cn" => {
            trae_account::import_from_json(content)?.len()
        }
        other => return Err(format!("unknown platform `{other}`")),
    };
    Ok(json!({ "platform": platform, "imported": count }))
}

async fn refresh_one_impl(platform: &str, account_id: &str) -> Result<Value, String> {
    match platform {
        "antigravity" => {
            let mut acc = ag_account::load_account(account_id)?;
            let quota = ag_account::fetch_quota_with_fresh_token(&mut acc, true)
                .await
                .map_err(|e| e.to_string())?;
            serde_json::to_value(quota).map_err(|e| e.to_string())
        }
        "codex" => {
            let acc = codex_account::refresh_account_profile(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "claude" => {
            let acc = claude_account::refresh_account_quota(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "github-copilot" => {
            let acc = github_copilot_account::refresh_account_token(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "windsurf" => {
            let acc = windsurf_account::refresh_account_token(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "kiro" => {
            let acc = kiro_account::refresh_account_token(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "cursor" => {
            let acc = cursor_account::refresh_account_async(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "grok" => {
            let acc = grok_account::refresh_account(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "codebuddy" => {
            let acc = codebuddy_account::refresh_account_token(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "codebuddy-cn" => {
            let acc = codebuddy_cn_account::refresh_account_token(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "workbuddy" => {
            let acc = workbuddy_account::refresh_account_token(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "workbuddy-ai" => {
            let _guard = workbuddy_ai_account::RefreshGuard::acquire(account_id)?;
            let previous = workbuddy_ai_account::load(account_id)?;
            let session = previous
                .auth_raw
                .as_ref()
                .ok_or("WORKBUDDY_AI_MISSING_SESSION")?
                .clone();
            let saved = match workbuddy_ai_oauth::renew_auth(&session).await {
                Ok(renewed) => workbuddy_ai_account::store_refreshed_session(&previous, renewed)?,
                Err(_) => previous,
            };
            let usage = workbuddy_ai_oauth::credit_usage(
                saved
                    .auth_raw
                    .as_ref()
                    .ok_or("WORKBUDDY_AI_MISSING_SESSION")?,
            )
            .await;
            let updated =
                workbuddy_ai_account::update_quota(&saved.id, &saved.access_token, usage)?;
            serde_json::to_value(updated).map_err(|e| e.to_string())
        }
        "qoder" => Err("Qoder single-account refresh uses OpenAPI batch refresh".to_string()),
        "zed" => {
            let acc = zed_account::refresh_account(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "zcode" => {
            let acc = zcode_account::refresh_account_quota(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        "trae" | "trae-solo" | "trae-cn" | "trae-solo-cn" => {
            let acc = trae_account::refresh_account_async(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        other => Err(format!("unknown platform `{other}`")),
    }
}

async fn refresh_all_impl(platform: &str) -> Result<Value, String> {
    let count: usize = match platform {
        "antigravity" => {
            ag_account::refresh_all_quotas_logic(ag_account::QuotaRefreshTrigger::ManualBatch)
                .await?
                .success
        }
        "codex" => {
            let ids: Vec<String> = codex_account::list_accounts()
                .into_iter()
                .map(|a| a.id)
                .collect();
            let mut ok = 0usize;
            for id in ids {
                if codex_account::refresh_account_profile(&id).await.is_ok() {
                    ok += 1;
                }
            }
            ok
        }
        "claude" => claude_account::refresh_all_quotas()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        "github-copilot" => github_copilot_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        "windsurf" => windsurf_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        "kiro" => kiro_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        "cursor" => cursor_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        "grok" => grok_account::refresh_all_accounts()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        "codebuddy" => codebuddy_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        "codebuddy-cn" => codebuddy_cn_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        "workbuddy" => workbuddy_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        "workbuddy-ai" => {
            let accounts = workbuddy_ai_account::list()?;
            let mut ok = 0usize;
            for acc in accounts {
                if let Ok(updated) = refresh_one_impl("workbuddy-ai", &acc.id).await {
                    if updated.get("quota_query_last_error").and_then(Value::as_str).is_none() {
                        ok += 1;
                    }
                }
            }
            ok
        }
        "qoder" => qoder_oauth::refresh_all_accounts_from_openapi()
            .await?
            .max(0) as usize,
        "zed" => zed_account::refresh_all_accounts().await?.len(),
        "zcode" => zcode_account::refresh_all_accounts().await?.max(0) as usize,
        "trae" | "trae-solo" | "trae-cn" | "trae-solo-cn" => {
            let kind = trae_account::TraePlatformKind::parse(Some(provider_key(platform)))
                .unwrap_or(trae_account::TraePlatformKind::Trae);
            trae_account::refresh_tokens_for_platform(kind)
                .await?
                .into_iter()
                .filter(|(_, r)| r.is_ok())
                .count()
        }
        other => return Err(format!("unknown platform `{other}`")),
    };
    Ok(json!({ "platform": platform, "refreshed": count }))
}

/// Dispatch any JSON-RPC 2.0 request against the shared core backend.
pub async fn dispatch_method(ctx: &IpcServerContext, req: &IpcRequest) -> IpcResponse {
    let params = &req.params;
    let res: Result<Value, String> = match req.method.as_str() {
        // --- Daemon / lifecycle ---
        "daemon.ping" => Ok(json!({ "pong": true, "pid": ctx.pid, "role": ctx.role })),
        "daemon.status" => {
            let cfg = config::get_user_config();
            Ok(json!({
                "role": ctx.role,
                "pid": ctx.pid,
                "uptime_secs": ctx.started_at.elapsed().as_secs(),
                "data_dir": ctx.data_dir,
                "socket_path": ctx.sock_path,
                "loops": ctx.loops,
                "ws_enabled": cfg.ws_enabled,
                "ws_port": cfg.ws_port,
                "report_enabled": cfg.report_enabled,
                "report_port": cfg.report_port,
                "schema_version": ipc::IPC_SCHEMA_VERSION,
            }))
        }
        "daemon.stop" => {
            ctx.shutdown.notify_waiters();
            Ok(json!({ "stopping": true, "pid": ctx.pid, "role": ctx.role }))
        }
        "daemon.reload" => config::load_user_config().map(|_| {
            notify_changed(ctx, "config:reloaded", json!({}), true);
            json!({ "reloaded": true })
        }),

        // --- Config ---
        "config.get" => serde_json::to_value(config::get_user_config()).map_err(|e| e.to_string()),
        "config.set" => (|| {
            let field = req_str(params, "field")?;
            let value = params
                .get("value")
                .cloned()
                .ok_or_else(|| "missing `value` param".to_string())?;
            let mut obj =
                serde_json::to_value(config::load_user_config()?).map_err(|e| e.to_string())?;
            if let Value::Object(ref mut map) = obj {
                if !map.contains_key(field) {
                    return Err(format!("unknown UserConfig field `{field}`"));
                }
                map.insert(field.to_string(), value.clone());
            }
            let updated: config::UserConfig =
                serde_json::from_value(obj).map_err(|e| format!("invalid value for `{field}`: {e}"))?;
            config::save_user_config(&updated)?;
            notify_changed(ctx, "config:updated", json!({ "field": field }), true);
            Ok(json!({ "field": field, "value": value, "forwarded_by": ctx.role }))
        })(),
        "config.reset" => (|| {
            if params.get("all").and_then(Value::as_bool).unwrap_or(false) {
                let def = config::UserConfig::default();
                config::save_user_config(&def)?;
                notify_changed(ctx, "config:updated", json!({ "all": true }), true);
                return Ok(json!({ "all": true, "forwarded_by": ctx.role }));
            }
            let field = req_str(params, "field")?;
            let def_obj =
                serde_json::to_value(config::UserConfig::default()).map_err(|e| e.to_string())?;
            let def_val = def_obj
                .get(field)
                .cloned()
                .ok_or_else(|| format!("unknown UserConfig field `{field}`"))?;
            let mut cur_obj =
                serde_json::to_value(config::load_user_config()?).map_err(|e| e.to_string())?;
            if let Value::Object(ref mut map) = cur_obj {
                map.insert(field.to_string(), def_val.clone());
            }
            let updated: config::UserConfig =
                serde_json::from_value(cur_obj).map_err(|e| e.to_string())?;
            config::save_user_config(&updated)?;
            notify_changed(ctx, "config:updated", json!({ "field": field }), true);
            Ok(json!({ "field": field, "value": def_val, "forwarded_by": ctx.role }))
        })(),

        // --- Accounts (18 platforms) ---
        "account.current" => {
            let platform = req_opt_str(params, "platform").unwrap_or("antigravity");
            normalize_platform(platform).map(|p| {
                json!({ "platform": p, "account_id": current_account_id(p) })
            })
        }
        "account.list" => {
            let platform = req_opt_str(params, "platform").unwrap_or("antigravity");
            normalize_platform(platform).and_then(list_accounts_value)
        }
        "account.switch" => match (|| {
            let p = normalize_platform(req_str(params, "platform")?)?;
            let id = req_str(params, "account_id")?.to_string();
            Ok::<_, String>((p, id))
        })() {
            Ok((p, id)) => switch_account_impl(p, &id).await.map(|v| {
                notify_changed(
                    ctx,
                    "account:switched",
                    json!({ "platform": p, "account_id": id }),
                    true,
                );
                v
            }),
            Err(e) => Err(e),
        },
        "account.delete" => (|| {
            let p = normalize_platform(req_str(params, "platform")?)?;
            let ids: Vec<String> = params
                .get("ids")
                .and_then(Value::as_array)
                .ok_or_else(|| "missing array param `ids`".to_string())?
                .iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect();
            delete_accounts_impl(p, &ids)?;
            notify_changed(ctx, "account:deleted", json!({ "platform": p, "ids": ids }), true);
            Ok(json!({ "platform": p, "deleted": ids, "forwarded_by": ctx.role }))
        })(),
        "account.refresh" => match normalize_platform(req_str(params, "platform").unwrap_or("antigravity")) {
            Ok(p) => {
                let res = if let Some(id) = req_opt_str(params, "account_id") {
                    refresh_one_impl(p, id).await
                } else {
                    refresh_all_impl(p).await
                };
                if res.is_ok() {
                    notify_changed(ctx, "account:refreshed", json!({ "platform": p }), true);
                }
                res
            }
            Err(e) => Err(e),
        },
        "account.tags" => (|| {
            let p = normalize_platform(req_str(params, "platform")?)?;
            let id = req_str(params, "account_id")?;
            let tags: Vec<String> = params
                .get("tags")
                .and_then(Value::as_array)
                .ok_or_else(|| "missing array param `tags`".to_string())?
                .iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect();
            set_tags_impl(p, id, tags.clone())?;
            notify_changed(ctx, "account:updated", json!({ "platform": p, "account_id": id }), true);
            Ok(json!({ "platform": p, "account_id": id, "tags": tags }))
        })(),
        "account.import_json" => match (|| {
            let p = normalize_platform(req_str(params, "platform")?)?;
            let content = req_str(params, "content")?.to_string();
            Ok::<_, String>((p, content))
        })() {
            Ok((p, content)) => import_json_impl(p, &content).await.map(|v| {
                notify_changed(ctx, "account:imported", json!({ "platform": p }), true);
                v
            }),
            Err(e) => Err(e),
        },
        "account.sync" => (|| {
            let from = normalize_platform(req_str(params, "from")?)?;
            let to = normalize_platform(req_str(params, "to")?)?;
            let synced = match (from, to) {
                ("codebuddy-cn", "workbuddy") => codebuddy_cn_account::sync_accounts_to_workbuddy()?,
                ("workbuddy", "codebuddy-cn") => workbuddy_account::sync_accounts_to_codebuddy_cn()?,
                _ => {
                    return Err(
                        "Supported sync directions: codebuddy-cn -> workbuddy or workbuddy -> codebuddy-cn"
                            .to_string(),
                    );
                }
            };
            notify_changed(ctx, "account:synced", json!({ "from": from, "to": to, "synced": synced }), true);
            Ok(json!({ "from": from, "to": to, "synced": synced }))
        })(),

        // --- Instances (15 stores) ---
        "instance.list" => req_str(params, "platform")
            .and_then(load_instance_store)
            .and_then(|s| serde_json::to_value(s.instances).map_err(|e| e.to_string())),
        "instance.defaults" => req_str(params, "platform")
            .and_then(load_instance_store)
            .and_then(|s| serde_json::to_value(s.default_settings).map_err(|e| e.to_string())),
        "instance.create" => (|| {
            let platform = req_str(params, "platform")?;
            let profile: crate::models::InstanceProfile =
                serde_json::from_value(params.get("profile").cloned().ok_or("missing `profile`")?)
                    .map_err(|e| e.to_string())?;
            let mut store = load_instance_store(platform)?;
            store.instances.push(profile.clone());
            save_instance_store(platform, &store)?;
            notify_changed(ctx, "instance:updated", json!({ "platform": platform }), true);
            serde_json::to_value(profile).map_err(|e| e.to_string())
        })(),
        "instance.update" => (|| {
            let platform = req_str(params, "platform")?;
            let selector = req_str(params, "selector")?;
            let mut store = load_instance_store(platform)?;
            let lower = selector.trim().to_ascii_lowercase();
            let idx = store
                .instances
                .iter()
                .position(|i| i.id == selector || i.name.to_ascii_lowercase() == lower)
                .ok_or_else(|| format!("Instance `{selector}` not found"))?;
            let inst = &mut store.instances[idx];
            if let Some(n) = req_opt_str(params, "name") {
                inst.name = n.to_string();
            }
            if let Some(args) = req_opt_str(params, "extra_args") {
                inst.extra_args = args.to_string();
            }
            if params.get("unbind").and_then(Value::as_bool).unwrap_or(false) {
                inst.bind_account_id = None;
            } else if let Some(b) = req_opt_str(params, "bind") {
                inst.bind_account_id = Some(b.to_string());
            }
            if let Some(wd) = req_opt_str(params, "working_dir") {
                inst.working_dir = Some(wd.to_string());
            }
            let updated = inst.clone();
            save_instance_store(platform, &store)?;
            notify_changed(ctx, "instance:updated", json!({ "platform": platform }), true);
            serde_json::to_value(updated).map_err(|e| e.to_string())
        })(),
        "instance.delete" => (|| {
            let platform = req_str(params, "platform")?;
            let selector = req_str(params, "selector")?;
            let mut store = load_instance_store(platform)?;
            let lower = selector.trim().to_ascii_lowercase();
            let idx = store
                .instances
                .iter()
                .position(|i| i.id == selector || i.name.to_ascii_lowercase() == lower)
                .ok_or_else(|| format!("Instance `{selector}` not found"))?;
            let removed = store.instances.remove(idx);
            save_instance_store(platform, &store)?;
            notify_changed(ctx, "instance:updated", json!({ "platform": platform }), true);
            Ok(json!({ "platform": platform, "deleted": removed.id }))
        })(),
        "instance.clear_pids" => (|| {
            let platform = req_str(params, "platform")?;
            let mut store = load_instance_store(platform)?;
            store.default_settings.last_pid = None;
            for inst in &mut store.instances {
                inst.last_pid = None;
            }
            save_instance_store(platform, &store)?;
            notify_changed(ctx, "instance:updated", json!({ "platform": platform }), false);
            Ok(json!({ "platform": platform }))
        })(),

        // --- Codex Local Access ---
        "local_access.state" => codex_local_access::get_local_access_state()
            .await
            .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
        "local_access.restart" => codex_local_access::restart_local_access_sidecar()
            .await
            .and_then(|s| {
                notify_changed(ctx, "local_access:updated", json!({ "action": "restart" }), false);
                serde_json::to_value(s).map_err(|e| e.to_string())
            }),
        "local_access.rotate_key" => codex_local_access::rotate_local_access_api_key()
            .await
            .and_then(|s| {
                notify_changed(ctx, "local_access:updated", json!({ "action": "rotate_key" }), false);
                serde_json::to_value(s).map_err(|e| e.to_string())
            }),
        "local_access.rotate_named_key" => match req_str(params, "key_id") {
            Ok(id) => codex_local_access::rotate_local_access_named_api_key(id.to_string())
                .await
                .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
            Err(e) => Err(e),
        },
        "local_access.delete_key" => match req_str(params, "key_id") {
            Ok(id) => codex_local_access::delete_local_access_api_key(id.to_string())
                .await
                .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
            Err(e) => Err(e),
        },
        "local_access.clear_stats" => codex_local_access::clear_local_access_stats()
            .await
            .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
        "local_access.reprice" => codex_local_access::reprice_local_access_request_logs()
            .await
            .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
        "local_access.set_mode" => match req_str(params, "mode").and_then(|m| {
            match m.trim().to_ascii_lowercase().as_str() {
                "legacy" => Ok(CodexLocalAccessGatewayMode::Legacy),
                "sidecar" => Ok(CodexLocalAccessGatewayMode::Sidecar),
                other => Err(format!("invalid mode `{other}`")),
            }
        }) {
            Ok(mode) => codex_local_access::update_local_access_gateway_mode(mode)
                .await
                .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
            Err(e) => Err(e),
        },
        "local_access.set_debug_logs" => match params.get("enabled").and_then(Value::as_bool) {
            Some(en) => codex_local_access::update_local_access_debug_logs(en)
                .await
                .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
            None => Err("missing bool param `enabled`".to_string()),
        },
        "local_access.remove_account" => match req_str(params, "account_id") {
            Ok(id) => codex_local_access::remove_local_access_account(id)
                .await
                .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
            Err(e) => Err(e),
        },

        // --- Queue ---
        "queue.status" => codex_task_queue::get_queue_state()
            .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
        "queue.list" => serde_json::to_value(codex_task_queue::load_tasks()).map_err(|e| e.to_string()),
        "queue.retry" => req_str(params, "task_id").and_then(|id| {
            codex_task_queue::retry_task(id)?;
            notify_changed(ctx, "queue:updated", json!({ "task_id": id }), false);
            Ok(json!({ "task_id": id, "retried": true }))
        }),
        "queue.delete" => req_str(params, "task_id").and_then(|id| {
            codex_task_queue::delete_task(id)?;
            notify_changed(ctx, "queue:updated", json!({ "task_id": id }), false);
            Ok(json!({ "task_id": id, "deleted": true }))
        }),
        "queue.clear_completed" => codex_task_queue::clear_completed_tasks().map(|_| {
            notify_changed(ctx, "queue:updated", json!({ "cleared": true }), false);
            json!({ "cleared": true })
        }),
        "queue.step" => codex_task_queue::run_queue_dispatcher_step()
            .await
            .map(|_| json!({ "stepped": true })),

        // --- Auto-Resume ---
        "auto_resume.detect" => serde_json::to_value(codex_auto_resume::detect_all_interrupted_tasks().await)
            .map_err(|e| e.to_string()),
        "auto_resume.history" => {
            serde_json::to_value(codex_auto_resume::load_resumed_task_records()).map_err(|e| e.to_string())
        }
        "auto_resume.clear_history" => codex_auto_resume::clear_resumed_task_records()
            .map(|_| json!({ "cleared": true })),
        "auto_resume.exclude" => (|| {
            let id = req_str(params, "task_id")?;
            let excluded = params.get("excluded").and_then(Value::as_bool).unwrap_or(true);
            codex_auto_resume::set_task_excluded(id, excluded)?;
            Ok(json!({ "task_id": id, "excluded": excluded }))
        })(),

        // --- Pelican ---
        "pelican.cancel" => match req_str(params, "batch_id") {
            Ok(id) => codex_pelican::cancel(id.to_string())
                .await
                .and_then(|b| serde_json::to_value(b).map_err(|e| e.to_string())),
            Err(e) => Err(e),
        },
        "pelican.delete" => match req_str(params, "batch_id") {
            Ok(id) => codex_pelican::delete(id.to_string())
                .await
                .map(|_| json!({ "deleted": id })),
            Err(e) => Err(e),
        },
        "pelican.update_retention" => match params.get("days").and_then(Value::as_u64) {
            Some(d) => codex_pelican::update_retention_days(d as u32)
                .await
                .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
            None => Err("missing u32 param `days`".to_string()),
        },
        "pelican.cleanup" => codex_pelican::cleanup_expired()
            .await
            .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
        "pelican.clear_all" => codex_pelican::clear_all()
            .await
            .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),

        // --- Sessions & Wakeup ---
        "session.empty_trash" => codex_session_manager::empty_session_trash_across_instances()
            .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
        "wakeup.clear_history" => codex_wakeup::clear_history().map(|_| json!({ "cleared": true })),
        "wakeup.ag_history" => wakeup_history::load_history()
            .and_then(|h| serde_json::to_value(h).map_err(|e| e.to_string())),

        // --- Group ---
        "group.show" => serde_json::to_value(group_settings::load_group_settings()).map_err(|e| e.to_string()),
        "group.set" => (|| {
            let settings: group_settings::GroupSettings = serde_json::from_value(
                params.get("settings").cloned().ok_or("missing `settings`")?,
            )
            .map_err(|e| e.to_string())?;
            group_settings::update_group_settings(settings.clone())?;
            notify_changed(ctx, "group:updated", json!({}), true);
            serde_json::to_value(settings).map_err(|e| e.to_string())
        })(),

        // --- SSH ---
        "ssh.list" => ssh_server::list_servers()
            .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
        "ssh.select" => ssh_server::select_server(
            req_opt_str(params, "server_id").map(ToString::to_string),
            req_opt_str(params, "platform").map(ToString::to_string),
        )
        .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
        "ssh.upsert" => (|| {
            let server: SshServer = serde_json::from_value(
                params.get("server").cloned().ok_or("missing `server`")?,
            )
            .map_err(|e| e.to_string())?;
            let list = ssh_server::upsert_server(server)?;
            notify_changed(ctx, "ssh:updated", json!({}), false);
            serde_json::to_value(list).map_err(|e| e.to_string())
        })(),
        "ssh.delete" => req_str(params, "server_id").and_then(|id| {
            let list = ssh_server::delete_server(id)?;
            notify_changed(ctx, "ssh:updated", json!({}), false);
            serde_json::to_value(list).map_err(|e| e.to_string())
        }),
        "ssh.sync_codex" => ssh_server::sync_current_account_to_server(
            req_opt_str(params, "server_id").map(ToString::to_string),
        )
        .await
        .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
        "ssh.sync_antigravity" => ssh_server::sync_current_antigravity_account_to_server(
            req_opt_str(params, "server_id").map(ToString::to_string),
        )
        .await
        .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
        "ssh.sync_workbuddy" => ssh_server::sync_current_workbuddy_account_to_server(
            req_opt_str(params, "server_id").map(ToString::to_string),
        )
        .await
        .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
        "ssh.sync_workbuddy_ai" => ssh_server::sync_current_workbuddy_ai_account_to_server(
            req_opt_str(params, "server_id").map(ToString::to_string),
        )
        .await
        .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
        "ssh.refresh_codex" => ssh_server::refresh_synced_codex_credentials()
            .await
            .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
        "ssh.refresh_antigravity" => {
            let lead = params.get("lead_seconds").and_then(Value::as_i64).unwrap_or(300);
            ssh_server::refresh_synced_antigravity_credentials(lead)
                .await
                .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string()))
        }
        "ssh.refresh_workbuddy" => ssh_server::refresh_synced_workbuddy_credentials()
            .await
            .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),

        // --- Backup ---
        "backup.cleanup" => backup_storage::cleanup_behavior_backups()
            .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
        "backup.prune" => match (req_str(params, "source"), req_str(params, "scope")) {
            (Ok(src), Ok(scope)) => backup_storage::prune_behavior_backups(src, scope)
                .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
            (Err(e), _) | (_, Err(e)) => Err(e),
        },

        // --- Announcements & Remote Config ---
        "announce.read" => match req_str(params, "id") {
            Ok(id) => announcement::mark_announcement_as_read(id)
                .await
                .map(|_| json!({ "id": id, "read": true })),
            Err(e) => Err(e),
        },
        "announce.read_all" => announcement::mark_all_announcements_as_read()
            .await
            .map(|_| json!({ "ok": true })),
        "remote_config.refresh" => remote_config::force_refresh_remote_config_state()
            .await
            .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),

        other => {
            return IpcResponse::err(req.id, -32601, format!("Method not found: {other}"), None);
        }
    };

    match res {
        Ok(value) => IpcResponse::ok(req.id, value),
        Err(msg) => IpcResponse::err(req.id, -32000, msg, None),
    }
}
