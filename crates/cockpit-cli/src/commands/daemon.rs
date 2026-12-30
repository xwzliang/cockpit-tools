use clap::Subcommand;
use cockpit_core::host_runtime::{DomainEvent, HostRuntime, NotificationRequest};
use cockpit_core::ipc::{self, IpcEventFrame, IpcRequest, IpcResponse};
use cockpit_core::modules::{
    auto_local_import, codex_app_injection, codex_local_access, codex_oauth, codex_temp_login,
    codex_wakeup_scheduler, config, kiro_oauth, provider_token_keeper, trae_oauth, wakeup_scheduler,
    web_report, websocket, windsurf_oauth, workbuddy_auto_checkin, zed_oauth,
};
use cockpit_core::store_lock::{StoreFileLock, StoreLockError};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, Notify};

#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};

use crate::ipc_client;
use crate::output::{CliContext, CliError};

#[derive(Subcommand)]
pub enum DaemonCmd {
    /// Run the headless daemon (foreground by default for systemd/launchd/containers)
    Run {
        /// Skip WebSocket server startup
        #[arg(long)]
        no_ws: bool,
        /// Skip Web Report server startup
        #[arg(long)]
        no_report: bool,
        /// Skip Codex local-access gateway restoration
        #[arg(long)]
        no_local_access: bool,
        /// Skip background schedulers (token keeper, wakeups, auto-checkin, auto-import, refresh)
        #[arg(long)]
        no_schedulers: bool,
    },
    /// Check daemon lock and ping IPC endpoint
    Status,
    /// Stop a running daemon gracefully via IPC
    Stop,
    /// Stop and restart the daemon in the background
    Restart,
    /// Reload configuration inside the running daemon
    Reload,
    /// Stream live domain events from the running daemon as JSONL
    Events,
    /// Install OS login/background service (launchd plist / systemd user unit / Task Scheduler)
    InstallService {
        /// Print unit/plist content without writing to disk or activating
        #[arg(long)]
        print: bool,
    },
    /// Uninstall OS login/background service
    UninstallService,
}

#[derive(Clone)]
struct DaemonState {
    started_at: Instant,
    pid: u32,
    data_dir: PathBuf,
    sock_path: PathBuf,
    loops: Vec<&'static str>,
    shutdown: Arc<Notify>,
    events_tx: broadcast::Sender<String>,
}

struct DaemonHostRuntime {
    events_tx: broadcast::Sender<String>,
}

impl HostRuntime for DaemonHostRuntime {
    fn emit(&self, event: DomainEvent) {
        if let Ok(line) = serde_json::to_string(&IpcEventFrame::new(event)) {
            let _ = self.events_tx.send(line);
        }
    }

    fn notify(&self, notice: NotificationRequest) {
        self.emit(DomainEvent::new(
            "system:notify",
            json!({ "title": notice.title, "body": notice.body }),
        ));
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        crate::cli_host::open_with_os(url)
    }
}

