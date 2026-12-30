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

    fn open_oauth_window(&self, label: &str, url: &str, incognito: bool) -> Result<(), String> {
        use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
        let parsed = url::Url::parse(url).map_err(|err| format!("解析 OAuth URL 失败: {}", err))?;
        if let Some(existing) = self.app.get_webview_window(label) {
            let _ = existing.close();
        }
        let mut builder = WebviewWindowBuilder::new(&self.app, label, WebviewUrl::External(parsed))
            .title("OAuth Login")
            .inner_size(520.0, 720.0)
            .resizable(true)
            .center();
        if incognito {
            builder = builder.incognito(true);
        }
        builder
            .build()
            .map_err(|err| format!("打开 OAuth 登录窗口失败: {}", err))?;
        Ok(())
    }

    fn close_oauth_window(&self, label: &str) {
        use tauri::Manager;
        if let Some(win) = self.app.get_webview_window(label) {
            let _ = win.close();
        }
    }

    fn resource_dir(&self) -> Option<std::path::PathBuf> {
        use tauri::Manager;
        self.app.path().resource_dir().ok()
    }

    fn show_main_window_and_navigate(&self, page: Option<&str>) {
        if let Some(page) = page {
            if let Err(err) =
                modules::floating_card_window::show_main_window_and_navigate(&self.app, page)
            {
                modules::logger::log_warn(&format!(
                    "[HostRuntime] 打开主窗口并跳转页面失败 page={}: {}",
                    page, err
                ));
            }
        } else if let Err(err) = modules::floating_card_window::show_main_window(&self.app) {
            modules::logger::log_warn(&format!("[HostRuntime] 打开主窗口失败: {}", err));
        }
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

/// Desktop implementation of `cockpit_core::core_hooks::CoreHooks`, bridging
/// the small set of core-to-command callbacks without introducing circular
/// crate dependencies.
pub struct TauriCoreHooks {
    app: AppHandle,
}

impl TauriCoreHooks {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl cockpit_core::core_hooks::CoreHooks for TauriCoreHooks {
    fn on_codex_instance_store_saved(&self, store_json: serde_json::Value) {
        if let Ok(store) = serde_json::from_value::<crate::models::InstanceStore>(store_json) {
            crate::commands::codex_instance_gateway_watchdog::instance_store_saved(&store);
        }
    }

    fn resolve_antigravity_version(
        &self,
        target: Option<&str>,
    ) -> Option<cockpit_core::core_hooks::AntigravityVersionInfo> {
        crate::commands::system::resolve_antigravity_installed_version_info_for_target(target).map(
            |info| cockpit_core::core_hooks::AntigravityVersionInfo {
                product_name: info.product_name,
                version: info.version,
                app_path: info.app_path,
                source: info.source,
            },
        )
    }

    fn cached_antigravity_version(
        &self,
        target: Option<&str>,
    ) -> Option<cockpit_core::core_hooks::AntigravityVersionInfo> {
        crate::commands::system::get_cached_antigravity_installed_version_info_for_target(target)
            .map(|info| cockpit_core::core_hooks::AntigravityVersionInfo {
                product_name: info.product_name,
                version: info.version,
                app_path: info.app_path,
                source: info.source,
            })
    }

    fn detect_grok_client_version(&self) -> cockpit_core::core_hooks::BoxFuture<'_, Option<String>> {
        Box::pin(async { crate::commands::grok::detect_grok_client_version().await })
    }

    fn switch_account_legacy_antigravity(
        &self,
        account_id: String,
    ) -> cockpit_core::core_hooks::BoxFuture<'_, Result<serde_json::Value, String>> {
        let app = self.app.clone();
        Box::pin(async move {
            let switched =
                crate::commands::account::switch_account_legacy_antigravity(app, account_id).await?;
            serde_json::to_value(switched).map_err(|e| e.to_string())
        })
    }

    fn sync_selected_ssh_after_antigravity_switch(
        &self,
        account_json: serde_json::Value,
    ) -> cockpit_core::core_hooks::BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Ok(account) = serde_json::from_value::<crate::models::Account>(account_json) {
                crate::commands::account::sync_selected_server_after_antigravity_switch_logged(
                    &account,
                )
                .await;
            }
        })
    }

    fn switch_codex_account(
        &self,
        account_id: String,
        _reason: Option<String>,
    ) -> cockpit_core::core_hooks::BoxFuture<'_, Result<serde_json::Value, String>> {
        let app = self.app.clone();
        Box::pin(async move {
            let switched =
                crate::commands::codex::switch_codex_account(app, account_id, None, None, None)
                    .await?;
            serde_json::to_value(switched).map_err(|e| e.to_string())
        })
    }

    fn refresh_codex_quotas_batch(
        &self,
        account_ids: Vec<String>,
    ) -> cockpit_core::core_hooks::BoxFuture<'_, Result<usize, String>> {
        let app = self.app.clone();
        Box::pin(async move {
            crate::commands::codex::refresh_codex_quotas_batch(app, account_ids, Some(true), Some(false))
                .await
                .map(|c| c as usize)
        })
    }

    fn refresh_imported_codex_accounts(
        &self,
        accounts_json: Vec<serde_json::Value>,
    ) -> cockpit_core::core_hooks::BoxFuture<'_, Result<(), String>> {
        let app = self.app.clone();
        Box::pin(async move {
            let accounts: Vec<crate::models::codex::CodexAccount> = accounts_json
                .into_iter()
                .filter_map(|v| serde_json::from_value(v).ok())
                .collect();
            if !accounts.is_empty() {
                let _ = crate::commands::codex::refresh_imported_codex_accounts(&app, accounts).await;
            }
            Ok(())
        })
    }

    fn reactivate_imported_codex_current(
        &self,
        accounts_json: Vec<serde_json::Value>,
    ) -> cockpit_core::core_hooks::BoxFuture<'_, ()> {
        Box::pin(async move {
            let accounts: Vec<crate::models::codex::CodexAccount> = accounts_json
                .into_iter()
                .filter_map(|v| serde_json::from_value(v).ok())
                .collect();
            if !accounts.is_empty() {
                crate::commands::codex::reactivate_imported_current_if_needed(&accounts).await;
            }
        })
    }

    fn deepseek_balance_url(&self, base_url: &str) -> Option<String> {
        crate::commands::codex::codex_model_provider_deepseek_balance_url(base_url)
            .ok()
            .flatten()
    }

    fn query_deepseek_balance(
        &self,
        base_url: &str,
        api_key: &str,
    ) -> cockpit_core::core_hooks::BoxFuture<
        '_,
        Result<cockpit_core::core_hooks::DeepSeekBalanceInfo, String>,
    > {
        let base_url = base_url.to_string();
        let api_key = api_key.to_string();
        Box::pin(async move {
            let url = crate::commands::codex::codex_model_provider_deepseek_balance_url(&base_url)?
                .ok_or_else(|| "not a DeepSeek official API base URL".to_string())?;
            let client = crate::utils::http::create_client(15);
            let snap =
                crate::commands::codex::query_deepseek_balance_snapshot(&client, &url, &api_key)
                    .await?;
            Ok(cockpit_core::core_hooks::DeepSeekBalanceInfo {
                is_available: snap.is_available,
                currency: snap.currency,
                total_balance: snap.total_balance,
                granted_balance: snap.granted_balance,
                topped_up_balance: snap.topped_up_balance,
            })
        })
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn cockpit_resume_antigravity_desktop(
        thread: *const std::ffi::c_char,
        title: *const std::ffi::c_char,
        message: *const std::ffi::c_char,
        prefer_retry: bool,
        context: *const std::ffi::c_void,
        eligible: extern "C" fn(*const std::ffi::c_void) -> bool,
    ) -> i32;

    fn cockpit_resume_codex_desktop(
        pid: i32,
        thread: *const std::ffi::c_char,
        prompt: *const std::ffi::c_char,
        previous_draft: *const std::ffi::c_char,
        context: *const std::ffi::c_void,
        still_eligible: extern "C" fn(*const std::ffi::c_void) -> bool,
    ) -> i32;
}

#[cfg(target_os = "macos")]
pub fn register_macos_desktop_resume_hooks() {
    cockpit_core::core_hooks::register_antigravity_desktop_resume_fn(
        cockpit_resume_antigravity_desktop,
    );
    cockpit_core::core_hooks::register_codex_desktop_resume_fn(cockpit_resume_codex_desktop);
}
