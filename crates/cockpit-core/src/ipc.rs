//! Shared local IPC contract for coordinating CLI, daemon, and GUI hosts.
//!
//! When a standalone `cockpit daemon` or a running GUI exposes the local IPC
//! endpoint, mutating runtime operations are forwarded over JSON-RPC 2.0. When
//! neither is active, CLI commands fall back to direct `StoreFileLock`-guarded
//! disk access.

use crate::host_runtime::DomainEvent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const IPC_SCHEMA_VERSION: u32 = 1;
pub const DAEMON_SOCKET_FILE: &str = "daemon.sock";
pub const DAEMON_LOCK_FILE: &str = "daemon.lock";
pub const GUI_IPC_SOCKET_FILE: &str = "gui.sock";

/// Preferred local IPC endpoint path for the given data directory.
pub fn daemon_socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join(DAEMON_SOCKET_FILE)
}

/// Companion owner-lock file used to ensure a single background scheduler owner.
pub fn daemon_lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join(DAEMON_LOCK_FILE)
}

/// Optional local IPC socket exposed by the desktop GUI when running without a
/// standalone daemon.
pub fn gui_ipc_socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join(GUI_IPC_SOCKET_FILE)
}

/// Compute a deterministic Windows named pipe path from a data directory path.
pub fn windows_named_pipe_path(kind: &str, data_dir: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data_dir.to_string_lossy().to_ascii_lowercase().hash(&mut hasher);
    format!(r"\\.\pipe\cockpit-tools-{}-{:016x}", kind, hasher.finish())
}

/// Resolution order for routing a CLI command:
/// 1. Explicit `COCKPIT_DAEMON_SOCK` override
/// 2. Running standalone `cockpit daemon` (`daemon.sock`)
/// 3. Running desktop GUI IPC endpoint (`gui.sock`)
/// 4. Direct local execution guarded by `StoreFileLock`
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportTarget {
    DaemonIpc(PathBuf),
    GuiIpc(PathBuf),
    DirectLocal,
}

pub fn resolve_transport_target(
    data_dir: &Path,
    no_daemon: bool,
    override_sock: Option<&Path>,
) -> TransportTarget {
    if no_daemon {
        return TransportTarget::DirectLocal;
    }
    if let Some(sock) = override_sock {
        if sock.exists() {
            return TransportTarget::DaemonIpc(sock.to_path_buf());
        }
    }
    let daemon = daemon_socket_path(data_dir);
    if daemon.exists() {
        return TransportTarget::DaemonIpc(daemon);
    }
    let gui = gui_ipc_socket_path(data_dir);
    if gui.exists() {
        return TransportTarget::GuiIpc(gui);
    }
    TransportTarget::DirectLocal
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IpcRequest {
    pub jsonrpc: String,
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl IpcRequest {
    pub fn new(id: u64, method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            method: method.into(),
            params,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IpcError {
    pub code: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IpcResponse {
    pub jsonrpc: String,
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<IpcError>,
}

impl IpcResponse {
    pub fn ok(id: u64, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: u64, code: i32, message: impl Into<String>, data: Option<Value>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(IpcError {
                code,
                message: message.into(),
                data,
            }),
        }
    }
}

/// Push frame emitted to clients subscribed via `daemon.subscribe`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IpcEventFrame {
    pub schema_version: u32,
    pub event: DomainEvent,
}

impl IpcEventFrame {
    pub fn new(event: DomainEvent) -> Self {
        Self {
            schema_version: IPC_SCHEMA_VERSION,
            event,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("cockpit-ipc-test-{}-{}", name, nanos));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolves_daemon_before_gui_before_direct() {
        let dir = temp_dir("order");
        assert_eq!(
            resolve_transport_target(&dir, false, None),
            TransportTarget::DirectLocal
        );

        let gui = gui_ipc_socket_path(&dir);
        fs::write(&gui, b"").unwrap();
        assert_eq!(
            resolve_transport_target(&dir, false, None),
            TransportTarget::GuiIpc(gui.clone())
        );

        let daemon = daemon_socket_path(&dir);
        fs::write(&daemon, b"").unwrap();
        assert_eq!(
            resolve_transport_target(&dir, false, None),
            TransportTarget::DaemonIpc(daemon)
        );

        assert_eq!(
            resolve_transport_target(&dir, true, None),
            TransportTarget::DirectLocal
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn override_socket_takes_precedence_when_present() {
        let dir = temp_dir("override");
        let custom = dir.join("custom.sock");
        fs::write(&custom, b"").unwrap();
        fs::write(daemon_socket_path(&dir), b"").unwrap();

        assert_eq!(
            resolve_transport_target(&dir, false, Some(&custom)),
            TransportTarget::DaemonIpc(custom)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ipc_envelope_roundtrip() {
        let req = IpcRequest::new(7, "daemon.ping", serde_json::json!({}));
        let parsed: IpcRequest =
            serde_json::from_str(&serde_json::to_string(&req).unwrap()).unwrap();
        assert_eq!(req, parsed);

        let resp = IpcResponse::ok(7, serde_json::json!({ "pong": true }));
        let parsed_resp: IpcResponse =
            serde_json::from_str(&serde_json::to_string(&resp).unwrap()).unwrap();
        assert_eq!(resp, parsed_resp);

        let frame = IpcEventFrame::new(DomainEvent::new("x", serde_json::json!(1)));
        let parsed_frame: IpcEventFrame =
            serde_json::from_str(&serde_json::to_string(&frame).unwrap()).unwrap();
        assert_eq!(frame, parsed_frame);
    }
}
