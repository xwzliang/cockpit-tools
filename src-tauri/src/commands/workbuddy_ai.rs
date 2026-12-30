use tauri::{AppHandle, Emitter};

use crate::models::workbuddy::{WorkbuddyAccount, WorkbuddyOAuthStartResponse};
use crate::modules::{
    codebuddy_cn_oauth::{CheckinResponse, CheckinStatusResponse},
    logger, workbuddy_ai_account, workbuddy_ai_oauth,
};

async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| format!("WorkBuddy AI blocking task failed: {error}"))?
}

async fn refresh_quota_best_effort(account: WorkbuddyAccount) -> WorkbuddyAccount {
    let Some(session) = account.auth_raw.clone() else {
        return account;
    };
    let usage = workbuddy_ai_oauth::credit_usage(&session).await;
    if let Err(ref error) = usage {
        logger::log_warn(&format!(
            "[WorkBuddy AI] Quota query failed: account_id={}, error={}",
            account.id, error
        ));
    }
    let id = account.id.clone();
    let token = account.access_token.clone();
    blocking(move || workbuddy_ai_account::update_quota(&id, &token, usage))
        .await
        .unwrap_or(account)
}

#[tauri::command]
pub async fn list_workbuddy_ai_accounts() -> Result<Vec<WorkbuddyAccount>, String> {
    blocking(workbuddy_ai_account::list).await
}

#[tauri::command]
pub async fn delete_workbuddy_ai_accounts(account_ids: Vec<String>) -> Result<(), String> {
    blocking(move || workbuddy_ai_account::delete(account_ids)).await
}

#[tauri::command]
pub async fn import_workbuddy_ai_from_json(
    json_content: String,
) -> Result<Vec<WorkbuddyAccount>, String> {
    blocking(move || workbuddy_ai_account::import_json(&json_content)).await
}

#[tauri::command]
pub async fn import_workbuddy_ai_from_local(app: AppHandle) -> Result<Vec<WorkbuddyAccount>, String> {
    let account = blocking(workbuddy_ai_account::import_local).await?;
    let updated = refresh_quota_best_effort(account).await;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(vec![updated])
}

#[tauri::command]
pub async fn export_workbuddy_ai_accounts(account_ids: Vec<String>) -> Result<String, String> {
    blocking(move || workbuddy_ai_account::export_accounts(&account_ids)).await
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
    let account = blocking(move || workbuddy_ai_account::store_session(session)).await?;
    let updated = refresh_quota_best_effort(account).await;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(updated)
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
    let account = blocking(move || workbuddy_ai_account::store_session(session)).await?;
    let updated = refresh_quota_best_effort(account).await;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(updated)
}

#[tauri::command]
pub async fn refresh_workbuddy_ai_token(
    app: AppHandle,
    account_id: String,
) -> Result<WorkbuddyAccount, String> {
    let id = account_id.clone();
    let _guard = workbuddy_ai_account::RefreshGuard::acquire(&account_id)?;
    let previous = blocking(move || workbuddy_ai_account::load(&id)).await?;
    let session = previous
        .auth_raw
        .as_ref()
        .ok_or("WORKBUDDY_AI_MISSING_SESSION")?
        .clone();
    let saved = match workbuddy_ai_oauth::renew_auth(&session).await {
        Ok(renewed) => {
            let prev_clone = previous.clone();
            blocking(move || workbuddy_ai_account::store_refreshed_session(&prev_clone, renewed))
                .await?
        }
        Err(error) => {
            logger::log_warn(&format!(
                "[WorkBuddy AI] Token renewal failed for {} (continuing with quota check): {}",
                previous.id, error
            ));
            previous
        }
    };
    let updated = refresh_quota_best_effort(saved).await;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(updated)
}

