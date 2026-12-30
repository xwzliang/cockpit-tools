//! WorkBuddy 本地会话跨账号合并。
//!
//! WorkBuddy 5.x 将会话正文按 UID 存在 `WorkBuddyExtension/Data`，并在每个
//! 实例的 `workbuddy.db` 中按 `user_id` 过滤会话。旧版使用
//! `CodeBuddyExtension/Data` 与 `codebuddy-sessions.vscdb`，因此切号时需要按
//! 当前真实落盘结构同步正文并重映射索引。

use rusqlite::Connection;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::models::workbuddy::WorkbuddyAccount;
use crate::modules::{codebuddy_session_transfer, logger, workbuddy_account, workbuddy_instance};

static TRANSFER_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// 用户显式指定的额外迁移来源清单，位于 WorkBuddy config root（`~/.workbuddy`）。
/// 内容为 JSON 字符串数组或 `{ "source_uids": [...] }`。
const EXTRA_SESSION_SOURCES_FILE: &str = "cockpit-session-merge-sources.json";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkbuddySessionTransferReport {
    pub added_conversations: usize,
    pub replaced_conversations: usize,
    pub updated_session_rows: usize,
    pub scanned_workspaces: usize,
}

fn merge_report_into(
    total: &mut WorkbuddySessionTransferReport,
    next: &WorkbuddySessionTransferReport,
) {
    total.added_conversations += next.added_conversations;
    total.replaced_conversations += next.replaced_conversations;
    total.updated_session_rows += next.updated_session_rows;
    total.scanned_workspaces += next.scanned_workspaces;
}

/// 读取显式迁移来源 uid 清单。文件不存在或格式错误时返回空列表，不影响常规切号。
fn read_extra_session_sources(config_dir: &Path) -> Vec<String> {
    let path = config_dir.join(EXTRA_SESSION_SOURCES_FILE);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let value: Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(error) => {
            logger::log_warn(&format!(
                "[WorkBuddy Session Transfer] 解析显式迁移来源清单失败: {}",
                error
            ));
            return Vec::new();
        }
    };
    let ids = value
        .get("source_uids")
        .and_then(Value::as_array)
        .or_else(|| value.as_array());
    let Some(ids) = ids else {
        return Vec::new();
    };
    ids.iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|uid| !uid.is_empty())
        .filter(|uid| match validate_uid(uid) {
            Ok(()) => true,
            Err(error) => {
                logger::log_warn(&format!(
                    "[WorkBuddy Session Transfer] 跳过非法显式迁移来源 uid({}): {}",
                    uid, error
                ));
                false
            }
        })
        .map(str::to_owned)
        .collect()
}

/// 从 `workbuddy.db` 中自动发现仍持有活跃本地会话或活跃空间的账号 UID。
/// 即使被踢账号已从主认证、`.logged-out`、`.bak` 中全部消失，仍可被迁移。
pub fn discover_active_source_uids(config_dir: &Path) -> Vec<String> {
    let db_path = config_dir.join("workbuddy.db");
    if !db_path.is_file() {
        return Vec::new();
    }
    let discovered: Result<Vec<String>, String> = (|| {
        reject_symlink_if_exists(&db_path)?;
        let connection = Connection::open(&db_path).map_err(|error| {
            format!(
                "打开 WorkBuddy 会话数据库失败: path={}, error={}",
                db_path.display(),
                error
            )
        })?;
        let mut uids = Vec::new();
        let columns = session_index_columns(&connection, "sessions").unwrap_or_default();
        if !columns.is_empty() {
            let local_filter = if columns.contains("transport") {
                " AND transport = 'local'"
            } else {
                ""
            };
            let query = format!(
                "SELECT DISTINCT user_id FROM sessions \
                 WHERE (deleted_at IS NULL OR deleted_at = -1){local_filter} \
                   AND user_id IS NOT NULL AND user_id != ''"
            );
            let mut stmt = connection
                .prepare(&query)
                .map_err(|error| format!("查询活跃会话来源失败: {error}"))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|error| format!("读取活跃会话来源失败: {error}"))?;
            for row in rows.flatten() {
                uids.push(row);
            }
        }
        let has_spaces: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'spaces')",
                [],
                |row| row.get(0),
            )
            .unwrap_or(false);
        if has_spaces {
            let query = "SELECT DISTINCT user_id FROM spaces \
                         WHERE (deleted_at IS NULL OR deleted_at = -1) \
                           AND user_id IS NOT NULL AND user_id != ''";
            let mut stmt = connection
                .prepare(query)
                .map_err(|error| format!("查询活跃空间来源失败: {error}"))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|error| format!("读取活跃空间来源失败: {error}"))?;
            for row in rows.flatten() {
                uids.push(row);
            }
        }
        let mut result = Vec::new();
        for uid in uids {
            let uid = uid.trim();
            if uid.is_empty() {
                continue;
            }
            if validate_uid(uid).is_ok() && !result.iter().any(|existing| existing == uid) {
                result.push(uid.to_string());
            }
        }
        Ok(result)
    })();

    match discovered {
        Ok(uids) => uids,
        Err(error) => {
            logger::log_warn(&format!(
                "[WorkBuddy Session Transfer] 自动发现数据来源失败，继续按其他候选迁移: {}",
                error
            ));
            Vec::new()
        }
    }
}

