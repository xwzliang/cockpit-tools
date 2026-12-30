//! WorkBuddy AI (international) account storage, switching, and desktop launch.

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::models::workbuddy::WorkbuddyAccount;

use super::{atomic_write, secure_account_storage, workbuddy_account, workbuddy_auth_crypto};

const PLATFORM: &str = "workbuddy_ai";
const AUTH_FILE_NAME: &str = "workbuddy-desktop-ai.info";
static SWITCH: Mutex<()> = Mutex::new(());
static WRITE: Mutex<()> = Mutex::new(());
static REFRESHING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

pub struct RefreshGuard(String);

impl RefreshGuard {
    pub fn acquire(id: &str) -> Result<Self, String> {
        let mut pending = REFRESHING.lock().map_err(|error| error.to_string())?;
        if !pending.insert(id.to_owned()) {
            return Err("WORKBUDDY_AI_REFRESH_IN_PROGRESS".into());
        }
        Ok(Self(id.to_owned()))
    }
}

impl Drop for RefreshGuard {
    fn drop(&mut self) {
        if let Ok(mut pending) = REFRESHING.lock() {
            pending.remove(&self.0);
        }
    }
}

fn directory() -> Result<PathBuf, String> {
    Ok(super::account::get_data_dir()?.join("workbuddy_ai_accounts"))
}

fn account_path(id: &str) -> Result<PathBuf, String> {
    let suffix = id
        .strip_prefix("workbuddy_ai_")
        .ok_or("WORKBUDDY_AI_INVALID_ID")?;
    if suffix.len() != 64 || !suffix.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("WORKBUDDY_AI_INVALID_ID".into());
    }
    Ok(directory()?.join(format!("{id}.json")))
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

pub fn load(id: &str) -> Result<WorkbuddyAccount, String> {
    let path = account_path(id)?;
    let content = read_optional(&path)?.ok_or("WORKBUDDY_AI_ACCOUNT_NOT_FOUND")?;
    let (account, _) = secure_account_storage::deserialize_account_file::<WorkbuddyAccount>(
        &path, &content,
    )?;
    Ok(account)
}

pub fn list() -> Result<Vec<WorkbuddyAccount>, String> {
    let entries = match fs::read_dir(directory()?) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let mut accounts = Vec::new();
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            if let Some(id) = path.file_stem().and_then(|id| id.to_str()) {
                match load(id) {
                    Ok(account) => accounts.push(account),
                    Err(error) => super::logger::log_warn(&format!(
                        "[WorkBuddy AI] Skipping unreadable account file: id={}, error={}",
                        id, error
                    )),
                }
            }
        }
    }
    accounts.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(accounts)
}

fn write(account: &WorkbuddyAccount) -> Result<(), String> {
    let path = account_path(&account.id)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let content = secure_account_storage::serialize_account_file(PLATFORM, account)?;
    atomic_write::write_string_atomic(&path, &content)
}

fn identity(session: &Value) -> Result<String, String> {
    let account = &session["account"];
    let uid = account["uid"]
        .as_str()
        .filter(|uid| !uid.trim().is_empty())
        .ok_or("WORKBUDDY_AI_MISSING_ACCOUNT_ID")?;
    let enterprise = account["enterpriseId"].as_str().filter(|id| !id.is_empty());
    let encoded = serde_json::to_vec(&(uid, enterprise)).map_err(|error| error.to_string())?;
    Ok(format!("{PLATFORM}_{:x}", Sha256::digest(encoded)))
}

pub fn store_session(session: Value) -> Result<WorkbuddyAccount, String> {
    store_session_inner(session, None)
}

pub fn store_refreshed_session(
    previous: &WorkbuddyAccount,
    session: Value,
) -> Result<WorkbuddyAccount, String> {
    store_session_inner(session, Some(previous))
}

