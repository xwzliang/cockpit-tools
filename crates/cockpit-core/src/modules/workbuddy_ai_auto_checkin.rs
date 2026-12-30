use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, MutexGuard, OnceLock,
};
use std::time::{Duration, Instant};

use chrono::{Local, Timelike};
use tokio::sync::Notify;

use crate::models::workbuddy::WorkbuddyAccount;
use crate::modules::workbuddy_auto_checkin::{
    parse_time_to_minutes, WorkbuddyAccountScheduleState, WorkbuddyAutoCheckinAccountDetail,
    WorkbuddyAutoCheckinConfig, WorkbuddyAutoCheckinLogRecord,
};
use crate::modules::{config, logger, workbuddy_ai_account, workbuddy_ai_oauth};

static IS_CHECKIN_RUNNING: AtomicBool = AtomicBool::new(false);
static STORAGE_LOCK: Mutex<()> = Mutex::new(());
static SCHEDULER_WAKE: OnceLock<Notify> = OnceLock::new();

const SCHEDULER_POLL_DELAY: Duration = Duration::from_secs(30);
const INITIAL_RETRY_DELAY: Duration = Duration::from_secs(5 * 60);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60 * 60);
pub const CONFIG_CHANGED_EVENT: &str = "workbuddy-ai-auto-checkin-config-changed";
pub const LOGS_CHANGED_EVENT: &str = "workbuddy-ai-auto-checkin-logs-changed";

struct CheckinGuard;
impl Drop for CheckinGuard {
    fn drop(&mut self) {
        IS_CHECKIN_RUNNING.store(false, Ordering::SeqCst);
    }
}

pub fn default_config() -> WorkbuddyAutoCheckinConfig {
    WorkbuddyAutoCheckinConfig {
        enabled: true,
        start_time: "06:00".to_string(),
        end_time: "12:00".to_string(),
        last_checked_date: None,
        account_schedules: None,
    }
}

fn get_config_file_path() -> PathBuf {
    config::get_shared_dir().join("workbuddy_ai_auto_checkin_config.json")
}

fn get_logs_file_path() -> PathBuf {
    config::get_shared_dir().join("workbuddy_ai_auto_checkin_logs.json")
}

fn scheduler_wake() -> &'static Notify {
    SCHEDULER_WAKE.get_or_init(Notify::new)
}

fn wake_scheduler() {
    scheduler_wake().notify_one();
}

fn lock_storage() -> Result<MutexGuard<'static, ()>, String> {
    STORAGE_LOCK
        .lock()
        .map_err(|_| "WorkBuddy AI 自动签到存储锁已损坏".to_string())
}

fn validate_time(value: &str) -> Option<i32> {
    if value.len() != 5 || value.as_bytes().get(2) != Some(&b':') {
        return None;
    }
    let hour = value.get(0..2)?.parse::<i32>().ok()?;
    let minute = value.get(3..5)?.parse::<i32>().ok()?;
    if (0..=23).contains(&hour) && (0..=59).contains(&minute) {
        Some(hour * 60 + minute)
    } else {
        None
    }
}

fn validate_config(cfg: &WorkbuddyAutoCheckinConfig) -> Result<(), String> {
    let start = validate_time(&cfg.start_time)
        .ok_or_else(|| format!("自动签到开始时间无效: {}", cfg.start_time))?;
    let end = validate_time(&cfg.end_time)
        .ok_or_else(|| format!("自动签到结束时间无效: {}", cfg.end_time))?;
    if start > end {
        return Err("自动签到开始时间不能晚于结束时间".to_string());
    }
    if let Some(schedules) = &cfg.account_schedules {
        for (account_id, schedule) in schedules {
            if !(0..=1439).contains(&schedule.scheduled_minute) {
                return Err(format!(
                    "账号 {} 的自动签到分钟无效: {}",
                    account_id, schedule.scheduled_minute
                ));
            }
        }
    }
    Ok(())
}

fn read_config_from_path(path: &Path) -> Result<Option<WorkbuddyAutoCheckinConfig>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let content =
        fs::read_to_string(path).map_err(|e| format!("读取 WorkBuddy AI 自动签到配置失败: {}", e))?;
    let cfg = crate::modules::atomic_write::parse_json_with_auto_restore(path, &content)
        .map_err(|e| format!("解析 WorkBuddy AI 自动签到配置失败: {}", e))?;
    validate_config(&cfg)?;
    Ok(Some(cfg))
}