/// 显式把指定来源账号的本地会话合并进目标账号（不写认证、不改登录态）。
pub fn merge_sessions_into_target(
    runtime_dir: &Path,
    source_uids: &[&str],
    target_uid: &str,
) -> Result<WorkbuddySessionTransferReport, String> {
    let mut report = WorkbuddySessionTransferReport::default();
    let target_uid = target_uid.trim();
    validate_uid(target_uid)?;
    let mut seen: Vec<String> = Vec::new();
    for source_uid in source_uids {
        let source_uid = source_uid.trim();
        if source_uid.is_empty() || source_uid == target_uid {
            continue;
        }
        if let Err(error) = validate_uid(source_uid) {
            logger::log_warn(&format!(
                "[WorkBuddy Session Transfer] 跳过非法显式合并来源 uid({}): {}",
                source_uid, error
            ));
            continue;
        }
        if seen.iter().any(|uid| uid == source_uid) {
            continue;
        }
        seen.push(source_uid.to_string());
        logger::log_info(&format!(
            "[WorkBuddy Session Transfer] 显式合并来源: source_uid={}, target_uid={}",
            source_uid, target_uid
        ));
        let transfer_report = transfer_local_sessions(runtime_dir, source_uid, target_uid)?;
        merge_report_into(&mut report, &transfer_report);
    }
    Ok(report)
}

/// Returns the default WorkBuddy AI (international) config directory (`~/.workbuddy-ai`).
pub fn get_default_workbuddy_ai_config_dir() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or("无法获取用户主目录")?;
    Ok(home.join(".workbuddy-ai"))
}

/// Discovers and remaps local WorkBuddy AI sessions into `target` before switching login.
pub fn prepare_ai_account_switch(
    runtime_dir: &Path,
    target: &WorkbuddyAccount,
) -> Result<WorkbuddySessionTransferReport, String> {
    let mut report = WorkbuddySessionTransferReport::default();
    let target_uid = target
        .uid
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or("目标 WorkBuddy AI 账号缺少 UID，无法共享本地会话")?;
    let mut candidates = read_extra_session_sources(runtime_dir);
    for uid in discover_active_source_uids(runtime_dir) {
        if !candidates.iter().any(|existing| existing == &uid) {
            candidates.push(uid);
        }
    }
    for source_uid in &candidates {
        if source_uid == target_uid {
            continue;
        }
        let next = remap_workbuddy_database_user_id(
            &runtime_dir.join("workbuddy.db"),
            source_uid,
            target_uid,
            &crate::modules::backup_storage::behavior_backup_dir(
                "workbuddy_ai",
                &crate::modules::backup_storage::scope_for_path(runtime_dir),
                &operation_id(),
            )?
            .join("database"),
        )?;
        report.updated_session_rows += next;
    }
    Ok(report)
}

/// 在写入目标账号认证前合并多候选来源账号的本地会话：
/// 当前认证 / 登出前认证 / 官方 `.bak` 备份 / 显式来源清单 / DB 自动发现 / 显式参数。
pub fn prepare_account_switch(
    runtime_dir: &Path,
    target: &WorkbuddyAccount,
) -> Result<WorkbuddySessionTransferReport, String> {
    prepare_account_switch_with_explicit_sources(runtime_dir, target, &[])
}

