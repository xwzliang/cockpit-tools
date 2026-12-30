use cockpit_core::host_runtime::{
    AppearanceChange, DomainEvent, HostRuntime, NotificationRequest,
};
use tauri::{AppHandle, Emitter};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_notification::NotificationExt as _;
use tauri_plugin_opener::OpenerExt as _;

use crate::modules;

/// Desktop host adapter implementing `cockpit_core::host_runtime::HostRuntime`
/// on top of Tauri APIs.
pub struct TauriHostRuntime {
    app: AppHandle,
}

impl TauriHostRuntime {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl HostRuntime for TauriHostRuntime {
    fn emit(&self, event: DomainEvent) {
        if let Err(err) = self.app.emit(&event.name, event.payload) {
            modules::logger::log_warn(&format!(
                "[HostRuntime] 发送事件失败 name={}: {}",
                event.name, err
            ));
        }
    }

    fn notify(&self, notice: NotificationRequest) {
        let result = self
            .app
            .notification()
            .builder()
            .title(&notice.title)
            .body(&notice.body)
            .show();
        if let Err(err) = result {
            modules::logger::log_warn(&format!(
                "[HostRuntime] 发送系统通知失败 title={}: {}",
                notice.title, err
            ));
        }
    }

    fn request_tray_refresh(&self) {
        if let Err(err) = modules::tray::update_tray_menu(&self.app) {
            modules::logger::log_warn(&format!("[HostRuntime] 更新托盘菜单失败: {}", err));
        }
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        self.app
            .opener()
            .open_url(url, None::<&str>)
            .map_err(|err| format!("打开链接失败: {}", err))
    }

    fn get_auto_launch(&self) -> Result<bool, String> {
        self.app
            .autolaunch()
            .is_enabled()
            .map_err(|err| format!("读取应用自启动状态失败: {}", err))
    }

    fn set_auto_launch(&self, enabled: bool) -> Result<(), String> {
        if enabled {
            self.app
                .autolaunch()
                .enable()
                .map_err(|err| format!("启用应用自启动失败: {}", err))
        } else {
            self.app
                .autolaunch()
                .disable()
                .map_err(|err| format!("停用应用自启动失败: {}", err))
        }
    }

    fn apply_platform_appearance(&self, change: AppearanceChange) {
        match change {
            AppearanceChange::DockVisibility => {
                #[cfg(target_os = "macos")]
                crate::apply_macos_activation_policy(&self.app);
            }
            AppearanceChange::TrayIconStyle => {
                #[cfg(target_os = "macos")]
                if let Err(err) = modules::tray::apply_tray_icon_style(&self.app) {
                    modules::logger::log_warn(&format!(
                        "[HostRuntime] 应用 macOS 菜单栏图标样式失败: {}",
                        err
                    ));
                }
            }
            AppearanceChange::FloatingCardAlwaysOnTop => {
                if let Err(err) =
                    modules::floating_card_window::apply_floating_card_always_on_top(&self.app)
                {
                    modules::logger::log_warn(&format!(
                        "[HostRuntime] 应用悬浮卡片置顶状态失败: {}",
                        err
                    ));
                }
            }
            AppearanceChange::Language => {
                let _ = modules::tray::update_tray_menu(&self.app);
            }
        }
    }
}
