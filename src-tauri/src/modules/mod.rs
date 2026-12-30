// Re-export canonical zero-Tauri core modules so existing `crate::modules::*`
// paths across `src-tauri` remain unchanged.
pub use cockpit_core::modules::*;

pub mod codex_pelican_preview;
pub mod floating_card_window;
pub mod linux_updater;
pub mod macos_native_menu;
pub mod main_window_state;
pub mod tray;
pub mod workbuddy_webview;
pub mod renderer_recovery;