pub fn prepare_account_switch_with_explicit_sources(
    runtime_dir: &Path,
    target: &WorkbuddyAccount,
    extra_source_uids: &[&str],
) -> Result<WorkbuddySessionTransferReport, String> {
    let mut report = WorkbuddySessionTransferReport::default();
    if crate::modules::config::get_user_config().workbuddy_share_sessions_on_switch {
        let target_uid = target
            .uid
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or("目标 WorkBuddy 账号缺少 UID，无法共享本地会话")?;

        let runtime_dir_string = runtime_dir.to_string_lossy().to_string();
        let (config_dir, _) =
            workbuddy_instance::resolve_workbuddy_runtime_dirs(&runtime_dir_string)?;
        let mut candidates: Vec<(String, &'static str)> = Vec::new();

        let live = workbuddy_account::import_payload_from_local().unwrap_or_else(|error| {
            logger::log_warn(&format!(
                "[WorkBuddy Session Transfer] 读取当前登录信息失败: {}",
                error
            ));
            None
        });
        let auth_file = workbuddy_account::get_default_workbuddy_auth_file_path();

        let logged_out = if live.is_none() {
            auth_file.as_deref().and_then(|path| {
                match workbuddy_account::import_switch_source_from_auth_file(path) {
                    Ok(payload) => {
                        if payload.is_some() {
                            logger::log_info(
                                "[WorkBuddy Session Transfer] 检测到登出标记，使用登出前身份作为迁移源",
                            );
                        }
                        payload
                    }
                    Err(error) => {
                        logger::log_warn(&format!(
                            "[WorkBuddy Session Transfer] 读取登出前身份失败: {}",
                            error
                        ));
                        None
                    }
                }
            })
        } else {
            None
        };

        for (label, payload) in [("当前认证", live), ("登出前认证", logged_out)] {
            if let Some(uid) = payload
                .as_ref()
                .and_then(|p| p.uid.as_deref())
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                candidates.push((uid.to_string(), label));
            }
        }

        if let Some(path) = auth_file.as_deref() {
            match workbuddy_account::import_switch_source_from_backup_auth_file(path) {
                Ok(Some(payload)) => {
                    if let Some(uid) = payload
                        .uid
                        .as_deref()
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                    {
                        candidates.push((uid.to_string(), "切号前备份"));
                    }
                }
                Ok(None) => {}
                Err(error) => logger::log_warn(&format!(
                    "[WorkBuddy Session Transfer] 读取切号前备份身份失败: {}",
                    error
                )),
            }
        }

        for uid in read_extra_session_sources(&config_dir) {
            candidates.push((uid, "显式来源清单"));
        }
        for uid in discover_active_source_uids(&config_dir) {
            candidates.push((uid, "数据库自动发现"));
        }
        for uid in extra_source_uids {
            let trimmed = uid.trim();
            if !trimmed.is_empty() && validate_uid(trimmed).is_ok() {
                candidates.push((trimmed.to_string(), "显式参数"));
            }
        }

        let mut seen: Vec<String> = Vec::new();
        for (source_uid, label) in &candidates {
            if source_uid == target_uid || seen.iter().any(|uid| uid == source_uid) {
                continue;
            }
            seen.push(source_uid.clone());
            logger::log_info(&format!(
                "[WorkBuddy Session Transfer] 尝试迁移来源({}): source_uid={}, target_uid={}",
                label, source_uid, target_uid
            ));
            let transfer_report = transfer_local_sessions(runtime_dir, source_uid, target_uid)?;
            merge_report_into(&mut report, &transfer_report);
        }
    }

    workbuddy_account::write_account_to_default_client(target)?;
    Ok(report)
}

