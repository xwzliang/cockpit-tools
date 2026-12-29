use crate::models::Account;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const LEGACY_USER: &str = "antigravity";
const DESKTOP_FALLBACK_FILE: &str = "jetski-standalone-oauth-token";
const UNIFIED_SESSION_FILE: &str = "antigravity-unified-session";
const FILE_UNIFIED_SESSION_FILE: &str = "jetski-standalone-oauth-token-unified-session";
const CREDENTIAL_USER_SCOPE_FILE: &str = "credential-user-scope";

#[derive(serde::Serialize)]
struct AntigravityCredentialToken {
    access_token: String,
    token_type: String,
    refresh_token: String,
    expiry: String,
}

#[derive(serde::Serialize)]
struct AntigravityCredentialPayload {
    token: AntigravityCredentialToken,
    auth_method: String,
    id_token_email: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    id_token: Option<String>,
}

#[cfg(target_os = "windows")]
#[derive(Debug, serde::Deserialize)]
struct StoredAntigravityCredentialToken {
    access_token: Option<String>,
    refresh_token: Option<String>,
    token_type: Option<String>,
    expiry: Option<String>,
}

#[cfg(target_os = "windows")]
#[derive(Debug, serde::Deserialize)]
struct StoredAntigravityCredentialPayload {
    token: StoredAntigravityCredentialToken,
    auth_method: Option<String>,
}

#[cfg(target_os = "windows")]
#[derive(Debug, Clone)]
pub struct AntigravitySystemCredential {
    pub access_token: Option<String>,
    pub refresh_token: String,
    pub token_type: Option<String>,
    pub expiry: Option<String>,
    pub auth_method: Option<String>,
}

#[cfg(target_os = "windows")]
fn normalize_non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(target_os = "windows")]
fn normalize_antigravity_credential_secret(secret: &str) -> Result<String, String> {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return Err("Antigravity 系统凭据为空".to_string());
    }
    Ok(trimmed.to_string())
}

#[cfg(target_os = "windows")]
fn parse_antigravity_system_credential(
    secret: &str,
) -> Result<AntigravitySystemCredential, String> {
    let payload_json = normalize_antigravity_credential_secret(secret)?;
    let payload: StoredAntigravityCredentialPayload = serde_json::from_str(&payload_json)
        .map_err(|e| format!("解析 Antigravity 系统凭据失败: {}", e))?;
    let refresh_token = normalize_non_empty(payload.token.refresh_token.as_deref())
        .ok_or_else(|| "Antigravity 系统凭据缺少 refresh_token".to_string())?;

    Ok(AntigravitySystemCredential {
        access_token: normalize_non_empty(payload.token.access_token.as_deref()),
        refresh_token,
        token_type: normalize_non_empty(payload.token.token_type.as_deref()),
        expiry: normalize_non_empty(payload.token.expiry.as_deref()),
        auth_method: normalize_non_empty(payload.auth_method.as_deref()),
    })
}

pub(crate) fn build_antigravity_credential_payload(account: &Account) -> Result<String, String> {
    let expiry = chrono::DateTime::from_timestamp(account.token.expiry_timestamp, 0)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);

    serde_json::to_string(&AntigravityCredentialPayload {
        token: AntigravityCredentialToken {
            access_token: account.token.access_token.clone(),
            token_type: "Bearer".to_string(),
            refresh_token: account.token.refresh_token.clone(),
            expiry,
        },
        auth_method: "consumer".to_string(),
        id_token_email: account.email.trim().to_string(),
        id_token: account.token.id_token.clone(),
    })
    .map_err(|e| format!("序列化 Antigravity 系统凭据失败: {}", e))
}

fn write_secret_file_atomic(path: &Path, content: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("无法定位目标目录")?;
    fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {}", e))?;

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("credential");
    let temp_path = parent.join(format!(
        ".{}.tmp.{}.{}",
        file_name,
        std::process::id(),
        unique
    ));

    let write_result = (|| -> Result<(), String> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp_path)
            .map_err(|e| format!("创建凭据临时文件失败: {}", e))?;
        file.write_all(content)
            .map_err(|e| format!("写入凭据临时文件失败: {}", e))?;
        file.sync_all()
            .map_err(|e| format!("同步凭据临时文件失败: {}", e))?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("替换凭据文件失败: {}", err));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }

    Ok(())
}