fn store_session_inner(
    session: Value,
    refreshing: Option<&WorkbuddyAccount>,
) -> Result<WorkbuddyAccount, String> {
    let id = identity(&session)?;
    let token = session["auth"]["accessToken"]
        .as_str()
        .filter(|token| !token.trim().is_empty())
        .ok_or("WORKBUDDY_AI_MISSING_ACCESS_TOKEN")?
        .to_string();
    if !session["accounts"].is_array() || !session["allAccounts"].is_array() {
        return Err("WORKBUDDY_AI_INVALID_SESSION".into());
    }
    let payload = workbuddy_account::build_local_import_payload(token, Some(session), None);
    let _guard = WRITE.lock().map_err(|error| error.to_string())?;
    let path = account_path(&id)?;
    let previous = read_optional(&path)?
        .and_then(|content| {
            secure_account_storage::deserialize_account_file::<WorkbuddyAccount>(&path, &content)
                .ok()
                .map(|(acc, _)| acc)
        });
    if let Some(expected) = refreshing {
        if id != expected.id
            || !previous
                .as_ref()
                .is_some_and(|current| current.auth_raw == expected.auth_raw)
        {
            return Err("WORKBUDDY_AI_ACCOUNT_CHANGED".into());
        }
    }
    let now = chrono::Utc::now().timestamp();
    let mut account: WorkbuddyAccount = serde_json::from_value(json!({
        "id": id,
        "email": payload.email,
        "access_token": payload.access_token,
        "created_at": previous.as_ref().map_or(now, |value| value.created_at),
        "last_used": now,
    }))
    .map_err(|error| error.to_string())?;
    account.uid = payload.uid;
    account.nickname = payload.nickname;
    account.enterprise_id = payload.enterprise_id;
    account.enterprise_name = payload.enterprise_name;
    account.refresh_token = payload.refresh_token;
    account.token_type = payload.token_type;
    account.expires_at = payload.expires_at;
    account.domain = payload.domain;
    account.plan_type = payload.profile_raw.as_ref().and_then(|raw| {
        raw["editionType"]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    });
    account.auth_raw = payload.auth_raw;
    account.profile_raw = payload.profile_raw;
    account.status = payload.status;
    if let Some(previous) = previous {
        account.tags = previous.tags;
        if account.plan_type.is_none() {
            account.plan_type = previous.plan_type;
        }
        account.quota_raw = previous.quota_raw;
        account.usage_raw = previous.usage_raw;
        account.usage_updated_at = previous.usage_updated_at;
        account.quota_query_last_error = previous.quota_query_last_error;
        account.quota_query_last_error_at = previous.quota_query_last_error_at;
        account.last_checkin_time = previous.last_checkin_time;
        account.checkin_streak = previous.checkin_streak;
        account.checkin_rewards = previous.checkin_rewards;
    }
    write(&account)?;
    Ok(account)
}

pub fn update_quota(
    id: &str,
    access_token: &str,
    result: Result<Value, String>,
) -> Result<WorkbuddyAccount, String> {
    let _guard = WRITE.lock().map_err(|error| error.to_string())?;
    let mut account = load(id)?;
    if account.access_token != access_token {
        return Ok(account);
    }
    match result {
        Ok(value) => {
            if let Some(summary) = value.pointer("/data/resourceSummary") {
                if let Some(pkg_name) = summary
                    .get("SubscriptionPackageName")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    account.plan_type = Some(pkg_name.to_string());
                } else if let Some(is_paid) = summary.get("IsPaidUser").and_then(Value::as_bool) {
                    account.plan_type = Some(if is_paid { "PRO" } else { "FREE" }.to_string());
                }
            }
            account.quota_raw = Some(json!({"userResource": value}));
            account.usage_updated_at = Some(chrono::Utc::now().timestamp_millis());
            account.quota_query_last_error = None;
            account.quota_query_last_error_at = None;
        }
        Err(error) => {
            account.quota_query_last_error = Some(error);
            account.quota_query_last_error_at = Some(chrono::Utc::now().timestamp_millis());
        }
    }
    write(&account)?;
    Ok(account)
}

pub fn update_tags(id: &str, tags: Vec<String>) -> Result<WorkbuddyAccount, String> {
    let _guard = WRITE.lock().map_err(|error| error.to_string())?;
    let mut account = load(id)?;
    account.tags = Some(tags);
    write(&account)?;
    Ok(account)
}