fn write_config_to_path(path: &Path, cfg: &WorkbuddyAutoCheckinConfig) -> Result<(), String> {
    validate_config(cfg)?;
    let content = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("序列化 WorkBuddy AI 自动签到配置失败: {}", e))?;
    crate::modules::atomic_write::write_string_atomic(path, &content)
        .map_err(|e| format!("保存 WorkBuddy AI 自动签到配置失败: {}", e))
}

pub fn get_config_checked() -> Result<WorkbuddyAutoCheckinConfig, String> {
    let _guard = lock_storage()?;
    Ok(read_config_from_path(&get_config_file_path())?.unwrap_or_else(default_config))
}

pub fn save_config(cfg: &WorkbuddyAutoCheckinConfig) -> Result<(), String> {
    let result = save_config_without_wake(cfg);
    if result.is_ok() {
        wake_scheduler();
    }
    result
}

fn save_config_without_wake(cfg: &WorkbuddyAutoCheckinConfig) -> Result<(), String> {
    let _guard = lock_storage()?;
    write_config_to_path(&get_config_file_path(), cfg)
}

pub fn migrate_config_if_missing(
    legacy_config: &WorkbuddyAutoCheckinConfig,
) -> Result<WorkbuddyAutoCheckinConfig, String> {
    let (cfg, was_missing) = {
        let _guard = lock_storage()?;
        let path = get_config_file_path();
        validate_config(legacy_config)?;
        if let Some(existing) = read_config_from_path(&path)? {
            (existing, false)
        } else {
            write_config_to_path(&path, legacy_config)?;
            (legacy_config.clone(), true)
        }
    };
    if was_missing {
        logger::log_info("[WorkbuddyAiAutoCheckin] 已完成 WebView 旧配置的一次性迁移");
    }
    wake_scheduler();
    Ok(cfg)
}

fn read_logs_from_path(path: &Path) -> Result<Vec<WorkbuddyAutoCheckinLogRecord>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content =
        fs::read_to_string(path).map_err(|e| format!("读取 WorkBuddy AI 自动签到日志失败: {}", e))?;
    crate::modules::atomic_write::parse_json_with_auto_restore(path, &content)
        .map_err(|e| format!("解析 WorkBuddy AI 自动签到日志失败: {}", e))
}

fn write_logs_to_path(path: &Path, logs: &[WorkbuddyAutoCheckinLogRecord]) -> Result<(), String> {
    let content = serde_json::to_string_pretty(logs)
        .map_err(|e| format!("序列化 WorkBuddy AI 自动签到日志失败: {}", e))?;
    crate::modules::atomic_write::write_string_atomic(path, &content)
        .map_err(|e| format!("保存 WorkBuddy AI 自动签到日志失败: {}", e))
}

pub fn get_logs_checked() -> Result<Vec<WorkbuddyAutoCheckinLogRecord>, String> {
    let _guard = lock_storage()?;
    read_logs_from_path(&get_logs_file_path())
}

pub fn save_logs(logs: &[WorkbuddyAutoCheckinLogRecord]) -> Result<(), String> {
    let _guard = lock_storage()?;
    write_logs_to_path(&get_logs_file_path(), logs)
}

fn add_log_record(record: WorkbuddyAutoCheckinLogRecord) -> Result<(), String> {
    let _guard = lock_storage()?;
    let path = get_logs_file_path();
    let mut logs = read_logs_from_path(&path)?;
    if let Some(existing) = logs.iter_mut().find(|log| log.date == record.date) {
        let mut details: HashMap<String, WorkbuddyAutoCheckinAccountDetail> = existing
            .details
            .drain(..)
            .map(|detail| (detail.account_id.clone(), detail))
            .collect();
        for detail in record.details {
            details.insert(detail.account_id.clone(), detail);
        }
        existing.timestamp = record.timestamp;
        existing.duration_ms = existing.duration_ms.saturating_add(record.duration_ms);
        existing.details = details.into_values().collect();
        existing.total_accounts = existing.details.len();
        existing.success_count = existing
            .details
            .iter()
            .filter(|d| d.status == "success")
            .count();
        existing.already_checked_count = existing
            .details
            .iter()
            .filter(|d| d.status == "already_checked")
            .count();
        existing.failed_count = existing
            .details
            .iter()
            .filter(|d| d.status == "failed" || d.status == "inactive")
            .count();
        existing.status = if existing.total_accounts == 0 {
            "no_accounts".to_string()
        } else if existing.failed_count == 0 {
            "success".to_string()
        } else if existing.success_count > 0 || existing.already_checked_count > 0 {
            "partial".to_string()
        } else {
            "failed".to_string()
        };
    } else {
        logs.insert(0, record);
        logs.truncate(90);
    }
    write_logs_to_path(&path, &logs)
}