#[tauri::command]
pub async fn refresh_all_workbuddy_ai_tokens(app: AppHandle) -> Result<i32, String> {
    let accounts = blocking(workbuddy_ai_account::list).await?;
    let mut success = 0i32;
    for account in accounts {
        match refresh_workbuddy_ai_token(app.clone(), account.id.clone()).await {
            Ok(updated) if updated.quota_query_last_error.is_none() => success += 1,
            Ok(updated) => logger::log_warn(&format!(
                "[WorkBuddy AI] Quota refresh failed for {}: {:?}",
                account.id, updated.quota_query_last_error
            )),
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
pub async fn update_workbuddy_ai_account_tags(
    account_id: String,
    tags: Vec<String>,
) -> Result<WorkbuddyAccount, String> {
    blocking(move || workbuddy_ai_account::update_tags(&account_id, tags)).await
}

#[tauri::command]
pub async fn switch_workbuddy_ai_account(app: AppHandle, account_id: String) -> Result<(), String> {
    let id_for_sync = account_id.clone();
    let result = blocking(move || workbuddy_ai_account::switch(&account_id)).await;
    if let Err(err) = &result {
        logger::log_warn(&format!("[WorkBuddy AI] Switch failed: {err}"));
        if err.starts_with("APP_PATH_NOT_FOUND:") {
            let _ = app.emit(
                "app:path_missing",
                serde_json::json!({ "app": "workbuddy_ai", "retry": { "kind": "default" } }),
            );
        }
    } else if let Ok(account) = blocking(move || workbuddy_ai_account::load(&id_for_sync)).await {
        if let Some(ssh_result) =
            crate::modules::ssh_server::sync_selected_server_after_workbuddy_ai_switch(&account).await
        {
            let _ = app.emit("workbuddy_ai:ssh-sync-result", &ssh_result);
        }
    }
    let _ = crate::modules::tray::update_tray_menu(&app);
    result
}

#[tauri::command]
pub async fn get_checkin_status_workbuddy_ai(
    account_id: String,
) -> Result<CheckinStatusResponse, String> {
    let session = blocking(move || {
        let account = workbuddy_ai_account::load(&account_id)?;
        workbuddy_ai_account::load_session(&account)
    })
    .await?;
    workbuddy_ai_oauth::get_checkin_status(&session).await
}

#[tauri::command]
pub async fn checkin_workbuddy_ai(
    app: AppHandle,
    account_id: String,
) -> Result<CheckinResponse, String> {
    let id = account_id.clone();
    let (account, session) = blocking(move || {
        let account = workbuddy_ai_account::load(&id)?;
        let session = workbuddy_ai_account::load_session(&account)?;
        Ok::<_, String>((account, session))
    })
    .await?;
    let response = workbuddy_ai_oauth::perform_checkin(&session).await?;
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
        let id = account_id.clone();
        let _ = blocking(move || {
            workbuddy_ai_account::update_checkin_info(&id, Some(now), streak, reward)
        })
        .await;
        if let Ok(usage) = workbuddy_ai_oauth::credit_usage(&session).await {
            let id = account_id.clone();
            let token = session
                .pointer("/auth/accessToken")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&account.access_token)
                .to_string();
            let _ =
                blocking(move || workbuddy_ai_account::update_quota(&id, &token, Ok(usage))).await;
        }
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

#[tauri::command]
pub fn get_workbuddy_ai_auto_checkin_config(
) -> Result<crate::modules::workbuddy_auto_checkin::WorkbuddyAutoCheckinConfig, String> {
    crate::modules::workbuddy_ai_auto_checkin::get_config_checked()
}

#[tauri::command]
pub fn migrate_workbuddy_ai_auto_checkin_config(
    legacy_config: crate::modules::workbuddy_auto_checkin::WorkbuddyAutoCheckinConfig,
) -> Result<crate::modules::workbuddy_auto_checkin::WorkbuddyAutoCheckinConfig, String> {
    crate::modules::workbuddy_ai_auto_checkin::migrate_config_if_missing(&legacy_config)
}

#[tauri::command]
pub fn save_workbuddy_ai_auto_checkin_config(
    config: crate::modules::workbuddy_auto_checkin::WorkbuddyAutoCheckinConfig,
) -> Result<(), String> {
    crate::modules::workbuddy_ai_auto_checkin::save_config(&config)
}

#[tauri::command]
pub fn get_workbuddy_ai_auto_checkin_logs(
) -> Result<Vec<crate::modules::workbuddy_auto_checkin::WorkbuddyAutoCheckinLogRecord>, String> {
    crate::modules::workbuddy_ai_auto_checkin::get_logs_checked()
}

#[tauri::command]
pub fn clear_workbuddy_ai_auto_checkin_logs() -> Result<(), String> {
    crate::modules::workbuddy_ai_auto_checkin::save_logs(&[])
}

#[tauri::command]
pub async fn run_workbuddy_ai_auto_checkin_now(
    force: Option<bool>,
) -> Result<String, String> {
    crate::modules::workbuddy_ai_auto_checkin::run_workbuddy_ai_auto_checkin_cycle_if_needed(
        force.unwrap_or(false),
    )
    .await
}