fn read_optional_non_symlink_bytes(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(format!("拒绝操作符号链接文件: {}", path.display()))
        }
        Ok(meta) if !meta.is_file() => {
            Err(format!("目标路径不是普通文件: {}", path.display()))
        }
        Ok(_) => fs::read(path)
            .map(Some)
            .map_err(|e| format!("读取文件 {} 失败: {}", path.display(), e)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("读取文件元数据 {} 失败: {}", path.display(), err)),
    }
}

fn restore_file_if_matches(
    path: &Path,
    expected_current: Option<&[u8]>,
    previous: Option<&[u8]>,
) -> Result<(), String> {
    let observed = read_optional_non_symlink_bytes(path)?;
    if observed.as_deref() != expected_current {
        return Ok(());
    }
    match previous {
        Some(bytes) => write_secret_file_atomic(path, bytes),
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("回滚删除文件 {} 失败: {}", path.display(), err)),
        },
    }
}

/// Switches desktop account selectors to the legacy personal slot (`gemini`/`antigravity`),
/// writes the desktop fallback file, and commits the OS keyring entry last.
/// Any existing `antigravity-unified` keyring entry is left intact.
fn switch_personal_desktop_credentials(
    gemini_dir: &Path,
    profile_dir: Option<&Path>,
    payload_json: &str,
    write_system: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    let fallback_path = gemini_dir.join(DESKTOP_FALLBACK_FILE);
    let unified_marker = gemini_dir.join(UNIFIED_SESSION_FILE);
    let file_unified_marker = gemini_dir.join(FILE_UNIFIED_SESSION_FILE);
    let scope_path = profile_dir.map(|dir| dir.join(CREDENTIAL_USER_SCOPE_FILE));

    let mut rollback_entries: Vec<(std::path::PathBuf, Option<Vec<u8>>, Option<Vec<u8>>)> =
        Vec::new();

    let result = (|| -> Result<(), String> {
        // Check and snapshot all selectors before mutating anything.
        let previous_fallback = read_optional_non_symlink_bytes(&fallback_path)?;
        let mut removals = Vec::new();
        for path in [
            Some(&unified_marker),
            Some(&file_unified_marker),
            scope_path.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(bytes) = read_optional_non_symlink_bytes(path)? {
                removals.push((path.clone(), bytes));
            }
        }

        let payload_bytes = payload_json.as_bytes();
        write_secret_file_atomic(&fallback_path, payload_bytes)?;
        rollback_entries.push((
            fallback_path.clone(),
            Some(payload_bytes.to_vec()),
            previous_fallback,
        ));

        for (path, previous) in removals {
            match fs::remove_file(&path) {
                Ok(()) => {
                    crate::modules::logger::log_info(&format!(
                        "[Antigravity 2.0] 已清理统一会话状态文件: {}",
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or_default()
                    ));
                    rollback_entries.push((path, None, Some(previous)));
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(format!("清理 {} 失败: {}", path.display(), err));
                }
            }
        }

        write_system(payload_json)
    })();

    if let Err(mut error) = result {
        for (path, expected_current, previous) in rollback_entries.into_iter().rev() {
            if let Err(rollback_err) =
                restore_file_if_matches(&path, expected_current.as_deref(), previous.as_deref())
            {
                error.push_str(&format!(" (rollback: {})", rollback_err));
            }
        }
        return Err(error);
    }

    Ok(())
}

#[cfg(target_os = "macos")]
fn decode_macos_keychain_secret(raw: &str) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Antigravity Keychain 凭据为空".to_string());
    }
    if let Some(encoded) = trimmed.strip_prefix("go-keyring-base64:") {
        let decoded = STANDARD
            .decode(encoded)
            .map_err(|_| "Antigravity Keychain 凭据编码无效".to_string())?;
        return String::from_utf8(decoded)
            .map_err(|_| "Antigravity Keychain 凭据不是有效 UTF-8".to_string());
    }
    Ok(trimmed.to_string())
}

#[cfg(target_os = "macos")]
fn macos_keychain_item_exists(program: &std::ffi::OsStr, user: &str, timeout: std::time::Duration) -> Result<bool, String> {
    use std::process::Command;

    let mut command = Command::new(program);
    command.args(["find-generic-password", "-s", "gemini", "-a", user]);
    let output = crate::modules::process_timeout::output_with_timeout(&mut command, timeout)
        .map_err(|e| format!("查询 macOS Keychain 凭据状态失败: {}", e))?;
    if output.status.success() {
        Ok(true)
    } else if output.status.code() == Some(44) {
        Ok(false)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("查询 macOS Keychain 凭据状态失败: {}", stderr.trim()))
    }
}