pub fn transfer_local_sessions(
    runtime_dir: &Path,
    source_uid: &str,
    target_uid: &str,
) -> Result<WorkbuddySessionTransferReport, String> {
    validate_uid(source_uid)?;
    validate_uid(target_uid)?;
    if source_uid == target_uid {
        return Ok(WorkbuddySessionTransferReport::default());
    }

    let transfer_lock = TRANSFER_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = transfer_lock
        .try_lock()
        .map_err(|_| "WorkBuddy 本地会话合并正在进行，请稍后重试".to_string())?;

    let runtime_dir_string = runtime_dir.to_string_lossy().to_string();
    let (config_dir, electron_data_dir) =
        workbuddy_instance::resolve_workbuddy_runtime_dirs(&runtime_dir_string)?;
    let backup_root = crate::modules::backup_storage::behavior_backup_dir(
        "workbuddy",
        &crate::modules::backup_storage::scope_for_path(runtime_dir),
        &operation_id(),
    )?;

    let mut report = WorkbuddySessionTransferReport::default();
    let extension_roots = select_extension_data_roots(source_uid)?;
    if extension_roots.is_empty() {
        // WorkBuddy 5.x 会话统一存放在 workbuddy.db（按 user_id 区分），不存在
        // 旧版的 per-uid 本地会话目录，因此这里只跳过目录级合并，仍需执行下方
        // 的数据库层 user_id 重映射（这才是 WorkBuddy 真正生效的会话合并）。
        logger::log_warn(&format!(
            "[WorkBuddy Session Transfer] 未找到来源账号本地会话目录（uid={}），跳过目录级合并，将继续执行数据库层合并",
            source_uid
        ));
    } else {
        for (label, extension_data_dir) in extension_roots {
            let file_report = codebuddy_session_transfer::sync_history_between_accounts(
                &extension_data_dir,
                source_uid,
                target_uid,
                &backup_root.join(label),
            )
            .map_err(workbuddy_error)?;
            report.added_conversations += file_report.added_conversations;
            report.replaced_conversations += file_report.replaced_conversations;
            report.scanned_workspaces += file_report.scanned_workspaces;
        }
    }

    report.updated_session_rows += remap_workbuddy_database_user_id(
        &config_dir.join("workbuddy.db"),
        source_uid,
        target_uid,
        &backup_root.join("database"),
    )?;

    for legacy_db in [
        electron_data_dir.join("codebuddy-sessions.vscdb"),
        config_dir.join("codebuddy-sessions.vscdb"),
    ] {
        if !legacy_db.is_file() {
            continue;
        }
        report.updated_session_rows += codebuddy_session_transfer::remap_session_database_user_id(
            &legacy_db,
            source_uid,
            target_uid,
            &backup_root.join("legacy-database"),
        )
        .map_err(workbuddy_error)?;
        break;
    }

    logger::log_info(&format!(
        "[WorkBuddy Session Transfer] 合并完成: source_uid={}, target_uid={}, workspaces={}, added={}, replaced={}, db_rows={}",
        source_uid,
        target_uid,
        report.scanned_workspaces,
        report.added_conversations,
        report.replaced_conversations,
        report.updated_session_rows
    ));
    let _ = crate::modules::backup_storage::prune_behavior_backups(
        "workbuddy",
        &crate::modules::backup_storage::scope_for_path(runtime_dir),
    );
    Ok(report)
}

fn validate_uid(uid: &str) -> Result<(), String> {
    let trimmed = uid.trim();
    if trimmed.is_empty() || trimmed != uid {
        return Err("WorkBuddy UID 为空或包含首尾空白".to_string());
    }
    if uid.contains('/') || uid.contains('\\') || uid.contains("..") || uid.contains('\0') {
        return Err("WorkBuddy UID 包含不安全的路径字符".to_string());
    }
    let mut components = Path::new(uid).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err("WorkBuddy UID 不是安全的单级路径".to_string()),
    }
}

fn select_extension_data_roots(source_uid: &str) -> Result<Vec<(&'static str, PathBuf)>, String> {
    let home = dirs::home_dir().ok_or("无法获取用户主目录")?;
    #[cfg(target_os = "macos")]
    let base = home.join("Library").join("Application Support");
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData").join("Local"));
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let base = home.join(".local").join("share");

    let current = base.join("WorkBuddyExtension").join("Data");
    if account_has_history(&current, source_uid)? {
        return Ok(vec![("workbuddy-extension", current)]);
    }

    let legacy = base.join("CodeBuddyExtension").join("Data");
    if account_has_history(&legacy, source_uid)? {
        return Ok(vec![("legacy-codebuddy-extension", legacy)]);
    }
    Ok(Vec::new())
}

