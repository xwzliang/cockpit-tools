use cockpit_core::ipc::{self, IpcRequest, IpcResponse, TransportTarget};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

use crate::output::{CliContext, CliError};

/// Attempt to forward a CLI operation to the running daemon (`daemon.sock`) or
/// GUI (`gui.sock`). Returns:
/// - `Ok(Some(value))` when handled over IPC
/// - `Ok(None)` when `--no-daemon` is set or no IPC endpoint is reachable
///   (caller falls back cleanly to `StoreFileLock`-guarded direct access)
/// - `Err(CliError)` when the live IPC server returned an error response
pub async fn maybe_forward(
    ctx: &CliContext,
    method: &str,
    params: Value,
) -> Result<Option<Value>, CliError> {
    if ctx.no_daemon {
        return Ok(None);
    }
    let data_dir = ctx.resolve_data_dir()?;
    let timeout = ctx.timeout_secs.unwrap_or(30);
    let target = ipc::resolve_transport_target(&data_dir, ctx.no_daemon, ctx.daemon_sock.as_deref());
    let res = try_call(
        &data_dir,
        ctx.no_daemon,
        ctx.daemon_sock.as_deref(),
        method,
        params,
        timeout,
    )
    .await;
    match res {
        Ok(Some(val)) => {
            if ctx.verbose > 0 {
                eprintln!("[ipc] forwarded {method} via {target:?}");
            }
            Ok(Some(val))
        }
        Ok(None) => {
            if ctx.verbose > 1 {
                eprintln!("[ipc] no live endpoint for {method}; using direct StoreFileLock access");
            }
            Ok(None)
        }
        Err(msg) => Err(CliError::general(msg)),
    }
}

#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::UnixStream;

/// Send a single JSON-RPC 2.0 request to the resolved local IPC endpoint.
/// Returns `Ok(Some(value))` when the daemon/GUI handled it, `Ok(None)` when
/// no live IPC server is reachable (caller may fall back to `StoreFileLock`).
#[cfg(unix)]
pub async fn try_call(
    data_dir: &Path,
    no_daemon: bool,
    override_sock: Option<&Path>,
    method: &str,
    params: Value,
    timeout_secs: u64,
) -> Result<Option<Value>, String> {
    let target = ipc::resolve_transport_target(data_dir, no_daemon, override_sock);
    let sock_path = match target {
        TransportTarget::DaemonIpc(p) | TransportTarget::GuiIpc(p) => p,
        TransportTarget::DirectLocal => return Ok(None),
    };
    let res = try_call_socket(&sock_path, method, params, timeout_secs).await;
    match res {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.starts_with("CONNECT_FAILED:") => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(unix)]
pub async fn try_call_socket(
    sock_path: &Path,
    method: &str,
    params: Value,
    timeout_secs: u64,
) -> Result<Value, String> {
    let stream = tokio::time::timeout(
        Duration::from_secs(timeout_secs.max(1)),
        UnixStream::connect(sock_path),
    )
    .await
    .map_err(|_| format!("CONNECT_FAILED: timeout connecting to {}", sock_path.display()))?
    .map_err(|e| format!("CONNECT_FAILED: {e}"))?;

    let req = IpcRequest::new(1, method, params);
    let mut line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    line.push('\n');

    let (reader, mut writer) = stream.into_split();
    writer
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("IPC write error: {e}"))?;
    writer
        .flush()
        .await
        .map_err(|e| format!("IPC flush error: {e}"))?;

    let mut buf = String::new();
    let mut lines = BufReader::new(reader);
    let n = tokio::time::timeout(
        Duration::from_secs(timeout_secs.max(1)),
        lines.read_line(&mut buf),
    )
    .await
    .map_err(|_| "IPC read timeout".to_string())?
    .map_err(|e| format!("IPC read error: {e}"))?;

    if n == 0 {
        return Err("IPC server closed connection without responding".to_string());
    }

    let resp: IpcResponse =
        serde_json::from_str(buf.trim()).map_err(|e| format!("Invalid IPC response: {e}"))?;
    if let Some(err) = resp.error {
        return Err(format!("IPC error {}: {}", err.code, err.message));
    }
    Ok(resp.result.unwrap_or(Value::Null))
}

#[cfg(unix)]
pub async fn subscribe_events(sock_path: &Path) -> Result<(), String> {
    let stream = UnixStream::connect(sock_path)
        .await
        .map_err(|e| format!("Failed to connect to {}: {e}", sock_path.display()))?;
    let req = IpcRequest::new(1, "daemon.subscribe", serde_json::json!({}));
    let mut line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    line.push('\n');
    let (reader, mut writer) = stream.into_split();
    writer
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("IPC write error: {e}"))?;
    writer.flush().await.map_err(|e| e.to_string())?;

    let mut lines = BufReader::new(reader).lines();
    while let Some(evt) = lines.next_line().await.map_err(|e| e.to_string())? {
        if !evt.trim().is_empty() {
            println!("{evt}");
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub async fn try_call(
    _data_dir: &Path,
    _no_daemon: bool,
    _override_sock: Option<&Path>,
    _method: &str,
    _params: Value,
    _timeout_secs: u64,
) -> Result<Option<Value>, String> {
    Ok(None)
}

#[cfg(not(unix))]
pub async fn try_call_socket(
    _sock_path: &Path,
    _method: &str,
    _params: Value,
    _timeout_secs: u64,
) -> Result<Value, String> {
    Err("CONNECT_FAILED: Named-pipe IPC client not supported on this build target".to_string())
}

#[cfg(not(unix))]
pub async fn subscribe_events(_sock_path: &Path) -> Result<(), String> {
    Err("Event streaming requires Unix domain socket support".to_string())
}