#[cfg(target_os = "macos")]
fn read_macos_keychain_secret(program: &std::ffi::OsStr, user: &str, timeout: std::time::Duration) -> Result<Option<String>, String> {
    use std::process::Command;

    let mut command = Command::new(program);
    command.args(["find-generic-password", "-s", "gemini", "-a", user, "-w"]);
    let output = crate::modules::process_timeout::output_with_timeout(&mut command, timeout)
        .map_err(|e| format!("读取 macOS Keychain 凭据失败: {}", e))?;
    if output.status.success() {
        let text = String::from_utf8(output.stdout)
            .map_err(|_| "Antigravity Keychain 凭据不是有效 UTF-8".to_string())?;
        let trimmed = text.trim();
        return Ok((!trimmed.is_empty()).then(|| trimmed.to_string()));
    }
    if output.status.code() == Some(44) {
        return Ok(None);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!("读取 macOS Keychain 凭据失败: {}", stderr.trim()))
}

#[cfg(target_os = "macos")]
fn write_macos_keychain_payload(payload_json: &str) -> Result<(), String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use std::ffi::OsStr;
    use std::process::Command;
    use std::time::Duration;

    let program = OsStr::new("/usr/bin/security");
    let timeout = Duration::from_secs(15);
    let encoded_payload = STANDARD.encode(payload_json);
    let keychain_value = format!("go-keyring-base64:{}", encoded_payload);
    let exists = macos_keychain_item_exists(program, LEGACY_USER, timeout)?;

    let mut command = Command::new(program);
    command.arg("add-generic-password");
    if exists {
        // Preserve existing ACL when updating so macOS does not prompt on every switch.
        command.arg("-U");
    }
    command.args(["-s", "gemini", "-a", LEGACY_USER, "-w", &keychain_value]);
    if !exists {
        // Grant app access on first creation so Antigravity can read the new slot immediately.
        command.arg("-A");
    }

    let output = crate::modules::process_timeout::output_with_timeout(&mut command, timeout)
        .map_err(|e| format!("执行 macOS Keychain 写入命令失败: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("写入 macOS Keychain 失败: {}", stderr.trim()));
    }

    let observed = read_macos_keychain_secret(program, LEGACY_USER, timeout)?
        .ok_or_else(|| "写入 macOS Keychain 后未读取到凭据".to_string())?;
    let observed_json = decode_macos_keychain_secret(&observed)?;
    if observed_json != payload_json {
        return Err("写入 macOS Keychain 后校验不一致，可能存在并发登录".to_string());
    }
    Ok(())
}

fn write_system_credential_payload(payload_json: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        write_macos_keychain_payload(payload_json)?;
    }

    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use std::ptr;

        #[repr(C)]
        struct FileTime {
            dw_low_date_time: u32,
            dw_high_date_time: u32,
        }

        #[repr(C)]
        struct CredentialW {
            flags: u32,
            cred_type: u32,
            target_name: *const u16,
            comment: *const u16,
            last_written: FileTime,
            credential_blob_size: u32,
            credential_blob: *const u8,
            persist: u32,
            attribute_count: u32,
            attributes: *const std::ffi::c_void,
            target_alias: *const u16,
            user_name: *const u16,
        }

        #[link(name = "advapi32")]
        extern "system" {
            fn CredDeleteW(target_name: *const u16, type_: u32, flags: u32) -> i32;
            fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
        }

        const CRED_TYPE_GENERIC: u32 = 1;
        const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;

        let target_wide: Vec<u16> = OsStr::new("gemini:antigravity")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let user_wide: Vec<u16> = OsStr::new(LEGACY_USER)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let secret = payload_json.as_bytes();

        let credential = CredentialW {
            flags: 0,
            cred_type: CRED_TYPE_GENERIC,
            target_name: target_wide.as_ptr(),
            comment: ptr::null(),
            last_written: FileTime {
                dw_low_date_time: 0,
                dw_high_date_time: 0,
            },
            credential_blob_size: secret.len() as u32,
            credential_blob: secret.as_ptr(),
            persist: CRED_PERSIST_LOCAL_MACHINE,
            attribute_count: 0,
            attributes: ptr::null(),
            target_alias: ptr::null(),
            user_name: user_wide.as_ptr(),
        };

        unsafe {
            let _ = CredDeleteW(target_wide.as_ptr(), CRED_TYPE_GENERIC, 0);
            if CredWriteW(&credential, 0) == 0 {
                return Err(format!(
                    "写入 Windows Credential Manager 失败: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let mut child = Command::new("secret-tool")
            .args([
                "store",
                "--label=gemini",
                "service",
                "gemini",
                "username",
                LEGACY_USER,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("启动 Linux secret-tool 失败: {}", e))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(payload_json.as_bytes())
                .map_err(|e| format!("写入 Linux secret-tool 输入失败: {}", e))?;
        }

        let output = child
            .wait_with_output()
            .map_err(|e| format!("等待 Linux secret-tool 失败: {}", e))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("Linux secret-tool 写入失败: {}", stderr.trim()));
        }
    }

    Ok(())
}