fn account_has_history(extension_data_dir: &Path, uid: &str) -> Result<bool, String> {
    let account_root = extension_data_dir.join(uid);
    if !account_root.is_dir() {
        return Ok(false);
    }
    reject_symlink_if_exists(&account_root)?;
    for entry in fs::read_dir(&account_root).map_err(|error| {
        format!(
            "读取 WorkBuddy 会话根目录失败: path={}, error={}",
            account_root.display(),
            error
        )
    })? {
        let entry = entry.map_err(|error| format!("读取 WorkBuddy 会话目录失败: {}", error))?;
        let metadata = fs::symlink_metadata(entry.path())
            .map_err(|error| format!("读取 WorkBuddy 会话目录属性失败: {}", error))?;
        if metadata.is_dir()
            && !metadata.file_type().is_symlink()
            && entry.path().join(uid).join("history").is_dir()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn session_index_columns(connection: &Connection, table: &str) -> rusqlite::Result<HashSet<String>> {
    connection
        .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?
        .query_map([], |row| row.get(0))?
        .collect()
}

// 5.12+ resolves a local project by its primary/create folder. Reuse a
// matching active space only when its identity AND full set of bound folders
// agree. Keep the source space (and its own settings) for the return switch.
fn matching_local_spaces(
    conn: &Connection,
    columns: &HashSet<String>,
    source_uid: &str,
    target_uid: &str,
) -> rusqlite::Result<bool> {
    if ![
        "transport",
        "device_id",
        "name",
        "primary_folder_path",
        "create_folder_path",
        "source_kind",
        "status",
        "created_at",
    ]
    .iter()
    .all(|name| columns.contains(*name))
        || !conn.query_row(
            "SELECT count(*)=2 FROM pragma_table_info('space_folders') WHERE name IN ('space_id','path')",
            [],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Ok(false);
    }
    conn.execute_batch(
        "CREATE TEMP TABLE matching_spaces(source TEXT PRIMARY KEY, destination TEXT NOT NULL)",
    )?;
    conn.execute(
        "WITH local AS MATERIALIZED (
             SELECT id, user_id, device_id, name, source_kind, created_at,
                    COALESCE(primary_folder_path,create_folder_path) AS folder
             FROM spaces
             WHERE user_id IN (?1,?2) AND transport='local' AND status='active'
               AND (deleted_at IS NULL OR deleted_at=-1)
               AND COALESCE(primary_folder_path,create_folder_path,'') != ''
         ), folders AS (
             SELECT space_id, json_group_array(path) AS paths FROM (
                 SELECT space_id,path FROM space_folders JOIN local ON local.id=space_id
                 ORDER BY space_id,path
             ) GROUP BY space_id
         ), ranked AS (
             SELECT id,user_id,first_value(id) OVER (
                 PARTITION BY device_id,name,source_kind,folder,paths
                 ORDER BY (user_id=?2) DESC,created_at,id
             ) AS destination
             FROM local LEFT JOIN folders ON space_id=id
         )
         INSERT INTO temp.matching_spaces SELECT id,destination FROM ranked
         WHERE user_id=?1 AND id!=destination",
        [source_uid, target_uid],
    )?;
    Ok(true)
}

fn remap_workbuddy_database_user_id(
    db_path: &Path,
    source_uid: &str,
    target_uid: &str,
    backup_root: &Path,
) -> Result<usize, String> {
    if !db_path.is_file() {
        return Ok(0);
    }
    reject_symlink_if_exists(db_path)?;
    let mut connection = Connection::open(db_path).map_err(|error| {
        format!(
            "打开 WorkBuddy 会话数据库失败: path={}, error={}",
            db_path.display(),
            error
        )
    })?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|error| format!("设置 WorkBuddy 会话数据库超时失败: {}", error))?;

    let columns = session_index_columns(&connection, "sessions")
        .map_err(|error| format!("检查 WorkBuddy 会话数据库结构失败: {}", error))?;
    if columns.is_empty() {
        return Ok(0);
    }

    // Cached cloud rows remain owned by their original account.
    let local_transport = if columns.contains("transport") {
        " AND transport = 'local'"
    } else {
        ""
    };
    let space_columns = session_index_columns(&connection, "spaces")
        .map_err(|error| format!("检查 WorkBuddy 工作空间数据库结构失败: {}", error))?;
    let has_spaces = !space_columns.is_empty();
    let has_space_id = has_spaces && columns.contains("space_id");
    let reuse = has_space_id
        && matching_local_spaces(&connection, &space_columns, source_uid, target_uid)
            .map_err(|error| format!("读取 WorkBuddy 工作空间索引失败: {}", error))?;
    let mut space_filter =
        "user_id = ?1 AND user_id != ?2 AND (deleted_at IS NULL OR deleted_at = -1)".to_owned();
    if space_columns.contains("transport") {
        space_filter.push_str(" AND transport = 'local'");
    }
    if reuse {
        space_filter.push_str(" AND id NOT IN (SELECT source FROM temp.matching_spaces)");
    }

    let session_updates: bool = connection
        .query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE user_id = ?1 AND user_id != ?2 AND (deleted_at IS NULL OR deleted_at = -1){local_transport})"
            ),
            [source_uid, target_uid],
            |row| row.get(0),
        )
        .map_err(|error| format!("读取 WorkBuddy 会话索引失败: {}", error))?;
    let space_updates: bool = if has_spaces {
        connection
            .query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM spaces WHERE {space_filter})"),
                [source_uid, target_uid],
                |row| row.get(0),
            )
            .map_err(|error| format!("读取 WorkBuddy 工作空间索引失败: {}", error))?
    } else {
        false
    };
    if !session_updates && !space_updates {
        return Ok(0);
    }

    fs::create_dir_all(backup_root).map_err(|error| {
        format!(
            "创建 WorkBuddy 会话数据库备份目录失败: path={}, error={}",
            backup_root.display(),
            error
        )
    })?;
    backup_sqlite_database(db_path, backup_root)?;

    let transaction = connection
        .transaction()
        .map_err(|error| format!("开启 WorkBuddy 会话数据库事务失败: {}", error))?;
    let space_changed = if has_spaces {
        transaction
            .execute(
                &format!("UPDATE spaces SET user_id = ?2 WHERE {space_filter}"),
                [source_uid, target_uid],
            )
            .map_err(|error| format!("更新 WorkBuddy 工作空间 user_id 失败: {}", error))?
    } else {
        0
    };
    let mut assignment = String::from("user_id = ?2");
    if has_space_id {
        assignment.push_str(", space_id = CASE WHEN space_id IS NULL OR space_id='-1' THEN space_id ");
        if reuse {
            assignment.push_str(
                "WHEN space_id IN (SELECT source FROM temp.matching_spaces)
                 THEN (SELECT destination FROM temp.matching_spaces WHERE source=sessions.space_id) ",
            );
        }
        assignment.push_str(
            "WHEN space_id IN (SELECT id FROM spaces WHERE user_id=?2 AND (deleted_at IS NULL OR deleted_at=-1))
             THEN space_id ELSE NULL END",
        );
    }
    let changed = transaction
        .execute(
            &format!(
                "UPDATE sessions SET {assignment} WHERE user_id = ?1 AND user_id != ?2 AND (deleted_at IS NULL OR deleted_at = -1){local_transport}"
            ),
            [source_uid, target_uid],
        )
        .map_err(|error| format!("更新 WorkBuddy 会话 user_id 失败: {}", error))?;
    transaction
        .commit()
        .map_err(|error| format!("提交 WorkBuddy 会话数据库事务失败: {}", error))?;
    logger::log_info(&format!(
        "[WorkBuddy Session Transfer] 数据库 user_id 重映射: sessions={}, spaces={}",
        changed, space_changed
    ));
    Ok(changed)
}