pub fn update_checkin_info(
    id: &str,
    last_checkin_time: Option<i64>,
    streak: Option<i32>,
    rewards: Option<Value>,
) -> Result<WorkbuddyAccount, String> {
    let _guard = WRITE.lock().map_err(|error| error.to_string())?;
    let mut account = load(id)?;
    if let Some(time) = last_checkin_time {
        account.last_checkin_time = Some(time);
    }
    if let Some(streak) = streak {
        account.checkin_streak = Some(streak);
    }
    if rewards.is_some() {
        account.checkin_rewards = rewards;
    }
    write(&account)?;
    Ok(account)
}

pub fn delete(ids: Vec<String>) -> Result<(), String> {
    let paths = ids
        .iter()
        .map(|id| account_path(id))
        .collect::<Result<Vec<_>, _>>()?;
    let _guard = WRITE.lock().map_err(|error| error.to_string())?;
    for path in paths {
        if path.exists() {
            atomic_write::remove_file_locked(&path)?;
        }
    }
    Ok(())
}

pub fn export_accounts(ids: &[String]) -> Result<String, String> {
    let accounts: Vec<WorkbuddyAccount> = if ids.is_empty() {
        list()?
    } else {
        ids.iter()
            .filter_map(|id| load(id).ok())
            .collect()
    };
    serde_json::to_string_pretty(&accounts).map_err(|error| error.to_string())
}

pub fn import_json(content: &str) -> Result<Vec<WorkbuddyAccount>, String> {
    let value: Value = serde_json::from_str(content).map_err(|error| error.to_string())?;
    let items = match value {
        Value::Array(items) => items,
        item => vec![item],
    };
    let accounts = items
        .into_iter()
        .map(|value| {
            let account: WorkbuddyAccount =
                serde_json::from_value(value).map_err(|error| error.to_string())?;
            let session = account
                .auth_raw
                .as_ref()
                .ok_or("WORKBUDDY_AI_MISSING_SESSION")?;
            if identity(session)? != account.id
                || session["auth"]["accessToken"].as_str() != Some(account.access_token.as_str())
            {
                return Err("WORKBUDDY_AI_INVALID_BACKUP".into());
            }
            Ok(account)
        })
        .collect::<Result<Vec<_>, String>>()?;
    let _guard = WRITE.lock().map_err(|error| error.to_string())?;
    for account in &accounts {
        write(account)?;
    }
    Ok(accounts)
}

fn uses_instance_auth(path: &Path) -> bool {
    path.exists()
        || path.with_extension("info.migrated").exists()
        || workbuddy_account::workbuddy_logout_marker_path(path).exists()
}

fn auth_path() -> Result<PathBuf, String> {
    let root = super::workbuddy_session_transfer::get_default_workbuddy_ai_config_dir()?;
    let local = root.join("auth").join(AUTH_FILE_NAME);
    if uses_instance_auth(&local) {
        return Ok(local);
    }
    let shared = workbuddy_account::get_workbuddy_shared_auth_dir()
        .ok_or("WORKBUDDY_AI_AUTH_PATH_UNAVAILABLE")?;
    Ok(shared.join(AUTH_FILE_NAME))
}

fn decode(raw: &str, prepare: bool) -> Result<Value, String> {
    let value: Value = serde_json::from_str(raw).map_err(|error| error.to_string())?;
    if prepare && workbuddy_auth_crypto::contains_encrypted_wrapper(&value) {
        workbuddy_auth_crypto::prepare_international()?;
    }
    workbuddy_auth_crypto::decode_for_edition(&value, true)
}

pub fn load_session(account: &WorkbuddyAccount) -> Result<Value, String> {
    let raw = account
        .auth_raw
        .as_ref()
        .ok_or("WORKBUDDY_AI_MISSING_SESSION")?;
    if workbuddy_auth_crypto::contains_encrypted_wrapper(raw) {
        workbuddy_auth_crypto::prepare_international()?;
        return workbuddy_auth_crypto::decode_for_edition(raw, true);
    }
    Ok(raw.clone())
}

