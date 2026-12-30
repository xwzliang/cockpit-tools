//! Canonical registry mapping all 186 `UserConfig` fields 1:1 to typed
//! `cockpit config` dot-keys (with original `snake_case` accepted as aliases).

use cockpit_core::modules::config::{self, UserConfig};
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigKind {
    Bool,
    I32,
    U16,
    F64,
    String,
    OptString,
    OptI32,
    StringList,
    CloseBehavior,
    MinimizeBehavior,
    TrayIconStyle,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ConfigSpec {
    pub key: &'static str,
    pub field: &'static str,
    pub section: &'static str,
    pub kind: ConfigKind,
    pub secret: bool,
}

pub const USER_CONFIG_SPECS: &[ConfigSpec] = &[
    ConfigSpec { key: "network.ws.enabled", field: "ws_enabled", section: "network", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "network.ws.port", field: "ws_port", section: "network", kind: ConfigKind::U16, secret: false },
    ConfigSpec { key: "network.report.enabled", field: "report_enabled", section: "network", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "network.report.port", field: "report_port", section: "network", kind: ConfigKind::U16, secret: false },
    ConfigSpec { key: "network.report.token", field: "report_token", section: "network", kind: ConfigKind::String, secret: true },
    ConfigSpec { key: "network.proxy.enabled", field: "global_proxy_enabled", section: "network", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "network.proxy.url", field: "global_proxy_url", section: "network", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "network.proxy.no_proxy", field: "global_proxy_no_proxy", section: "network", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "diagnostics.error_reporting.enabled", field: "diagnostics_error_reporting_enabled", section: "diagnostics", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "diagnostics.error_reporting.debug", field: "diagnostics_error_reporting_debug", section: "diagnostics", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "general.language", field: "language", section: "general", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "general.default_terminal", field: "default_terminal", section: "general", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "ui.theme", field: "theme", section: "ui", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "ui.theme_color", field: "theme_color", section: "ui", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "network.external_enabled", field: "external_network_enabled", section: "network", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "webdav.allowed_domains", field: "webdav_allowed_domains", section: "webdav", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "ui.reduced_motion", field: "reduced_motion_enabled", section: "ui", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "ui.scale", field: "ui_scale", section: "ui", kind: ConfigKind::F64, secret: false },
    ConfigSpec { key: "refresh.antigravity", field: "auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.codex", field: "codex_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "codex.sync_wsl", field: "codex_sync_wsl", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.app_ui_injection", field: "codex_app_ui_injection_enabled", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.wsl_config_dir", field: "codex_wsl_config_dir", section: "codex", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "refresh.zed", field: "zed_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.github_copilot", field: "ghcp_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.windsurf", field: "windsurf_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.kiro", field: "kiro_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.cursor", field: "cursor_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.grok", field: "grok_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "grok.sync_official_auth_on_switch", field: "grok_sync_official_auth_on_switch", section: "grok", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "grok.opencode.sync_on_switch", field: "grok_opencode_sync_on_switch", section: "grok", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "grok.opencode.auth_overwrite_on_switch", field: "grok_opencode_auth_overwrite_on_switch", section: "grok", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "refresh.claude", field: "claude_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.codebuddy", field: "codebuddy_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.codebuddy_cn", field: "codebuddy_cn_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.workbuddy", field: "workbuddy_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.workbuddy_ai", field: "workbuddy_ai_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.qoder", field: "qoder_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.zcode", field: "zcode_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.trae", field: "trae_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.trae_solo", field: "trae_solo_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.trae_cn", field: "trae_cn_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "refresh.trae_solo_cn", field: "trae_solo_cn_auto_refresh_minutes", section: "refresh", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "window.close_behavior", field: "close_behavior", section: "window", kind: ConfigKind::CloseBehavior, secret: false },
    ConfigSpec { key: "window.minimize_behavior", field: "minimize_behavior", section: "window", kind: ConfigKind::MinimizeBehavior, secret: false },
    ConfigSpec { key: "window.hide_dock_icon", field: "hide_dock_icon", section: "window", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "tray.icon_style", field: "tray_icon_style", section: "tray", kind: ConfigKind::TrayIconStyle, secret: false },
    ConfigSpec { key: "menu_bar.quota_enabled", field: "menu_bar_quota_enabled", section: "menu_bar", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "menu_bar.show_account_prefix", field: "menu_bar_show_account_prefix", section: "menu_bar", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "menu_bar.quota_platform", field: "menu_bar_quota_platform", section: "menu_bar", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "floating_card.show_on_startup", field: "floating_card_show_on_startup", section: "floating_card", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "window.startup_minimized", field: "startup_minimized", section: "window", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "window.startup_minimized_migrated", field: "startup_minimized_default_off_migrated", section: "window", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "window.remember_state", field: "remember_main_window_state", section: "window", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "ui.startup_page", field: "startup_page", section: "ui", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "floating_card.always_on_top", field: "floating_card_always_on_top", section: "floating_card", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "lifecycle.auto_launch", field: "app_auto_launch_enabled", section: "lifecycle", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "services.token_keeper", field: "token_keeper_enabled", section: "services", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "services.auto_import_local", field: "auto_import_from_local_enabled", section: "services", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "antigravity.startup_wakeup.enabled", field: "antigravity_startup_wakeup_enabled", section: "antigravity", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "antigravity.startup_wakeup.delay_seconds", field: "antigravity_startup_wakeup_delay_seconds", section: "antigravity", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "codex.startup_wakeup.enabled", field: "codex_startup_wakeup_enabled", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.startup_wakeup.delay_seconds", field: "codex_startup_wakeup_delay_seconds", section: "codex", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "floating_card.confirm_on_close", field: "floating_card_confirm_on_close", section: "floating_card", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "backup.enabled", field: "auto_backup_enabled", section: "backup", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "backup.include_accounts", field: "auto_backup_include_accounts", section: "backup", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "backup.include_config", field: "auto_backup_include_config", section: "backup", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "backup.retention_days", field: "auto_backup_retention_days", section: "backup", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "backup.retention_days_migrated", field: "auto_backup_retention_days_migrated", section: "backup", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "backup.last_backup_at", field: "auto_backup_last_backup_at", section: "backup", kind: ConfigKind::OptString, secret: false },
    ConfigSpec { key: "backup.directory", field: "backup_directory", section: "backup", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "webdav.enabled", field: "webdav_sync_enabled", section: "webdav", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "webdav.url", field: "webdav_sync_url", section: "webdav", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "webdav.username", field: "webdav_sync_username", section: "webdav", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "webdav.password", field: "webdav_sync_password", section: "webdav", kind: ConfigKind::String, secret: true },
    ConfigSpec { key: "webdav.remote_dir", field: "webdav_sync_remote_dir", section: "webdav", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "webdav.retention_days", field: "webdav_sync_retention_days", section: "webdav", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "webdav.last_upload_at", field: "webdav_sync_last_upload_at", section: "webdav", kind: ConfigKind::OptString, secret: false },
    ConfigSpec { key: "webdav.last_upload_file_name", field: "webdav_sync_last_upload_file_name", section: "webdav", kind: ConfigKind::OptString, secret: false },
    ConfigSpec { key: "webdav.last_download_at", field: "webdav_sync_last_download_at", section: "webdav", kind: ConfigKind::OptString, secret: false },
    ConfigSpec { key: "webdav.last_download_file_name", field: "webdav_sync_last_download_file_name", section: "webdav", kind: ConfigKind::OptString, secret: false },
    ConfigSpec { key: "floating_card.position_x", field: "floating_card_position_x", section: "floating_card", kind: ConfigKind::OptI32, secret: false },
    ConfigSpec { key: "floating_card.position_y", field: "floating_card_position_y", section: "floating_card", kind: ConfigKind::OptI32, secret: false },
    ConfigSpec { key: "paths.opencode", field: "opencode_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.antigravity", field: "antigravity_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.codex", field: "codex_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "codex.oauth_app_version", field: "codex_oauth_app_version", section: "codex", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.grok_cli", field: "grok_cli_path", section: "paths", kind: ConfigKind::OptString, secret: false },
    ConfigSpec { key: "paths.claude", field: "claude_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.claude.scan_roots", field: "claude_app_scan_roots", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.codex_specified", field: "codex_specified_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.zed", field: "zed_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.vscode", field: "vscode_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.windsurf", field: "windsurf_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.kiro", field: "kiro_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.cursor", field: "cursor_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.codebuddy", field: "codebuddy_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "codebuddy.share_sessions_on_switch", field: "codebuddy_share_sessions_on_switch", section: "codebuddy", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "paths.codebuddy_cn", field: "codebuddy_cn_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "codebuddy_cn.share_sessions_on_switch", field: "codebuddy_cn_share_sessions_on_switch", section: "codebuddy_cn", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "paths.qoder", field: "qoder_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.zcode", field: "zcode_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.trae", field: "trae_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.trae_solo", field: "trae_solo_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.trae_cn", field: "trae_cn_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.trae_solo_cn", field: "trae_solo_cn_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "trae.share_sessions_on_switch", field: "trae_share_sessions_on_switch", section: "trae", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "trae_solo.share_sessions_on_switch", field: "trae_solo_share_sessions_on_switch", section: "trae_solo", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "trae_cn.share_sessions_on_switch", field: "trae_cn_share_sessions_on_switch", section: "trae_cn", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "trae_solo_cn.share_sessions_on_switch", field: "trae_solo_cn_share_sessions_on_switch", section: "trae_solo_cn", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "paths.trae.scan_roots", field: "trae_app_scan_roots", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.trae_solo.scan_roots", field: "trae_solo_app_scan_roots", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.trae_cn.scan_roots", field: "trae_cn_app_scan_roots", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.trae_solo_cn.scan_roots", field: "trae_solo_cn_app_scan_roots", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "paths.workbuddy", field: "workbuddy_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "workbuddy.share_sessions_on_switch", field: "workbuddy_share_sessions_on_switch", section: "workbuddy", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "paths.workbuddy_ai", field: "workbuddy_ai_app_path", section: "paths", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "workbuddy_ai.share_sessions_on_switch", field: "workbuddy_ai_share_sessions_on_switch", section: "workbuddy_ai", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.opencode.sync_on_switch", field: "opencode_sync_on_switch", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.opencode.auth_overwrite_on_switch", field: "opencode_auth_overwrite_on_switch", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "github_copilot.opencode.sync_on_switch", field: "ghcp_opencode_sync_on_switch", section: "github_copilot", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "github_copilot.opencode.auth_overwrite_on_switch", field: "ghcp_opencode_auth_overwrite_on_switch", section: "github_copilot", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "github_copilot.launch_on_switch", field: "ghcp_launch_on_switch", section: "github_copilot", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.openclaw.auth_overwrite_on_switch", field: "openclaw_auth_overwrite_on_switch", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.hermes.auth_overwrite_on_switch", field: "hermes_auth_overwrite_on_switch", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.launch_on_switch", field: "codex_launch_on_switch", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.auto_restore_takeover_on_launch", field: "codex_auto_restore_takeover_on_launch", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "antigravity.launch_on_switch", field: "antigravity_launch_on_switch", section: "antigravity", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.restart_specified_app_on_switch", field: "codex_restart_specified_app_on_switch", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.local_access_entry_visible", field: "codex_local_access_entry_visible", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.hide_relay_quota", field: "codex_hide_relay_quota", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "ui.top_right_ad_visible", field: "top_right_ad_visible", section: "ui", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "antigravity.dual_switch_no_restart", field: "antigravity_dual_switch_no_restart_enabled", section: "antigravity", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "auto_switch.antigravity.enabled", field: "auto_switch_enabled", section: "auto_switch", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "auto_switch.antigravity.threshold", field: "auto_switch_threshold", section: "auto_switch", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "auto_switch.antigravity.credits_enabled", field: "auto_switch_credits_enabled", section: "auto_switch", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "auto_switch.antigravity.credits_threshold", field: "auto_switch_credits_threshold", section: "auto_switch", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "auto_switch.antigravity.scope_mode", field: "auto_switch_scope_mode", section: "auto_switch", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "auto_switch.antigravity.selected_group_ids", field: "auto_switch_selected_group_ids", section: "auto_switch", kind: ConfigKind::StringList, secret: false },
    ConfigSpec { key: "auto_switch.antigravity.account_scope_mode", field: "auto_switch_account_scope_mode", section: "auto_switch", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "auto_switch.antigravity.selected_account_ids", field: "auto_switch_selected_account_ids", section: "auto_switch", kind: ConfigKind::StringList, secret: false },
    ConfigSpec { key: "auto_switch.codex.enabled", field: "codex_auto_switch_enabled", section: "auto_switch", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "auto_switch.codex.primary_threshold", field: "codex_auto_switch_primary_threshold", section: "auto_switch", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "auto_switch.codex.secondary_threshold", field: "codex_auto_switch_secondary_threshold", section: "auto_switch", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "auto_switch.codex.account_scope_mode", field: "codex_auto_switch_account_scope_mode", section: "auto_switch", kind: ConfigKind::String, secret: false },
    ConfigSpec { key: "auto_switch.codex.selected_account_ids", field: "codex_auto_switch_selected_account_ids", section: "auto_switch", kind: ConfigKind::StringList, secret: false },
    ConfigSpec { key: "auto_resume.codex.enabled", field: "codex_auto_resume_interrupted_tasks_enabled", section: "auto_resume", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "auto_resume.codex.sync_ssh", field: "codex_auto_resume_sync_ssh", section: "auto_resume", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "auto_resume.codex.retry_forever", field: "codex_auto_resume_retry_forever", section: "auto_resume", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "auto_resume.antigravity.enabled", field: "antigravity_auto_resume_interrupted_tasks_enabled", section: "auto_resume", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "auto_resume.antigravity.sync_ssh", field: "antigravity_auto_resume_sync_ssh", section: "auto_resume", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "codex.auto_apply_reset_before_expiration", field: "codex_auto_apply_reset_before_expiration_enabled", section: "codex", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.antigravity.enabled", field: "quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.antigravity.threshold", field: "quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.codex.enabled", field: "codex_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.codex.threshold", field: "codex_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.zed.enabled", field: "zed_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.zed.threshold", field: "zed_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.codex.primary_threshold", field: "codex_quota_alert_primary_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.codex.secondary_threshold", field: "codex_quota_alert_secondary_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.github_copilot.enabled", field: "ghcp_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.github_copilot.threshold", field: "ghcp_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.windsurf.enabled", field: "windsurf_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.windsurf.threshold", field: "windsurf_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.kiro.enabled", field: "kiro_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.kiro.threshold", field: "kiro_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.cursor.enabled", field: "cursor_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.cursor.threshold", field: "cursor_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.grok.enabled", field: "grok_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.grok.threshold", field: "grok_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.claude.enabled", field: "claude_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.claude.threshold", field: "claude_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "claude.quota_display_remaining", field: "claude_quota_display_remaining", section: "claude", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.codebuddy.enabled", field: "codebuddy_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.codebuddy.threshold", field: "codebuddy_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.codebuddy_cn.enabled", field: "codebuddy_cn_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.codebuddy_cn.threshold", field: "codebuddy_cn_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.qoder.enabled", field: "qoder_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.qoder.threshold", field: "qoder_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.trae.enabled", field: "trae_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.trae.threshold", field: "trae_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.trae_solo.enabled", field: "trae_solo_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.trae_solo.threshold", field: "trae_solo_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.trae_cn.enabled", field: "trae_cn_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.trae_cn.threshold", field: "trae_cn_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.trae_solo_cn.enabled", field: "trae_solo_cn_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.trae_solo_cn.threshold", field: "trae_solo_cn_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.workbuddy.enabled", field: "workbuddy_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.workbuddy.threshold", field: "workbuddy_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
    ConfigSpec { key: "alert.workbuddy_ai.enabled", field: "workbuddy_ai_quota_alert_enabled", section: "alert", kind: ConfigKind::Bool, secret: false },
    ConfigSpec { key: "alert.workbuddy_ai.threshold", field: "workbuddy_ai_quota_alert_threshold", section: "alert", kind: ConfigKind::I32, secret: false },
];

pub fn lookup(raw_key: &str) -> Option<&'static ConfigSpec> {
    let trimmed = raw_key.trim();
    USER_CONFIG_SPECS
        .iter()
        .find(|spec| spec.key.eq_ignore_ascii_case(trimmed) || spec.field.eq_ignore_ascii_case(trimmed))
}

pub fn parse_value(spec: &ConfigSpec, raw: &str) -> Result<Value, String> {
    let s = raw.trim();
    match spec.kind {
        ConfigKind::Bool => match s.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(Value::Bool(true)),
            "false" | "0" | "no" | "off" => Ok(Value::Bool(false)),
            _ => Err(format!("Expected boolean for `{}` (true|false|on|off|1|0), got `{raw}`", spec.key)),
        },
        ConfigKind::I32 => {
            let v: i32 = s.parse().map_err(|_| format!("Expected integer for `{}`, got `{raw}`", spec.key))?;
            Ok(json!(v))
        }
        ConfigKind::U16 => {
            let v: u16 = s.parse().map_err(|_| format!("Expected port/u16 (0..=65535) for `{}`, got `{raw}`", spec.key))?;
            Ok(json!(v))
        }
        ConfigKind::F64 => {
            let v: f64 = s.parse().map_err(|_| format!("Expected number for `{}`, got `{raw}`", spec.key))?;
            if spec.field == "ui_scale" && !(0.3..=2.0).contains(&v) {
                return Err(format!("`ui.scale` must be between 0.3 and 2.0, got {v}"));
            }
            Ok(json!(v))
        }
        ConfigKind::String => Ok(Value::String(raw.to_string())),
        ConfigKind::OptString => {
            if s.is_empty() || s.eq_ignore_ascii_case("null") || s.eq_ignore_ascii_case("none") {
                Ok(Value::Null)
            } else {
                Ok(Value::String(raw.to_string()))
            }
        }
        ConfigKind::OptI32 => {
            if s.is_empty() || s.eq_ignore_ascii_case("null") || s.eq_ignore_ascii_case("none") {
                Ok(Value::Null)
            } else {
                let v: i32 = s.parse().map_err(|_| format!("Expected integer or none for `{}`, got `{raw}`", spec.key))?;
                Ok(json!(v))
            }
        }
        ConfigKind::StringList => {
            if s.starts_with('[') {
                let arr: Vec<String> = serde_json::from_str(s)
                    .map_err(|e| format!("Invalid JSON string array for `{}`: {e}", spec.key))?;
                Ok(json!(arr))
            } else if s.is_empty() || s.eq_ignore_ascii_case("none") {
                Ok(json!([]))
            } else {
                let arr: Vec<String> = s
                    .split(',')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(ToString::to_string)
                    .collect();
                Ok(json!(arr))
            }
        }
        ConfigKind::CloseBehavior => {
            let lower = s.to_ascii_lowercase();
            match lower.as_str() {
                "ask" | "minimize" | "quit" => Ok(Value::String(lower)),
                _ => Err(format!("Expected ask|minimize|quit for `{}`, got `{raw}`", spec.key)),
            }
        }
        ConfigKind::MinimizeBehavior => {
            let lower = s.to_ascii_lowercase();
            match lower.as_str() {
                "dock_and_tray" | "tray_only" => Ok(Value::String(lower)),
                _ => Err(format!("Expected dock_and_tray|tray_only for `{}`, got `{raw}`", spec.key)),
            }
        }
        ConfigKind::TrayIconStyle => {
            let lower = s.to_ascii_lowercase();
            match lower.as_str() {
                "template" | "color" => Ok(Value::String(lower)),
                _ => Err(format!("Expected template|color for `{}`, got `{raw}`", spec.key)),
            }
        }
    }
}

pub fn load_config() -> Result<UserConfig, String> {
    config::load_user_config()
}

pub fn get_field(cfg: &UserConfig, spec: &ConfigSpec) -> Result<Value, String> {
    let obj = serde_json::to_value(cfg).map_err(|e| e.to_string())?;
    obj.get(spec.field)
        .cloned()
        .ok_or_else(|| format!("Field `{}` missing from UserConfig serialization", spec.field))
}

pub fn set_field(spec: &ConfigSpec, value: Value) -> Result<UserConfig, String> {
    let mut latest = config::load_user_config()?;
    let mut obj = serde_json::to_value(&latest).map_err(|e| e.to_string())?;
    obj.as_object_mut()
        .ok_or_else(|| "UserConfig did not serialize to an object".to_string())?
        .insert(spec.field.to_string(), value);
    let updated: UserConfig = serde_json::from_value(obj)
        .map_err(|e| format!("Invalid value for `{}`: {e}", spec.key))?;
    // Persist through core's cross-process StoreFileLock.
    let field = spec.field.to_string();
    let new_val = serde_json::to_value(&updated).map_err(|e| e.to_string())?[&field].clone();
    latest = config::patch_user_config(|current| {
        let mut cur_obj = serde_json::to_value(&*current).map_err(|e| e.to_string())?;
        cur_obj
            .as_object_mut()
            .ok_or_else(|| "UserConfig did not serialize to an object".to_string())?
            .insert(field, new_val);
        *current = serde_json::from_value(cur_obj).map_err(|e| e.to_string())?;
        Ok(())
    })?;
    Ok(latest)
}

pub fn default_value(spec: &ConfigSpec) -> Result<Value, String> {
    get_field(&UserConfig::default(), spec)
}

pub fn reset_field(spec: &ConfigSpec) -> Result<UserConfig, String> {
    let def = default_value(spec)?;
    set_field(spec, def)
}

pub fn reset_all() -> Result<UserConfig, String> {
    let def = UserConfig::default();
    config::save_user_config(&def)?;
    Ok(def)
}

pub fn json_schema() -> Value {
    let mut props = serde_json::Map::new();
    for spec in USER_CONFIG_SPECS {
        let ty = match spec.kind {
            ConfigKind::Bool => json!({ "type": "boolean" }),
            ConfigKind::I32 => json!({ "type": "integer" }),
            ConfigKind::U16 => json!({ "type": "integer", "minimum": 0, "maximum": 65535 }),
            ConfigKind::F64 => json!({ "type": "number" }),
            ConfigKind::String => json!({ "type": "string" }),
            ConfigKind::OptString => json!({ "type": ["string", "null"] }),
            ConfigKind::OptI32 => json!({ "type": ["integer", "null"] }),
            ConfigKind::StringList => json!({ "type": "array", "items": { "type": "string" } }),
            ConfigKind::CloseBehavior => json!({ "type": "string", "enum": ["ask", "minimize", "quit"] }),
            ConfigKind::MinimizeBehavior => json!({ "type": "string", "enum": ["dock_and_tray", "tray_only"] }),
            ConfigKind::TrayIconStyle => json!({ "type": "string", "enum": ["template", "color"] }),
        };
        let mut obj = ty.as_object().unwrap().clone();
        obj.insert("x-cockpit-key".to_string(), json!(spec.key));
        obj.insert("x-cockpit-section".to_string(), json!(spec.section));
        if spec.secret {
            obj.insert("x-cockpit-secret".to_string(), json!(true));
        }
        props.insert(spec.field.to_string(), Value::Object(obj));
    }
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Cockpit Tools UserConfig",
        "type": "object",
        "properties": props,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_covers_every_user_config_field_exactly() {
        let val = serde_json::to_value(UserConfig::default()).unwrap();
        let actual: HashSet<String> = val.as_object().unwrap().keys().cloned().collect();
        let registered: HashSet<String> = USER_CONFIG_SPECS.iter().map(|s| s.field.to_string()).collect();
        let missing: Vec<_> = actual.difference(&registered).collect();
        let extra: Vec<_> = registered.difference(&actual).collect();
        assert!(missing.is_empty(), "Missing fields in config_registry: {missing:?}");
        assert!(extra.is_empty(), "Extra fields in config_registry: {extra:?}");
        assert_eq!(USER_CONFIG_SPECS.len(), 191);
    }

    #[test]
    fn every_dot_key_and_field_resolves() {
        for spec in USER_CONFIG_SPECS {
            assert_eq!(lookup(spec.key).unwrap().field, spec.field);
            assert_eq!(lookup(spec.field).unwrap().key, spec.key);
        }
    }

    #[test]
    fn validates_ui_scale_and_enums() {
        assert!(parse_value(lookup("ui.scale").unwrap(), "2.5").is_err());
        assert!(parse_value(lookup("ui.scale").unwrap(), "1.25").is_ok());
        assert!(parse_value(lookup("window.close_behavior").unwrap(), "minimize").is_ok());
        assert!(parse_value(lookup("window.close_behavior").unwrap(), "bogus").is_err());
        assert_eq!(
            parse_value(lookup("auto_switch.antigravity.selected_account_ids").unwrap(), "a,b,c").unwrap(),
            json!(["a", "b", "c"])
        );
    }
}
