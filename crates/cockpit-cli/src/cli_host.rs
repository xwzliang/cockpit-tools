use cockpit_core::host_runtime::{DomainEvent, HostRuntime, NotificationRequest};
use serde_json::json;
use std::process::Command;

/// Headless CLI host adapter implementing `cockpit_core::host_runtime::HostRuntime`.
pub struct CliHostRuntime {
    pub jsonl_events: bool,
    pub no_browser: bool,
    pub verbose: u8,
}

impl CliHostRuntime {
    pub fn new(jsonl_events: bool, no_browser: bool, verbose: u8) -> Self {
        Self {
            jsonl_events,
            no_browser,
            verbose,
        }
    }
}

impl HostRuntime for CliHostRuntime {
    fn emit(&self, event: DomainEvent) {
        if self.jsonl_events {
            let line = json!({
                "schema_version": crate::output::SCHEMA_VERSION,
                "event": event.name,
                "ts": chrono::Utc::now().to_rfc3339(),
                "data": event.payload,
            });
            if let Ok(raw) = serde_json::to_string(&line) {
                println!("{raw}");
            }
        } else if self.verbose > 0 {
            eprintln!("[event] {} {}", event.name, event.payload);
        }
    }

    fn notify(&self, notice: NotificationRequest) {
        eprintln!("[notify] {}: {}", notice.title, notice.body);
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        if self.no_browser {
            eprintln!("Open this URL in your browser:\n  {url}");
            return Ok(());
        }
        eprintln!("Opening URL: {url}");
        open_with_os(url)
    }
}

pub fn open_with_os(target: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let status = Command::new("open").arg(target).spawn();
    #[cfg(target_os = "windows")]
    let status = Command::new("cmd")
        .args(["/C", "start", "", target])
        .spawn();
    #[cfg(target_os = "linux")]
    let status = Command::new("xdg-open").arg(target).spawn();

    match status {
        Ok(_) => Ok(()),
        Err(err) => Err(format!("Failed to open `{target}`: {err}")),
    }
}