pub fn get_today_date_string() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

pub fn format_time_only() -> String {
    Local::now().format("%H:%M:%S").to_string()
}

pub fn ensure_account_schedules(
    cfg: &mut WorkbuddyAutoCheckinConfig,
    accounts: &[WorkbuddyAccount],
) -> bool {
    let today_str = get_today_date_string();
    let start_min = parse_time_to_minutes(&cfg.start_time);
    let mut end_min = parse_time_to_minutes(&cfg.end_time);
    if end_min < start_min {
        end_min = start_min;
    }
    let min_range = (end_min - start_min).max(0);

    let mut schedules = cfg.account_schedules.clone().unwrap_or_default();
    let mut changed = false;

    for account in accounts {
        let existing = schedules.get(&account.id);
        if let Some(sch) = existing {
            if sch.scheduled_date == today_str
                && sch.scheduled_minute >= start_min
                && sch.scheduled_minute <= end_min
            {
                continue;
            }
        }
        let random_offset = if min_range > 0 {
            (rand::random::<u32>() % (min_range as u32 + 1)) as i32
        } else {
            0
        };
        let scheduled_minute = start_min + random_offset;
        let last_checked = existing.and_then(|e| {
            if e.last_checked_date.as_deref() == Some(&today_str) {
                Some(today_str.clone())
            } else {
                None
            }
        });
        schedules.insert(
            account.id.clone(),
            WorkbuddyAccountScheduleState {
                scheduled_date: today_str.clone(),
                scheduled_minute,
                last_checked_date: last_checked,
            },
        );
        changed = true;
    }

    if changed {
        cfg.account_schedules = Some(schedules);
    }
    changed
}

fn mark_schedule_checked(
    schedules: &mut HashMap<String, WorkbuddyAccountScheduleState>,
    account_id: &str,
    today: &str,
    current_minute: i32,
) {
    let schedule =
        schedules
            .entry(account_id.to_string())
            .or_insert_with(|| WorkbuddyAccountScheduleState {
                scheduled_date: today.to_string(),
                scheduled_minute: current_minute,
                last_checked_date: None,
            });
    schedule.last_checked_date = Some(today.to_string());
}