pub fn current_id() -> Result<Option<String>, String> {
    let path = auth_path()?;
    if workbuddy_account::workbuddy_logout_marker_path(&path).exists() {
        return Ok(None);
    }
    let Some(raw) = read_optional(&path)? else {
        return Ok(None);
    };
    let session: Value = serde_json::from_str(&raw).map_err(|error| error.to_string())?;
    let id = identity(&session)?;
    Ok(account_path(&id)?.is_file().then_some(id))
}

pub fn import_local() -> Result<WorkbuddyAccount, String> {
    let path = auth_path()?;
    let marker = workbuddy_account::workbuddy_logout_marker_path(&path);
    if marker.exists() {
        return Err("WORKBUDDY_AI_NO_LOCAL_LOGIN".into());
    }
    let raw = read_optional(&path)?.ok_or("WORKBUDDY_AI_NO_LOCAL_LOGIN")?;
    let session = decode(&raw, true)?;
    store_session(session)
}

pub(crate) const MISSING_APP_PATH: &str = "APP_PATH_NOT_FOUND:workbuddy_ai";

pub(crate) fn executable_at(path: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let bundle = if path.is_dir() {
            path
        } else {
            path.ancestors().nth(3)?
        };
        let executable = bundle.join("Contents/MacOS/Electron");
        if !executable.is_file() || (path != bundle && path != executable) {
            return None;
        }
        let info_plist = fs::read_to_string(bundle.join("Contents/Info.plist")).ok()?;
        return info_plist
            .contains("com.workbuddy.workbuddy-ai")
            .then_some(executable);
    }
    #[cfg(target_os = "windows")]
    {
        let executable = if path.is_dir() {
            path.join("WorkBuddyAI.exe")
        } else {
            path.to_owned()
        };
        return (executable.is_file()
            && executable
                .file_name()?
                .to_str()?
                .eq_ignore_ascii_case("WorkBuddyAI.exe"))
        .then_some(executable);
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = path;
        None
    }
}

pub(crate) fn detect_executable() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let system = PathBuf::from("/Applications/WorkBuddy AI.app");
        let user = dirs::home_dir().map(|home| home.join("Applications/WorkBuddy AI.app"));
        return std::iter::once(system)
            .chain(user)
            .find_map(|path| executable_at(&path));
    }
    #[cfg(target_os = "windows")]
    {
        let local =
            std::env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("Programs"));
        let system = ["ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(std::env::var_os);
        return local
            .into_iter()
            .chain(system.map(PathBuf::from))
            .find_map(|root| {
                [
                    r"WorkBuddy AI\WorkBuddyAI.exe",
                    r"workbuddy-ai\WorkBuddyAI.exe",
                    r"WorkBuddyAI\WorkBuddyAI.exe",
                ]
                .iter()
                .find_map(|rel| executable_at(&root.join(rel)))
            });
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    None
}

pub(crate) fn resolve_executable() -> Result<PathBuf, String> {
    let config = super::config::get_user_config();
    let path = config.workbuddy_ai_app_path.trim();
    if !path.is_empty() {
        return executable_at(Path::new(path)).ok_or_else(|| MISSING_APP_PATH.into());
    }
    detect_executable().ok_or_else(|| MISSING_APP_PATH.into())
}

pub fn launch_current() -> Result<(), String> {
    let _switch = SWITCH
        .try_lock()
        .map_err(|_| "WORKBUDDY_AI_SWITCH_IN_PROGRESS")?;
    launch(&resolve_executable()?)
}

fn launch(executable: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let bundle = executable
            .ancestors()
            .nth(3)
            .ok_or("WORKBUDDY_AI_APP_NOT_FOUND")?;
        let status = Command::new("/usr/bin/open")
            .arg("-a")
            .arg(bundle)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|error| error.to_string())?;
        if !status.success() {
            return Err("WORKBUDDY_AI_LAUNCH_FAILED".into());
        }
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        Command::new(executable)
            .creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| error.to_string())?;
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = executable;
        return Err("WORKBUDDY_AI_APP_NOT_FOUND".into());
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    Ok(())
}