pub fn write_antigravity_system_credential(account: &Account) -> Result<(), String> {
    let payload_json = build_antigravity_credential_payload(account)?;
    let home = dirs::home_dir().ok_or("无法获取 Home 目录")?;
    let gemini_dir = home.join(".gemini");
    let profile_dir = crate::modules::antigravity_paths::legacy_default_user_data_dir().ok();

    crate::modules::logger::log_info(&format!(
        "[Antigravity 2.0] 写入系统凭据: {}",
        account.email
    ));

    switch_personal_desktop_credentials(
        &gemini_dir,
        profile_dir.as_deref(),
        &payload_json,
        write_system_credential_payload,
    )?;

    crate::modules::logger::log_info("[Antigravity 2.0] 系统凭据写入完成");
    Ok(())
}

#[cfg(target_os = "windows")]
fn read_antigravity_system_credential_secret() -> Result<Option<String>, String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    #[repr(C)]
    struct FileTime {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    #[repr(C)]
    struct CredentialW {
        flags: u32,
        cred_type: u32,
        target_name: *const u16,
        comment: *const u16,
        last_written: FileTime,
        credential_blob_size: u32,
        credential_blob: *const u8,
        persist: u32,
        attribute_count: u32,
        attributes: *const std::ffi::c_void,
        target_alias: *const u16,
        user_name: *const u16,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn CredReadW(
            target_name: *const u16,
            type_: u32,
            flags: u32,
            credential: *mut *mut CredentialW,
        ) -> i32;
        fn CredFree(buffer: *mut std::ffi::c_void);
    }

    const CRED_TYPE_GENERIC: u32 = 1;
    const ERROR_NOT_FOUND: i32 = 1168;

    let target_wide: Vec<u16> = OsStr::new("gemini:antigravity")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut credential_ptr: *mut CredentialW = ptr::null_mut();

    unsafe {
        if CredReadW(
            target_wide.as_ptr(),
            CRED_TYPE_GENERIC,
            0,
            &mut credential_ptr,
        ) == 0
        {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_NOT_FOUND) {
                return Ok(None);
            }
            return Err(format!(
                "读取 Windows Credential Manager Antigravity 凭据失败: {}",
                error
            ));
        }

        if credential_ptr.is_null() {
            return Ok(None);
        }

        let credential = &*credential_ptr;
        let secret = if credential.credential_blob.is_null() || credential.credential_blob_size == 0
        {
            String::new()
        } else {
            let bytes = std::slice::from_raw_parts(
                credential.credential_blob,
                credential.credential_blob_size as usize,
            );
            String::from_utf8_lossy(bytes).trim().to_string()
        };
        CredFree(credential_ptr.cast());

        if secret.is_empty() {
            Ok(None)
        } else {
            Ok(Some(secret))
        }
    }
}