fn backup_sqlite_database(db_path: &Path, backup_root: &Path) -> Result<(), String> {
    for suffix in ["", "-wal", "-shm"] {
        let source = if suffix.is_empty() {
            db_path.to_path_buf()
        } else {
            let mut path = db_path.as_os_str().to_os_string();
            path.push(suffix);
            PathBuf::from(path)
        };
        if !source.is_file() {
            continue;
        }
        reject_symlink_if_exists(&source)?;
        let file_name = source
            .file_name()
            .ok_or_else(|| format!("无法解析 WorkBuddy 数据库文件名: {}", source.display()))?;
        fs::copy(&source, backup_root.join(file_name)).map_err(|error| {
            format!(
                "备份 WorkBuddy 会话数据库失败: path={}, error={}",
                source.display(),
                error
            )
        })?;
    }
    Ok(())
}

fn reject_symlink_if_exists(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(format!(
            "拒绝通过符号链接读写 WorkBuddy 会话: {}",
            path.display()
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "读取 WorkBuddy 会话路径属性失败: path={}, error={}",
            path.display(),
            error
        )),
    }
}

fn operation_id() -> String {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{}-{}", timestamp, std::process::id())
}

fn workbuddy_error(error: String) -> String {
    error
        .replace("CodeBuddy 本地会话", "WorkBuddy 本地会话")
        .replace("CodeBuddy 会话", "WorkBuddy 会话")
        .replace("CodeBuddy IDE", "WorkBuddy IDE")
        .replace("CodeBuddy 工作区", "WorkBuddy 工作区")
        .replace("CodeBuddy 目标", "WorkBuddy 目标")
        .replace("CodeBuddy conversationId", "WorkBuddy conversationId")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "cockpit-workbuddy-session-transfer-{}-{}-{}",
                std::process::id(),
                operation_id(),
                id
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn rejects_unsafe_uids() {
        for uid in ["", "../a", "a/b", "a\\b", "a..b", " a"] {
            assert!(validate_uid(uid).is_err(), "uid should be rejected: {uid}");
        }
        assert!(validate_uid("384c6dd0-c1bc-4ae2-a0d0-f70350c62f7b").is_ok());
    }

    #[test]
    fn remaps_only_source_active_local_sessions_and_preserves_other_and_deleted() {
        let temp = TestDir::new();
        let db_path = temp.0.join("workbuddy.db");
        let connection = Connection::open(&db_path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE sessions (
                    id TEXT PRIMARY KEY,
                    cwd TEXT NOT NULL,
                    user_id TEXT NOT NULL,
                    transport TEXT NOT NULL,
                    status TEXT NOT NULL,
                    created_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL,
                    deleted_at INTEGER
                );
                INSERT INTO sessions VALUES ('a', '/', 'source', 'local', 'Done', 1, 2, NULL);
                INSERT INTO sessions VALUES ('a2', '/', 'source', 'local', 'Done', 1, 2, -1);
                INSERT INTO sessions VALUES ('cloud', '/', 'source', 'cloud', 'Done', 1, 2, -1);
                INSERT INTO sessions VALUES ('b', '/', 'other', 'local', 'Done', 1, 2, NULL);
                INSERT INTO sessions VALUES ('c', '/', 'source', 'local', 'Done', 1, 2, 3);
                INSERT INTO sessions VALUES ('d', '/', 'target', 'local', 'Done', 1, 2, NULL);",
            )
            .unwrap();
        drop(connection);

        let changed = remap_workbuddy_database_user_id(
            &db_path,
            "source",
            "target",
            &temp.0.join("backup"),
        )
        .unwrap();
        assert_eq!(changed, 2);

        let connection = Connection::open(&db_path).unwrap();
        let owner = |id: &str| {
            connection
                .query_row("SELECT user_id FROM sessions WHERE id = ?1", [id], |r| {
                    r.get::<_, String>(0)
                })
                .unwrap()
        };
        assert_eq!(owner("a"), "target");
        assert_eq!(owner("a2"), "target");
        assert_eq!(owner("cloud"), "source");
        assert_eq!(owner("b"), "other");
        assert_eq!(owner("c"), "source");
        assert_eq!(owner("d"), "target");
        assert!(temp.0.join("backup/workbuddy.db").is_file());
    }

    #[test]
    fn remaps_matching_spaces_and_preserves_source_space_for_return_switch() {
        let temp = TestDir::new();
        let db_path = temp.0.join("workbuddy.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE spaces (
                id TEXT PRIMARY KEY, user_id TEXT, device_id TEXT, name TEXT,
                primary_folder_path TEXT, create_folder_path TEXT,
                source_kind TEXT, transport TEXT, status TEXT,
                created_at INTEGER, deleted_at INTEGER
            );
            CREATE TABLE space_folders (space_id TEXT, path TEXT);
            CREATE TABLE sessions (
                id TEXT PRIMARY KEY, user_id TEXT, space_id TEXT,
                transport TEXT, deleted_at INTEGER
            );
            INSERT INTO spaces VALUES
                ('s1', 'source', 'dev', 'repo', '/repo', NULL, 'dir', 'local', 'active', 1, -1),
                ('s2', 'target', 'dev', 'repo', '/repo', NULL, 'dir', 'local', 'active', 2, -1),
                ('solo', 'source', 'dev', 'solo', '/solo', NULL, 'dir', 'local', 'active', 3, -1);
            INSERT INTO space_folders VALUES ('s1', '/repo'), ('s2', '/repo'), ('solo', '/solo');
            INSERT INTO sessions VALUES
                ('sess-match', 'source', 's1', 'local', -1),
                ('sess-solo', 'source', 'solo', 'local', -1),
                ('sess-cloud', 'source', 's1', 'cloud', -1);",
        )
        .unwrap();
        drop(conn);

        let changed = remap_workbuddy_database_user_id(
            &db_path,
            "source",
            "target",
            &temp.0.join("backup"),
        )
        .unwrap();
        assert_eq!(changed, 2);

        let conn = Connection::open(&db_path).unwrap();
        let sess = |id: &str| {
            conn.query_row(
                "SELECT user_id || ':' || COALESCE(space_id, '-') FROM sessions WHERE id = ?1",
                [id],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
        };
        let space_owner = |id: &str| {
            conn.query_row("SELECT user_id FROM spaces WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
        };
        assert_eq!(sess("sess-match"), "target:s2");
        assert_eq!(sess("sess-solo"), "target:solo");
        assert_eq!(sess("sess-cloud"), "source:s1");
        assert_eq!(space_owner("s1"), "source");
        assert_eq!(space_owner("solo"), "target");
    }

    #[test]
    fn missing_database_is_a_noop() {
        let temp = TestDir::new();
        assert_eq!(
            remap_workbuddy_database_user_id(
                &temp.0.join("missing.db"),
                "source",
                "target",
                &temp.0.join("backup")
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn merges_current_workbuddy_uid_layout_without_dropping_target_sessions() {
        let temp = TestDir::new();
        let data_root = temp.0.join("WorkBuddyExtension/Data");
        let source_account = data_root.join("source/VSCode/source");
        let target_account = data_root.join("target/VSCode/target");
        let source_history = source_account.join("history/workspace");
        let target_history = target_account.join("history/workspace");

        for (history, id, timestamp) in [
            (&source_history, "source-only", "2026-07-02T00:00:00Z"),
            (&target_history, "target-only", "2026-07-01T00:00:00Z"),
        ] {
            fs::create_dir_all(history.join(id).join("messages")).unwrap();
            fs::write(history.join(id).join("index.json"), br#"{"messages":[]}"#).unwrap();
            fs::write(
                history.join("index.json"),
                serde_json::to_vec_pretty(&serde_json::json!({
                    "conversations": [{
                        "id": id,
                        "createdAt": timestamp,
                        "lastMessageAt": timestamp
                    }],
                    "current": id
                }))
                .unwrap(),
            )
            .unwrap();
        }
        fs::create_dir_all(source_account.join("check-point/workspace/source-only")).unwrap();
        fs::write(
            source_account.join("check-point/workspace/source-only/meta.json"),
            "{}",
        )
        .unwrap();

        assert!(account_has_history(&data_root, "source").unwrap());
        let report = codebuddy_session_transfer::sync_history_between_accounts(
            &data_root,
            "source",
            "target",
            &temp.0.join("backup"),
        )
        .unwrap();
        assert_eq!(report.added_conversations, 1);

        let merged: serde_json::Value =
            serde_json::from_slice(&fs::read(target_history.join("index.json")).unwrap()).unwrap();
        assert_eq!(
            merged
                .get("conversations")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len),
            Some(2)
        );
        assert!(target_history.join("target-only").is_dir());
        assert!(target_history.join("source-only").is_dir());
        assert!(target_account
            .join("check-point/workspace/source-only/meta.json")
            .is_file());
    }

    #[test]
    fn discovers_active_source_uids_from_database() {
        let temp = TestDir::new();
        let conn = Connection::open(temp.0.join("workbuddy.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (id TEXT, user_id TEXT, deleted_at INTEGER, transport TEXT);
             CREATE TABLE spaces (id TEXT, user_id TEXT, deleted_at INTEGER);
             INSERT INTO sessions VALUES
                ('local-a', 'uid-alpha', NULL, 'local'),
                ('local-b', 'uid-beta', -1, 'local'),
                ('cloud-a', 'uid-cloud', NULL, 'cloud'),
                ('deleted-a', 'uid-deleted', 5, 'local'),
                ('dup-a', 'uid-alpha', NULL, 'local');
             INSERT INTO spaces VALUES
                ('space-a', 'uid-space', NULL),
                ('space-del', 'uid-space-deleted', 3);",
        )
        .unwrap();
        let mut found = discover_active_source_uids(&temp.0);
        found.sort();
        assert_eq!(
            found,
            vec![
                "uid-alpha".to_string(),
                "uid-beta".to_string(),
                "uid-space".to_string(),
            ]
        );
    }

    #[test]
    fn discovers_no_sources_when_database_missing() {
        let temp = TestDir::new();
        assert!(discover_active_source_uids(&temp.0).is_empty());
    }

    #[test]
    fn reads_extra_session_sources_manifest_and_skips_invalid() {
        let temp = TestDir::new();
        fs::write(
            temp.0.join(EXTRA_SESSION_SOURCES_FILE),
            r#"{"source_uids":["valid-uid","../bad","also-valid"]}"#,
        )
        .unwrap();
        assert_eq!(
            read_extra_session_sources(&temp.0),
            vec!["valid-uid".to_string(), "also-valid".to_string()]
        );

        fs::write(temp.0.join(EXTRA_SESSION_SOURCES_FILE), b"not json").unwrap();
        assert!(read_extra_session_sources(&temp.0).is_empty());
    }
}