pub async fn run(ctx: &CliContext, cmd: DaemonCmd) -> Result<(), CliError> {
    let data_dir = ctx.resolve_data_dir()?;
    let sock_path = ctx
        .daemon_sock
        .clone()
        .unwrap_or_else(|| ipc::daemon_socket_path(&data_dir));

    match cmd {
        DaemonCmd::Run {
            no_ws,
            no_report,
            no_local_access,
            no_schedulers,
        } => {
            run_daemon(
                ctx,
                data_dir,
                sock_path,
                no_ws,
                no_report,
                no_local_access,
                no_schedulers,
            )
            .await
        }
        DaemonCmd::Status => {
            let lock_path = ipc::daemon_lock_path(&data_dir);
            let lock_held = if lock_path.exists() {
                match StoreFileLock::try_lock(&lock_path) {
                    Ok(_guard) => false,
                    Err(StoreLockError::Busy { .. }) => true,
                    Err(_) => false,
                }
            } else {
                false
            };
            let ping = ipc_client::try_call_socket(
                &sock_path,
                "daemon.status",
                json!({}),
                ctx.timeout_secs.unwrap_or(3),
            )
            .await;
            let running = ping.is_ok();
            let details = ping.ok();
            ctx.emit_ok(
                "daemon.status",
                &json!({
                    "running": running,
                    "lock_held": lock_held,
                    "lock_path": lock_path,
                    "socket_path": sock_path,
                    "socket_exists": sock_path.exists(),
                    "info": details,
                }),
            )
        }
        DaemonCmd::Stop => {
            let res = ipc_client::try_call_socket(
                &sock_path,
                "daemon.stop",
                json!({}),
                ctx.timeout_secs.unwrap_or(5),
            )
            .await
            .map_err(|e| CliError::not_found(format!("Daemon is not reachable: {e}")))?;
            // Wait briefly for socket cleanup.
            for _ in 0..20 {
                if !sock_path.exists() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            ctx.emit_ok("daemon.stop", &res)
        }
        DaemonCmd::Reload => {
            let res = ipc_client::try_call_socket(
                &sock_path,
                "daemon.reload",
                json!({}),
                ctx.timeout_secs.unwrap_or(5),
            )
            .await
            .map_err(|e| CliError::not_found(format!("Daemon is not reachable: {e}")))?;
            ctx.emit_ok("daemon.reload", &res)
        }
        DaemonCmd::Restart => {
            if sock_path.exists() {
                let _ = ipc_client::try_call_socket(&sock_path, "daemon.stop", json!({}), 5).await;
                for _ in 0..30 {
                    if !sock_path.exists() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            let exe = std::env::current_exe().map_err(|e| CliError::general(e.to_string()))?;
            let mut command = std::process::Command::new(exe);
            command
                .arg("--data-dir")
                .arg(&data_dir)
                .arg("daemon")
                .arg("run")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let child = command.spawn().map_err(|e| CliError::general(e.to_string()))?;
            let pid = child.id();
            for _ in 0..30 {
                if ipc_client::try_call_socket(&sock_path, "daemon.ping", json!({}), 2)
                    .await
                    .is_ok()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            ctx.emit_ok(
                "daemon.restart",
                &json!({ "pid": pid, "socket_path": sock_path, "ready": sock_path.exists() }),
            )
        }
        DaemonCmd::Events => {
            ipc_client::subscribe_events(&sock_path)
                .await
                .map_err(CliError::general)?;
            Ok(())
        }
        DaemonCmd::InstallService { print } => install_service(ctx, &data_dir, print),
        DaemonCmd::UninstallService => uninstall_service(ctx),
    }
}

async fn run_daemon(
    _ctx: &CliContext,
    data_dir: PathBuf,
    sock_path: PathBuf,
    no_ws: bool,
    no_report: bool,
    no_local_access: bool,
    no_schedulers: bool,
) -> Result<(), CliError> {
    std::fs::create_dir_all(&data_dir).map_err(|e| CliError::general(e.to_string()))?;
    let lock_path = ipc::daemon_lock_path(&data_dir);
    let _owner_lock = StoreFileLock::try_lock(&lock_path).map_err(|e| match e {
        StoreLockError::Busy { .. } => CliError::precondition(format!(
            "Another daemon or GUI scheduler already holds {}",
            lock_path.display()
        )),
        other => CliError::general(other.to_string()),
    })?;

    let (events_tx, _) = broadcast::channel::<String>(256);
    cockpit_core::host_runtime::init_host_runtime(Arc::new(DaemonHostRuntime {
        events_tx: events_tx.clone(),
    }));

    let mut loops: Vec<&'static str> = vec!["ipc"];

    if !no_ws {
        tokio::spawn(async {
            websocket::start_server().await;
        });
        loops.push("websocket");
    }

    if !no_report {
        tokio::spawn(async {
            web_report::start_server().await;
        });
        loops.push("web_report");
    }

    if !no_local_access {
        tokio::spawn(async {
            codex_local_access::restore_local_access_gateway().await;
            codex_local_access::restore_instance_gateways_on_startup().await;
        });
        loops.push("local_access");
    }

    if !no_schedulers {
        let _ = std::thread::spawn(|| {
            let _ = codex_app_injection::restore_running_profiles();
        });
        loops.push("codex_app_injection");

        tokio::spawn(async {
            codex_oauth::restore_pending_oauth_listener();
            windsurf_oauth::restore_pending_oauth_listener();
            kiro_oauth::restore_pending_oauth_listener();
            trae_oauth::restore_pending_oauth_listener();
            zed_oauth::restore_pending_oauth_listener();
        });
        loops.push("oauth_listeners");

        provider_token_keeper::ensure_started();
        loops.push("provider_token_keeper");

        auto_local_import::ensure_started();
        loops.push("auto_local_import");

        codex_temp_login::ensure_cleanup_loop_started();
        loops.push("codex_temp_login_gc");

        let _ = std::thread::spawn(|| {
            wakeup_scheduler::restore_state_from_disk();
            wakeup_scheduler::ensure_started();
            codex_wakeup_scheduler::ensure_started();
            codex_wakeup_scheduler::trigger_startup_tasks_if_needed();
        });
        loops.push("wakeup_scheduler");
        loops.push("codex_wakeup_scheduler");

        workbuddy_auto_checkin::start_auto_checkin_scheduler();
        loops.push("workbuddy_auto_checkin");

        spawn_periodic_refresh_loop();
        loops.push("periodic_refresh");
    }

    let shutdown = Arc::new(Notify::new());
    let state = DaemonState {
        started_at: Instant::now(),
        pid: std::process::id(),
        data_dir: data_dir.clone(),
        sock_path: sock_path.clone(),
        loops: loops.clone(),
        shutdown: shutdown.clone(),
        events_tx,
    };

    #[cfg(unix)]
    let listener = {
        if sock_path.exists() {
            let _ = std::fs::remove_file(&sock_path);
        }
        let listener = UnixListener::bind(&sock_path).map_err(|e| {
            CliError::general(format!(
                "Failed to bind daemon socket {}: {e}",
                sock_path.display()
            ))
        })?;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
        listener
    };

    eprintln!(
        "cockpit daemon started (pid={}, sock={}, loops={})",
        state.pid,
        sock_path.display(),
        loops.join(",")
    );

    #[cfg(unix)]
    {
        let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .map_err(|e| CliError::general(e.to_string()))?;
        let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
            .map_err(|e| CliError::general(e.to_string()))?;

        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    if let Ok((stream, _)) = accepted {
                        let st = state.clone();
                        tokio::spawn(async move {
                            handle_client(st, stream).await;
                        });
                    }
                }
                _ = state.shutdown.notified() => {
                    break;
                }
                _ = sigterm.recv() => {
                    break;
                }
                _ = sigint.recv() => {
                    break;
                }
            }
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }

    codex_app_injection::stop_all();
    #[cfg(unix)]
    {
        let _ = std::fs::remove_file(&sock_path);
    }
    eprintln!("cockpit daemon stopped.");
    Ok(())
}

fn spawn_periodic_refresh_loop() {
    tokio::spawn(async {
        // Lightweight periodic tick that respects `UserConfig` refresh settings.
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        let mut elapsed_minutes: u64 = 0;
        loop {
            ticker.tick().await;
            elapsed_minutes = elapsed_minutes.saturating_add(1);
            let cfg = config::get_user_config();
            let ag_mins = cfg.auto_refresh_minutes.max(0) as u64;
            if ag_mins > 0 && elapsed_minutes % ag_mins == 0 {
                let _ = cockpit_core::modules::account::refresh_all_quotas_logic(
                    cockpit_core::modules::account::QuotaRefreshTrigger::Auto,
                )
                .await;
            }
        }
    });
}

#[cfg(unix)]
async fn handle_client(state: DaemonState, stream: UnixStream) {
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
        let mut rx = state.events_tx.subscribe();
        let ack = IpcResponse::ok(req.id, json!({ "subscribed": true }));
        if let Ok(s) = serde_json::to_string(&ack) {
            if writer.write_all(format!("{s}\n").as_bytes()).await.is_err() {
                return;
            }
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

    let resp = dispatch_ipc(&state, &req).await;
    if let Ok(s) = serde_json::to_string(&resp) {
        let _ = writer.write_all(format!("{s}\n").as_bytes()).await;
        let _ = writer.flush().await;
    }
}

async fn dispatch_ipc(state: &DaemonState, req: &IpcRequest) -> IpcResponse {
    match req.method.as_str() {
        "daemon.ping" => IpcResponse::ok(req.id, json!({ "pong": true, "pid": state.pid })),
        "daemon.status" => {
            let cfg = config::get_user_config();
            IpcResponse::ok(
                req.id,
                json!({
                    "pid": state.pid,
                    "uptime_secs": state.started_at.elapsed().as_secs(),
                    "data_dir": state.data_dir,
                    "socket_path": state.sock_path,
                    "loops": state.loops,
                    "ws_enabled": cfg.ws_enabled,
                    "ws_port": cfg.ws_port,
                    "report_enabled": cfg.report_enabled,
                    "report_port": cfg.report_port,
                    "schema_version": ipc::IPC_SCHEMA_VERSION,
                }),
            )
        }
        "daemon.stop" => {
            state.shutdown.notify_waiters();
            IpcResponse::ok(req.id, json!({ "stopping": true, "pid": state.pid }))
        }
        "daemon.reload" => match config::load_user_config() {
            Ok(_) => IpcResponse::ok(req.id, json!({ "reloaded": true })),
            Err(e) => IpcResponse::err(req.id, -32000, e, None),
        },
        "config.get" => {
            let cfg = config::get_user_config();
            match serde_json::to_value(cfg) {
                Ok(v) => IpcResponse::ok(req.id, v),
                Err(e) => IpcResponse::err(req.id, -32000, e.to_string(), None),
            }
        }
        "account.current" => {
            let platform = req
                .params
                .get("platform")
                .and_then(Value::as_str)
                .unwrap_or("antigravity");
            let id = match platform.parse::<crate::platform::PlatformId>() {
                Ok(pid) => crate::commands::account::current_account_id(pid),
                Err(e) => return IpcResponse::err(req.id, -32602, e, None),
            };
            IpcResponse::ok(req.id, json!({ "platform": platform, "account_id": id }))
        }
        other => IpcResponse::err(req.id, -32601, format!("Method not found: {other}"), None),
    }
}

fn service_definition(exe: &Path, data_dir: &Path) -> (Option<PathBuf>, String) {
    let exe_str = exe.display();
    let data_str = data_dir.display();
    if cfg!(target_os = "macos") {
        let path = dirs::home_dir()
            .map(|h| h.join("Library/LaunchAgents/com.cockpit-tools.daemon.plist"));
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.cockpit-tools.daemon</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe_str}</string>
    <string>--data-dir</string>
    <string>{data_str}</string>
    <string>daemon</string>
    <string>run</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
</dict>
</plist>
"#
        );
        (path, plist)
    } else if cfg!(target_os = "linux") {
        let path = dirs::config_dir()
            .map(|c| c.join("systemd/user/cockpit-daemon.service"));
        let unit = format!(
            r#"[Unit]
Description=Cockpit Tools Headless Daemon
After=network-online.target

[Service]
Type=simple
ExecStart="{exe_str}" --data-dir "{data_str}" daemon run
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
"#
        );
        (path, unit)
    } else {
        let cmd = format!(
            r#"schtasks /Create /F /SC ONLOGON /TN "CockpitToolsDaemon" /TR "\"{exe_str}\" --data-dir \"{data_str}\" daemon run""#
        );
        (None, cmd)
    }
}

fn install_service(ctx: &CliContext, data_dir: &Path, print: bool) -> Result<(), CliError> {
    let exe = std::env::current_exe().map_err(|e| CliError::general(e.to_string()))?;
    let (target_path, content) = service_definition(&exe, data_dir);
    if print || ctx.dry_run {
        if ctx.is_machine_output() {
            return ctx.emit_ok(
                "daemon.install_service",
                &json!({ "dry_run": true, "path": target_path, "content": content }),
            );
        }
        print!("{content}");
        return Ok(());
    }
    let path = target_path.ok_or_else(|| {
        CliError::general(format!(
            "Run this command on Windows to register the service:\n{content}"
        ))
    })?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| CliError::general(e.to_string()))?;
    }
    cockpit_core::modules::atomic_write::write_string_atomic(&path, &content)
        .map_err(CliError::general)?;
    ctx.emit_ok(
        "daemon.install_service",
        &json!({
            "installed": true,
            "path": path,
            "hint": if cfg!(target_os = "macos") {
                "launchctl load -w ~/Library/LaunchAgents/com.cockpit-tools.daemon.plist"
            } else {
                "systemctl --user daemon-reload && systemctl --user enable --now cockpit-daemon.service"
            }
        }),
    )
}

fn uninstall_service(ctx: &CliContext) -> Result<(), CliError> {
    let exe = std::env::current_exe().map_err(|e| CliError::general(e.to_string()))?;
    let data_dir = ctx.resolve_data_dir()?;
    let (target_path, _) = service_definition(&exe, &data_dir);
    if let Some(path) = target_path {
        if path.exists() && !ctx.dry_run {
            std::fs::remove_file(&path).map_err(|e| CliError::general(e.to_string()))?;
        }
        return ctx.emit_ok(
            "daemon.uninstall_service",
            &json!({ "removed": true, "path": path, "dry_run": ctx.dry_run }),
        );
    }
    ctx.emit_ok(
        "daemon.uninstall_service",
        &json!({ "hint": r#"schtasks /Delete /F /TN "CockpitToolsDaemon""# }),
    )
}