pub async fn run_workbuddy_ai_auto_checkin_cycle_if_needed(
    force: bool,
) -> Result<String, String> {
    if IS_CHECKIN_RUNNING.swap(true, Ordering::SeqCst) {
        return Ok("already_running".to_string());
    }
    let _guard = CheckinGuard;

    let mut cfg = get_config_checked()?;
    if !cfg.enabled && !force {
        return Ok("disabled".to_string());
    }

    let accounts = workbuddy_ai_account::list().unwrap_or_default();
    if accounts.is_empty() {
        if force {
            add_log_record(WorkbuddyAutoCheckinLogRecord {
                id: format!(
                    "log_{}_{}",
                    Local::now().timestamp_millis(),
                    rand::random::<u16>()
                ),
                timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                date: get_today_date_string(),
                duration_ms: 0,
                total_accounts: 0,
                success_count: 0,
                already_checked_count: 0,
                failed_count: 0,
                status: "no_accounts".to_string(),
                details: Vec::new(),
            })?;
            crate::host_runtime::emit(LOGS_CHANGED_EVENT, &());
        }
        return Ok("no_accounts".to_string());
    }

    let schedule_changed = ensure_account_schedules(&mut cfg, &accounts);
    if schedule_changed {
        save_config_without_wake(&cfg)?;
        crate::host_runtime::emit(CONFIG_CHANGED_EVENT, &());
    }

    let today_str = get_today_date_string();
    let now = Local::now();
    let current_minute = (now.hour() * 60 + now.minute()) as i32;

    let target_accounts: Vec<&WorkbuddyAccount> = if force {
        accounts.iter().collect()
    } else {
        accounts
            .iter()
            .filter(|account| {
                let sch = cfg
                    .account_schedules
                    .as_ref()
                    .and_then(|s| s.get(&account.id));
                match sch {
                    Some(s) => {
                        if s.last_checked_date.as_deref() == Some(&today_str) {
                            return false;
                        }
                        s.scheduled_date == today_str && current_minute >= s.scheduled_minute
                    }
                    None => false,
                }
            })
            .collect()
    };

    if target_accounts.is_empty() {
        return Ok("waiting".to_string());
    }

    logger::log_info(&format!(
        "[WorkbuddyAiAutoCheckin] 开始处理后台签到，目标账号数: {}",
        target_accounts.len()
    ));

    let start_instant = Instant::now();
    let start_timestamp_str = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    let mut success_count = 0;
    let mut already_checked_count = 0;
    let mut failed_count = 0;
    let mut retry_needed = false;
    let mut details = Vec::new();
    let mut did_checkin_any = false;
    let mut new_schedules = cfg.account_schedules.clone().unwrap_or_default();
    let target_account_count = target_accounts.len();

    for account in target_accounts {
        let email_display = if !account.email.trim().is_empty() {
            account.email.clone()
        } else {
            account.id.clone()
        };
        let account_checkin_time = format_time_only();
        let session = match tokio::task::spawn_blocking({
            let acct = account.clone();
            move || workbuddy_ai_account::load_session(&acct)
        })
        .await
        {
            Ok(Ok(s)) => s,
            Ok(Err(err)) => {
                failed_count += 1;
                details.push(WorkbuddyAutoCheckinAccountDetail {
                    account_id: account.id.clone(),
                    email: email_display,
                    status: "failed".to_string(),
                    time: Some(account_checkin_time),
                    message: Some(err),
                    credit: None,
                });
                continue;
            }
            Err(err) => {
                retry_needed = true;
                failed_count += 1;
                details.push(WorkbuddyAutoCheckinAccountDetail {
                    account_id: account.id.clone(),
                    email: email_display,
                    status: "failed".to_string(),
                    time: Some(account_checkin_time),
                    message: Some(err.to_string()),
                    credit: None,
                });
                continue;
            }
        };

        match workbuddy_ai_oauth::get_checkin_status(&session).await {
            Ok(status) if status.today_checked_in => {
                already_checked_count += 1;
                details.push(WorkbuddyAutoCheckinAccountDetail {
                    account_id: account.id.clone(),
                    email: email_display,
                    status: "already_checked".to_string(),
                    time: Some(account_checkin_time),
                    message: Some("今日已完成签到".to_string()),
                    credit: Some(serde_json::json!(status.daily_credit)),
                });
                mark_schedule_checked(&mut new_schedules, &account.id, &today_str, current_minute);
            }
            Ok(status) if !status.active => {
                retry_needed = true;
                failed_count += 1;
                details.push(WorkbuddyAutoCheckinAccountDetail {
                    account_id: account.id.clone(),
                    email: email_display,
                    status: "inactive".to_string(),
                    time: Some(account_checkin_time),
                    message: Some("签到活动未开启或不适用".to_string()),
                    credit: None,
                });
            }
            Ok(_) => match workbuddy_ai_oauth::perform_checkin(&session).await {
                Ok(res) if res.success => {
                    success_count += 1;
                    did_checkin_any = true;
                    let streak = res
                        .streak_days
                        .and_then(|v| i32::try_from(v).ok())
                        .or_else(|| Some(account.checkin_streak.unwrap_or(0).saturating_add(1)));
                    let reward = res.reward.clone().or_else(|| {
                        res.credit
                            .map(|credit| serde_json::json!({ "credit": credit }))
                    });
                    let _ = workbuddy_ai_account::update_checkin_info(
                        &account.id,
                        Some(Local::now().timestamp()),
                        streak,
                        reward,
                    );
                    if let Ok(usage) = workbuddy_ai_oauth::credit_usage(&session).await {
                        let token = session
                            .pointer("/auth/accessToken")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or(&account.access_token);
                        let _ = workbuddy_ai_account::update_quota(&account.id, token, Ok(usage));
                    }
                    details.push(WorkbuddyAutoCheckinAccountDetail {
                        account_id: account.id.clone(),
                        email: email_display,
                        status: "success".to_string(),
                        time: Some(account_checkin_time),
                        message: Some("签到成功".to_string()),
                        credit: res.credit.map(|c| serde_json::json!(c)),
                    });
                    mark_schedule_checked(
                        &mut new_schedules,
                        &account.id,
                        &today_str,
                        current_minute,
                    );
                }
                Ok(res) => match workbuddy_ai_oauth::get_checkin_status(&session).await {
                    Ok(latest_status) if latest_status.today_checked_in => {
                        already_checked_count += 1;
                        details.push(WorkbuddyAutoCheckinAccountDetail {
                            account_id: account.id.clone(),
                            email: email_display,
                            status: "already_checked".to_string(),
                            time: Some(account_checkin_time),
                            message: Some("今日已完成签到".to_string()),
                            credit: None,
                        });
                        mark_schedule_checked(
                            &mut new_schedules,
                            &account.id,
                            &today_str,
                            current_minute,
                        );
                    }
                    _ => {
                        retry_needed = true;
                        failed_count += 1;
                        details.push(WorkbuddyAutoCheckinAccountDetail {
                            account_id: account.id.clone(),
                            email: email_display,
                            status: "failed".to_string(),
                            time: Some(account_checkin_time),
                            message: Some(
                                res.message.clone().unwrap_or_else(|| "签到失败".to_string()),
                            ),
                            credit: None,
                        });
                    }
                },
                Err(err) => {
                    logger::log_warn(&format!(
                        "[WorkbuddyAiAutoCheckin] 账号 {} 自动签到异常: {}",
                        account.id, err
                    ));
                    retry_needed = true;
                    failed_count += 1;
                    details.push(WorkbuddyAutoCheckinAccountDetail {
                        account_id: account.id.clone(),
                        email: email_display,
                        status: "failed".to_string(),
                        time: Some(account_checkin_time),
                        message: Some(err),
                        credit: None,
                    });
                }
            },
            Err(err) => {
                logger::log_warn(&format!(
                    "[WorkbuddyAiAutoCheckin] 账号 {} 签到状态检查异常: {}",
                    account.id, err
                ));
                retry_needed = true;
                failed_count += 1;
                details.push(WorkbuddyAutoCheckinAccountDetail {
                    account_id: account.id.clone(),
                    email: email_display,
                    status: "failed".to_string(),
                    time: Some(account_checkin_time),
                    message: Some(err),
                    credit: None,
                });
            }
        }
    }

    cfg.account_schedules = Some(new_schedules);
    save_config_without_wake(&cfg)?;

    let duration_ms = start_instant.elapsed().as_millis() as u64;
    let overall_status = if failed_count == 0 {
        "success"
    } else if success_count > 0 || already_checked_count > 0 {
        "partial"
    } else {
        "failed"
    };

    add_log_record(WorkbuddyAutoCheckinLogRecord {
        id: format!(
            "log_{}_{}",
            Local::now().timestamp_millis(),
            rand::random::<u16>()
        ),
        timestamp: start_timestamp_str,
        date: today_str,
        duration_ms,
        total_accounts: target_account_count,
        success_count,
        already_checked_count,
        failed_count,
        status: overall_status.to_string(),
        details,
    })?;

    if did_checkin_any {
        crate::host_runtime::request_tray_refresh();
    }

    crate::host_runtime::emit(LOGS_CHANGED_EVENT, &());
    crate::host_runtime::emit(CONFIG_CHANGED_EVENT, &());

    if retry_needed {
        Ok("retry".to_string())
    } else {
        Ok("completed".to_string())
    }
}