#[cfg(target_os = "windows")]
pub fn read_antigravity_system_credential() -> Result<Option<AntigravitySystemCredential>, String> {
    let Some(secret) = read_antigravity_system_credential_secret()? else {
        return Ok(None);
    };
    parse_antigravity_system_credential(&secret).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Account, TokenData};

    fn make_temp_dir(prefix: &str) -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("{}_{}_{}", prefix, std::process::id(), unique));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn payload_includes_trimmed_email_and_optional_id_token() {
        let token = TokenData::new(
            "access".to_string(),
            "refresh".to_string(),
            3600,
            Some("user@example.test".to_string()),
            None,
            None,
        )
        .with_oauth_metadata(None, Some("header.payload.sig".to_string()));
        let account = Account::new("id-1".to_string(), " user@example.test ".to_string(), token);
        let parsed: serde_json::Value =
            serde_json::from_str(&build_antigravity_credential_payload(&account).unwrap()).unwrap();
        assert_eq!(parsed["id_token_email"], "user@example.test");
        assert_eq!(parsed["id_token"], "header.payload.sig");
        assert_eq!(parsed["auth_method"], "consumer");
        assert_eq!(parsed["token"]["refresh_token"], "refresh");
    }

    #[test]
    fn personal_switch_clears_unified_selectors_and_writes_fallback() {
        let root = make_temp_dir("ag_cred_switch");
        let gemini = root.join("gemini");
        let profile = root.join("profile");
        fs::create_dir_all(&gemini).unwrap();
        fs::create_dir_all(&profile).unwrap();

        let unified_marker = gemini.join(UNIFIED_SESSION_FILE);
        let file_marker = gemini.join(FILE_UNIFIED_SESSION_FILE);
        let scope = profile.join(CREDENTIAL_USER_SCOPE_FILE);
        let fallback = gemini.join(DESKTOP_FALLBACK_FILE);
        fs::write(&unified_marker, "").unwrap();
        fs::write(&file_marker, "").unwrap();
        fs::write(&scope, "u1234567890abcdef").unwrap();
        fs::write(&fallback, r#"{"token":{"refresh_token":"old"}}"#).unwrap();

        let payload = r#"{"token":{"refresh_token":"new"},"auth_method":"consumer"}"#;
        let mut system_value = None;
        switch_personal_desktop_credentials(&gemini, Some(&profile), payload, |written| {
            // Selectors must already be cleared before committing the system credential.
            assert!(!unified_marker.exists());
            assert!(!file_marker.exists());
            assert!(!scope.exists());
            system_value = Some(written.to_string());
            Ok(())
        })
        .unwrap();

        assert_eq!(system_value.as_deref(), Some(payload));
        assert_eq!(fs::read_to_string(&fallback).unwrap(), payload);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&fallback).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(!fallback.with_extension("bak").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn personal_switch_rolls_back_selectors_on_system_write_failure() {
        let root = make_temp_dir("ag_cred_rollback");
        let gemini = root.join("gemini");
        let profile = root.join("profile");
        fs::create_dir_all(&gemini).unwrap();
        fs::create_dir_all(&profile).unwrap();

        let unified_marker = gemini.join(UNIFIED_SESSION_FILE);
        let scope = profile.join(CREDENTIAL_USER_SCOPE_FILE);
        let fallback = gemini.join(DESKTOP_FALLBACK_FILE);
        fs::write(&unified_marker, "marker").unwrap();
        fs::write(&scope, "u1234567890abcdef").unwrap();
        fs::write(&fallback, "old-fallback").unwrap();

        let err = switch_personal_desktop_credentials(
            &gemini,
            Some(&profile),
            "new-payload",
            |_| Err("keychain denied".to_string()),
        )
        .unwrap_err();
        assert!(err.contains("keychain denied"));
        assert_eq!(fs::read_to_string(&unified_marker).unwrap(), "marker");
        assert_eq!(fs::read_to_string(&scope).unwrap(), "u1234567890abcdef");
        assert_eq!(fs::read_to_string(&fallback).unwrap(), "old-fallback");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rollback_preserves_concurrent_external_write() {
        let root = make_temp_dir("ag_cred_race");
        let gemini = root.join("gemini");
        let profile = root.join("profile");
        fs::create_dir_all(&gemini).unwrap();
        fs::create_dir_all(&profile).unwrap();

        let scope = profile.join(CREDENTIAL_USER_SCOPE_FILE);
        fs::write(&scope, "old-scope").unwrap();

        let err = switch_personal_desktop_credentials(
            &gemini,
            Some(&profile),
            "new-payload",
            |_| {
                fs::write(&scope, "external-scope").unwrap();
                Err("keychain failed".to_string())
            },
        )
        .unwrap_err();
        assert!(err.contains("keychain failed"));
        assert_eq!(fs::read_to_string(&scope).unwrap(), "external-scope");
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn personal_switch_refuses_symlink_selector() {
        let root = make_temp_dir("ag_cred_symlink");
        let gemini = root.join("gemini");
        let profile = root.join("profile");
        fs::create_dir_all(&gemini).unwrap();
        fs::create_dir_all(&profile).unwrap();
        let target = root.join("target");
        fs::write(&target, "keep").unwrap();
        std::os::unix::fs::symlink(&target, profile.join(CREDENTIAL_USER_SCOPE_FILE)).unwrap();

        let err = switch_personal_desktop_credentials(
            &gemini,
            Some(&profile),
            "new-payload",
            |_| panic!("system write must not run"),
        )
        .unwrap_err();
        assert!(err.contains("符号链接"));
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
        let _ = fs::remove_dir_all(root);
    }
}
