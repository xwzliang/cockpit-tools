use tauri::{AppHandle, Emitter};

use crate::models::workbuddy::{WorkbuddyAccount, WorkbuddyOAuthStartResponse};
use crate::modules::{
    codebuddy_cn_oauth::{CheckinResponse, CheckinStatusResponse},
    logger, workbuddy_ai_account, workbuddy_ai_oauth,
};

#[tauri::command]
pub fn list_workbuddy_ai_accounts() -> Result<Vec<WorkbuddyAccount>, String> {
    workbuddy_ai_account::list()
}

#[tauri::command]
pub fn delete_workbuddy_ai_accounts(account_ids: Vec<String>) -> Result<(), String> {
    workbuddy_ai_account::delete(account_ids)
}

#[tauri::command]
pub fn import_workbuddy_ai_from_json(json_content: String) -> Result<Vec<WorkbuddyAccount>, String> {
    workbuddy_ai_account::import_json(&json_content)
}

#[tauri::command]
pub async fn import_workbuddy_ai_from_local(app: AppHandle) -> Result<Vec<WorkbuddyAccount>, String> {
    let account = workbuddy_ai_account::import_local()?;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(vec![account])
}

#[tauri::command]
pub fn export_workbuddy_ai_accounts(account_ids: Vec<String>) -> Result<String, String> {
    workbuddy_ai_account::export_accounts(&account_ids)
}

#[tauri::command]
pub async fn workbuddy_ai_oauth_login_start() -> Result<WorkbuddyOAuthStartResponse, String> {
    workbuddy_ai_oauth::start().await
}

#[tauri::command]
pub async fn workbuddy_ai_oauth_login_complete(
    app: AppHandle,
    login_id: String,
) -> Result<WorkbuddyAccount, String> {
    let session = workbuddy_ai_oauth::complete(&login_id).await?;
    let account = workbuddy_ai_account::store_session(session)?;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(account)
}

#[tauri::command]
pub fn workbuddy_ai_oauth_login_cancel(login_id: Option<String>) -> Result<(), String> {
    workbuddy_ai_oauth::cancel(login_id.as_deref())
}

#[tauri::command]
pub async fn add_workbuddy_ai_account_with_token(
    app: AppHandle,
    access_token: String,
) -> Result<WorkbuddyAccount, String> {
    let session = workbuddy_ai_oauth::session_from_access_token(&access_token).await?;
    let account = workbuddy_ai_account::store_session(session)?;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(account)
}

#[tauri::command]
pub async fn refresh_workbuddy_ai_token(
    app: AppHandle,
    account_id: String,
) -> Result<WorkbuddyAccount, String> {
    let _guard = workbuddy_ai_account::RefreshGuard::acquire(&account_id)?;
    let previous = workbuddy_ai_account::load(&account_id)?;
    let session = previous
        .auth_raw
        .as_ref()
        .ok_or("WORKBUDDY_AI_MISSING_SESSION")?;
    let renewed = workbuddy_ai_oauth::renew_auth(session).await?;
    let saved = workbuddy_ai_account::store_refreshed_session(&previous, renewed)?;
    let usage = workbuddy_ai_oauth::credit_usage(
        saved
            .auth_raw
            .as_ref()
            .ok_or("WORKBUDDY_AI_MISSING_SESSION")?,
    )
    .await;
    let updated = workbuddy_ai_account::update_quota(&saved.id, &saved.access_token, usage)?;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(updated)
}

#[tauri::command]
pub async fn refresh_all_workbuddy_ai_tokens(app: AppHandle) -> Result<i32, String> {
    let accounts = workbuddy_ai_account::list()?;
    let mut success = 0i32;
    for account in accounts {
        match refresh_workbuddy_ai_token(app.clone(), account.id.clone()).await {
            Ok(_) => success += 1,
            Err(error) => logger::log_warn(&format!(
                "[WorkBuddy AI] Refresh failed for {}: {}",
                account.id, error
            )),
        }
    }
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(success)
}

#[tauri::command]
pub fn update_workbuddy_ai_account_tags(
    account_id: String,
    tags: Vec<String>,
) -> Result<WorkbuddyAccount, String> {
    workbuddy_ai_account::update_tags(&account_id, tags)
}

#[tauri::command]
pub async fn switch_workbuddy_ai_account(app: AppHandle, account_id: String) -> Result<(), String> {
    let result = workbuddy_ai_account::switch(&account_id);
    if let Err(err) = &result {
        if err.starts_with("APP_PATH_NOT_FOUND:") {
            let _ = app.emit(
                "app:path_missing",
                serde_json::json!({ "app": "workbuddy_ai", "retry": { "kind": "default" } }),
            );
        }
    }
    let _ = crate::modules::tray::update_tray_menu(&app);
    result
}

#[tauri::command]
pub async fn get_checkin_status_workbuddy_ai(
    account_id: String,
) -> Result<CheckinStatusResponse, String> {
    let account = workbuddy_ai_account::load(&account_id)?;
    let session = account
        .auth_raw
        .as_ref()
        .ok_or("WORKBUDDY_AI_MISSING_SESSION")?;
    workbuddy_ai_oauth::get_checkin_status(session).await
}

#[tauri::command]
pub async fn checkin_workbuddy_ai(
    app: AppHandle,
    account_id: String,
) -> Result<CheckinResponse, String> {
    let account = workbuddy_ai_account::load(&account_id)?;
    let session = account
        .auth_raw
        .as_ref()
        .ok_or("WORKBUDDY_AI_MISSING_SESSION")?;
    let response = workbuddy_ai_oauth::perform_checkin(session).await?;
    if response.success {
        let now = chrono::Utc::now().timestamp();
        let streak = response
            .streak_days
            .and_then(|v| i32::try_from(v).ok())
            .or(account.checkin_streak);
        let reward = response.reward.clone().or_else(|| {
            response
                .credit
                .map(|credit| serde_json::json!({ "credit": credit }))
        });
        let _ = workbuddy_ai_account::update_checkin_info(&account_id, Some(now), streak, reward);
        let _ = crate::modules::tray::update_tray_menu(&app);
        let _ = app.emit(
            "workbuddy_ai:checkin_completed",
            serde_json::json!({
                "accountId": account_id,
                "success": true,
                "credit": response.credit,
                "streakDays": response.streak_days,
            }),
        );
    }
    Ok(response)
}