#[cfg(target_os = "macos")]
fn stop(executable: &Path) -> Result<(), String> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_exe(UpdateKind::Always)
            .with_cmd(UpdateKind::Always),
    );
    for (pid, process) in system.processes() {
        if process.exe() == Some(executable)
            && !process.cmd().iter().skip(1).any(|arg| {
                let arg = arg.to_string_lossy();
                arg.ends_with("/daemon-app-server-entry.js")
                    || arg.contains("/app.asar.unpacked/cli/bin/")
            })
            && !process
                .cmd()
                .iter()
                .any(|arg| arg.to_string_lossy().starts_with("--type="))
        {
            super::process::close_pid(pid.as_u32(), 10)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn stop(executable: &Path) -> Result<(), String> {
    super::process::close_processes_by_exact_exe_paths(&[executable.to_path_buf()], 10).map(|_| ())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn stop(_executable: &Path) -> Result<(), String> {
    Ok(())
}

pub fn switch(id: &str) -> Result<(), String> {
    let _switch = SWITCH
        .try_lock()
        .map_err(|_| "WORKBUDDY_AI_SWITCH_IN_PROGRESS")?;
    let account = load(id)?;
    let session = account
        .auth_raw
        .as_ref()
        .ok_or("WORKBUDDY_AI_MISSING_SESSION")?
        .clone();
    let executable = resolve_executable().ok();
    if let Some(ref exe) = executable {
        if let Err(err) = stop(exe) {
            super::logger::log_warn(&format!(
                "[WorkBuddy AI] Could not stop running client before switch: {err}"
            ));
        }
    }
    let path = auth_path()?;
    let old = read_optional(&path)?;
    let encrypt = if let Some(raw) = old.as_deref() {
        let previous: Value = serde_json::from_str(raw).map_err(|error| error.to_string())?;
        let encrypted = workbuddy_auth_crypto::contains_encrypted_wrapper(&previous);
        if encrypted {
            decode(raw, true)?;
        }
        encrypted
    } else {
        false
    };
    let written = if encrypt {
        workbuddy_auth_crypto::encode_for_edition(&session, true)?
    } else {
        session
    };
    let content = serde_json::to_string_pretty(&written).map_err(|error| error.to_string())?;

    if super::config::get_user_config().workbuddy_ai_share_sessions_on_switch {
        if let Ok(runtime_dir) =
            super::workbuddy_session_transfer::get_default_workbuddy_ai_config_dir()
        {
            if let Err(err) =
                super::workbuddy_session_transfer::prepare_ai_account_switch(&runtime_dir, &account)
            {
                super::logger::log_warn(&format!(
                    "[WorkBuddy AI] Session merge failed during switch: {err}"
                ));
            }
        }
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    atomic_write::write_string_atomic(&path, &content)?;
    let marker = workbuddy_account::workbuddy_logout_marker_path(&path);
    if marker.exists() {
        let _ = fs::remove_file(&marker);
    }
    let _ = super::provider_current_state::set_current_account_id(PLATFORM, Some(id));
    if let Some(ref exe) = executable {
        if let Err(err) = launch(exe) {
            super::logger::log_warn(&format!("[WorkBuddy AI] Launch after switch failed: {err}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_distinguishes_personal_and_enterprise_accounts() {
        let personal = identity(&json!({ "account": { "uid": "u1" } })).unwrap();
        let enterprise =
            identity(&json!({ "account": { "uid": "u1", "enterpriseId": "ent-1" } })).unwrap();
        assert!(personal.starts_with("workbuddy_ai_"));
        assert_ne!(personal, enterprise);
        assert_eq!(personal.len(), "workbuddy_ai_".len() + 64);
    }

    #[test]
    fn rejects_invalid_account_ids() {
        assert!(account_path("workbuddy_ai_../bad").is_err());
        assert!(account_path("workbuddy_short").is_err());
    }
}
