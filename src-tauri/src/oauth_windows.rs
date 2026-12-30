use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};
use url::Url;

use crate::modules::{codex_oauth, logger, zcode_oauth};

pub const CODEX_OAUTH_WINDOW_LABEL: &str = "codex-oauth-login";
pub const ZCODE_OAUTH_WINDOW_LABEL: &str = "zcode-oauth-login";

pub fn open_codex_incognito_oauth_window(app: &AppHandle, auth_url: &str) -> Result<(), String> {
    let (parsed, callback_port, login_id) =
        codex_oauth::prepare_incognito_oauth_window(auth_url)?;

    if let Some(window) = app.get_webview_window(CODEX_OAUTH_WINDOW_LABEL) {
        window
            .destroy()
            .map_err(|error| format!("重置 Codex OAuth 无痕窗口失败: {}", error))?;
    }

    WebviewWindowBuilder::new(app, CODEX_OAUTH_WINDOW_LABEL, WebviewUrl::External(parsed))
        .title("Codex OAuth")
        .inner_size(920.0, 720.0)
        .min_inner_size(640.0, 560.0)
        .center()
        .incognito(true)
        .on_navigation(move |url: &Url| {
            if codex_oauth::is_callback_navigation(url, callback_port) {
                logger::log_info("Codex OAuth 无痕窗口正在访问本地回调地址");
                return true;
            }
            let allowed = matches!(url.scheme(), "https" | "about");
            if !allowed {
                logger::log_warn(&format!(
                    "Codex OAuth 无痕窗口已阻止非 HTTPS 导航: scheme={}",
                    url.scheme()
                ));
            }
            allowed
        })
        .build()
        .map_err(|error| format!("创建 Codex OAuth 无痕窗口失败: {}", error))?;

    logger::log_info(&format!(
        "Codex OAuth 无痕窗口已打开: login_id={}, port={}",
        login_id, callback_port
    ));
    Ok(())
}

pub fn close_codex_oauth_window(app: &AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(CODEX_OAUTH_WINDOW_LABEL) {
        window
            .destroy()
            .map_err(|error| format!("关闭 Codex OAuth 无痕窗口失败: {}", error))?;
    }
    Ok(())
}

pub fn open_zcode_oauth_window(
    app: &AppHandle,
    auth_url: &str,
    incognito: bool,
) -> Result<(), String> {
    let (parsed, provider) = zcode_oauth::prepare_oauth_window(auth_url)?;

    if let Some(window) = app.get_webview_window(ZCODE_OAUTH_WINDOW_LABEL) {
        window
            .destroy()
            .map_err(|error| format!("重置 ZCode OAuth 授权窗口失败: {}", error))?;
    }

    let callback_app = app.clone();
    WebviewWindowBuilder::new(app, ZCODE_OAUTH_WINDOW_LABEL, WebviewUrl::External(parsed))
        .title("ZCode OAuth")
        .inner_size(920.0, 720.0)
        .min_inner_size(640.0, 560.0)
        .center()
        .incognito(incognito)
        .on_navigation(move |url: &Url| {
            if zcode_oauth::is_zcode_callback_url(url) {
                let callback_url = url.to_string();
                let app = callback_app.clone();
                logger::log_info("[ZCode OAuth] 内置授权窗口已拦截 zcode:// 回调");
                cockpit_core::runtime::spawn(async move {
                    zcode_oauth::handle_deep_link(&callback_url).await;
                    if let Some(window) = app.get_webview_window(ZCODE_OAUTH_WINDOW_LABEL) {
                        let _ = window.close();
                    }
                });
                return false;
            }

            let allowed = matches!(url.scheme(), "https" | "about");
            if !allowed {
                logger::log_warn(&format!(
                    "[ZCode OAuth] 已阻止授权窗口导航到非 HTTPS 地址: scheme={}",
                    url.scheme()
                ));
            }
            allowed
        })
        .build()
        .map_err(|error| format!("创建 ZCode OAuth 授权窗口失败: {}", error))?;

    logger::log_info(&format!(
        "[ZCode OAuth] 已打开内置授权窗口: provider={}, incognito={}",
        provider, incognito
    ));

    Ok(())
}

pub fn close_zcode_oauth_window(app: &AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(ZCODE_OAUTH_WINDOW_LABEL) {
        window
            .close()
            .map_err(|error| format!("关闭 ZCode OAuth 授权窗口失败: {}", error))?;
    }
    Ok(())
}