fn next_retry_delay(current: Duration) -> Duration {
    current.saturating_mul(2).min(MAX_RETRY_DELAY)
}

pub fn start_auto_checkin_scheduler() {
    let wake = scheduler_wake();
    crate::runtime::spawn(async move {
        logger::log_info("[WorkbuddyAiAutoCheckin] 后台自动签到调度服务已启动");
        let mut next_delay = Duration::ZERO;
        let mut retry_delay = INITIAL_RETRY_DELAY;
        loop {
            if !next_delay.is_zero() {
                tokio::select! {
                    _ = tokio::time::sleep(next_delay) => {}
                    _ = wake.notified() => {
                        next_delay = Duration::ZERO;
                        retry_delay = INITIAL_RETRY_DELAY;
                        continue;
                    }
                }
            }
            match run_workbuddy_ai_auto_checkin_cycle_if_needed(false).await {
                Ok(result) if result == "retry" => {
                    next_delay = retry_delay;
                    retry_delay = next_retry_delay(retry_delay);
                    logger::log_warn(&format!(
                        "[WorkbuddyAiAutoCheckin] 本轮存在失败，{} 秒后重试",
                        next_delay.as_secs()
                    ));
                }
                Ok(_) => {
                    next_delay = SCHEDULER_POLL_DELAY;
                    retry_delay = INITIAL_RETRY_DELAY;
                }
                Err(err) => {
                    next_delay = retry_delay;
                    retry_delay = next_retry_delay(retry_delay);
                    logger::log_warn(&format!(
                        "[WorkbuddyAiAutoCheckin] 调度异常: {}，{} 秒后重试",
                        err,
                        next_delay.as_secs()
                    ));
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_enabled() {
        let cfg = default_config();
        assert!(cfg.enabled);
        assert_eq!(cfg.start_time, "06:00");
        assert_eq!(cfg.end_time, "12:00");
    }

    #[test]
    fn validate_rejects_inverted_window() {
        let mut cfg = default_config();
        cfg.start_time = "18:00".to_string();
        cfg.end_time = "09:00".to_string();
        assert!(validate_config(&cfg).is_err());
    }
}
