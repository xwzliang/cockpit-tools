use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{Arc, OnceLock};

/// Structured domain events emitted by core operations so CLI, daemon,
/// and GUI hosts can consume them uniformly without depending on Tauri.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DomainEvent {
    pub name: String,
    pub payload: Value,
    pub timestamp_ms: i64,
}

impl DomainEvent {
    pub fn new(name: impl Into<String>, payload: Value) -> Self {
        Self {
            name: name.into(),
            payload,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum NotificationUrgency {
    Low,
    #[default]
    Normal,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NotificationRequest {
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub urgency: NotificationUrgency,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

impl NotificationRequest {
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            urgency: NotificationUrgency::Normal,
            tag: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AppearanceChange {
    DockVisibility,
    TrayIconStyle,
    FloatingCardAlwaysOnTop,
    Language,
}

/// Host abstraction separating `cockpit-core` business logic from Tauri,
/// CLI, daemon, and test environments.
pub trait HostRuntime: Send + Sync {
    /// Emit a structured lifecycle or progress event.
    fn emit(&self, event: DomainEvent);

    /// Deliver a user notification (OS toast in GUI; log/IPC/optional notify in daemon).
    fn notify(&self, notice: NotificationRequest);

    /// Request a desktop tray menu refresh (no-op in headless hosts).
    fn request_tray_refresh(&self) {}

    /// Open or surface an external URL (system browser or printed URL in headless mode).
    fn open_url(&self, url: &str) -> Result<(), String>;

    /// Open an OAuth login window when supported (GUI WebView) or fall back to `open_url`.
    fn open_oauth_window(&self, _label: &str, url: &str, _incognito: bool) -> Result<(), String> {
        self.open_url(url)
    }

    /// Close a previously opened OAuth login window (no-op in headless hosts).
    fn close_oauth_window(&self, _label: &str) {}

    /// Optional directory containing bundled application resources.
    fn resource_dir(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// Surface the main window and optionally navigate to a page (no-op in headless hosts).
    fn show_main_window_and_navigate(&self, _page: Option<&str>) {}

    /// Query or mutate OS login auto-launch registration.
    fn get_auto_launch(&self) -> Result<bool, String> {
        Err("auto-launch is not supported by this host runtime".to_string())
    }

    fn set_auto_launch(&self, _enabled: bool) -> Result<(), String> {
        Err("auto-launch is not supported by this host runtime".to_string())
    }

    /// Apply host-specific appearance changes (macOS dock icon, tray style, floating card).
    fn apply_platform_appearance(&self, _change: AppearanceChange) {}
}

/// Default no-op host runtime used by unit tests and minimal headless callers.
#[derive(Debug, Default)]
pub struct NoopHostRuntime;

impl HostRuntime for NoopHostRuntime {
    fn emit(&self, _event: DomainEvent) {}

    fn notify(&self, _notice: NotificationRequest) {}

    fn open_url(&self, url: &str) -> Result<(), String> {
        Err(format!(
            "cannot open URL in non-interactive host runtime: {}",
            url
        ))
    }
}

static HOST_RUNTIME: OnceLock<Arc<dyn HostRuntime>> = OnceLock::new();

/// Register the process-wide `HostRuntime`.
///
/// Returns `true` if this call installed the runtime, or `false` if one was
/// already registered.
pub fn init_host_runtime(runtime: Arc<dyn HostRuntime>) -> bool {
    HOST_RUNTIME.set(runtime).is_ok()
}

/// Return the explicitly registered runtime, if any.
pub fn try_host_runtime() -> Option<Arc<dyn HostRuntime>> {
    HOST_RUNTIME.get().cloned()
}

/// Return the active `HostRuntime`, falling back to `NoopHostRuntime` when
/// no host has registered one yet.
pub fn host_runtime() -> Arc<dyn HostRuntime> {
    HOST_RUNTIME
        .get()
        .cloned()
        .unwrap_or_else(|| Arc::new(NoopHostRuntime))
}

/// Convenience helper: serialize `payload` and emit a `DomainEvent` on the
/// active `HostRuntime`.
pub fn emit<T: Serialize>(name: impl Into<String>, payload: &T) {
    let value = serde_json::to_value(payload).unwrap_or(Value::Null);
    host_runtime().emit(DomainEvent::new(name, value));
}

/// Convenience helper: send a notification via the active `HostRuntime`.
pub fn notify(title: impl Into<String>, body: impl Into<String>) {
    host_runtime().notify(NotificationRequest::new(title, body));
}

/// Convenience helper: request a tray menu refresh (no-op in headless hosts).
pub fn request_tray_refresh() {
    host_runtime().request_tray_refresh();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct RecordingRuntime {
        events: Mutex<Vec<DomainEvent>>,
        notices: Mutex<Vec<NotificationRequest>>,
        tray_refreshes: Mutex<usize>,
        urls: Mutex<Vec<String>>,
        appearances: Mutex<Vec<AppearanceChange>>,
    }

    impl RecordingRuntime {
        fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
                notices: Mutex::new(Vec::new()),
                tray_refreshes: Mutex::new(0),
                urls: Mutex::new(Vec::new()),
                appearances: Mutex::new(Vec::new()),
            }
        }
    }

    impl HostRuntime for RecordingRuntime {
        fn emit(&self, event: DomainEvent) {
            self.events.lock().unwrap().push(event);
        }

        fn notify(&self, notice: NotificationRequest) {
            self.notices.lock().unwrap().push(notice);
        }

        fn request_tray_refresh(&self) {
            *self.tray_refreshes.lock().unwrap() += 1;
        }

        fn open_url(&self, url: &str) -> Result<(), String> {
            self.urls.lock().unwrap().push(url.to_string());
            Ok(())
        }

        fn apply_platform_appearance(&self, change: AppearanceChange) {
            self.appearances.lock().unwrap().push(change);
        }
    }

    #[test]
    fn noop_runtime_handles_calls_safely() {
        let rt = NoopHostRuntime;
        rt.emit(DomainEvent::new("test.event", serde_json::json!({ "ok": true })));
        rt.notify(NotificationRequest::new("Title", "Body"));
        rt.request_tray_refresh();
        rt.apply_platform_appearance(AppearanceChange::Language);
        assert!(rt.open_url("https://example.com").is_err());
        assert!(rt.get_auto_launch().is_err());
        assert!(rt.set_auto_launch(true).is_err());
    }

    #[test]
    fn recording_runtime_captures_events_and_hooks() {
        let rt = RecordingRuntime::new();
        rt.emit(DomainEvent::new("account.switched", serde_json::json!({ "id": "a1" })));
        rt.notify(NotificationRequest::new("Quota Alert", "Low quota"));
        rt.request_tray_refresh();
        rt.open_url("https://example.com/auth").unwrap();
        rt.apply_platform_appearance(AppearanceChange::DockVisibility);

        assert_eq!(rt.events.lock().unwrap().len(), 1);
        assert_eq!(rt.events.lock().unwrap()[0].name, "account.switched");
        assert_eq!(rt.notices.lock().unwrap().len(), 1);
        assert_eq!(*rt.tray_refreshes.lock().unwrap(), 1);
        assert_eq!(rt.urls.lock().unwrap()[0], "https://example.com/auth");
        assert_eq!(
            rt.appearances.lock().unwrap()[0],
            AppearanceChange::DockVisibility
        );
    }

    #[test]
    fn domain_event_and_notification_roundtrip_json() {
        let event = DomainEvent::new("codex.refresh", serde_json::json!({ "count": 3 }));
        let raw = serde_json::to_string(&event).unwrap();
        let parsed: DomainEvent = serde_json::from_str(&raw).unwrap();
        assert_eq!(event, parsed);

        let notice = NotificationRequest {
            title: "Alert".to_string(),
            body: "Below threshold".to_string(),
            urgency: NotificationUrgency::Critical,
            tag: Some("quota".to_string()),
        };
        let raw_notice = serde_json::to_string(&notice).unwrap();
        let parsed_notice: NotificationRequest = serde_json::from_str(&raw_notice).unwrap();
        assert_eq!(notice, parsed_notice);
    }
}
