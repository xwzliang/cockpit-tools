use crate::models::codex::CodexAccount;
use crate::models::ssh_server::{
    AntigravitySshAccountMode, SshAntigravitySyncResult, SshAntigravitySyncStatus, SshAuthConfig,
    SshCodexSyncResult, SshCodexSyncStatus, SshServer, SshServerStore, SshWorkbuddySyncResult,
    SshWorkbuddySyncStatus,
};
use crate::models::workbuddy::WorkbuddyAccount;
use crate::models::Account;
use crate::modules::{
    account, atomic_write, codex_account, logger, workbuddy_account, workbuddy_ai_account,
    workbuddy_auth_crypto,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::timeout;
use uuid::Uuid;

const SSH_SERVERS_FILE: &str = "ssh_servers.json";
const STORE_VERSION: &str = "2";
/// TCP/SSH 握手超时（传给 OpenSSH ConnectTimeout）
const CONNECTION_TIMEOUT_SECS: u64 = 12;
/// 测连整段命令墙钟超时
const TEST_COMMAND_TIMEOUT_SECS: u64 = 20;
/// 读写同步脚本墙钟超时
const SYNC_TIMEOUT_SECS: u64 = 45;
/// 远端 app-server reload 墙钟超时；失败必须反映在同步结果中。
const APP_SERVER_RELOAD_TIMEOUT_SECS: u64 = 20;
const CODEX_SSH_REFRESH_LEAD_SECONDS: i64 = 30 * 60;
static CODEX_SYNC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshServerList {
    pub selected_server_id: Option<String>,
    pub selected_antigravity_server_id: Option<String>,
    #[serde(default)]
    pub selected_workbuddy_server_id: Option<String>,
    #[serde(default)]
    pub selected_workbuddy_ai_server_id: Option<String>,
    pub servers: Vec<SshServer>,
}

/// Only enumerate aliases; OpenSSH itself resolves connection settings at use time.
pub fn list_ssh_config_hosts() -> Result<Vec<String>, String> {
    let home = dirs::home_dir().ok_or("Unable to locate the user home directory")?;
    let mut aliases = std::collections::BTreeSet::new();
    let mut visited = std::collections::HashSet::new();
    collect_ssh_config_hosts(&home.join(".ssh/config"), &home.join(".ssh"), &home, &mut visited, &mut aliases)?;
    #[cfg(unix)]
    collect_ssh_config_hosts(std::path::Path::new("/etc/ssh/ssh_config"), std::path::Path::new("/etc/ssh"), &home, &mut visited, &mut aliases)?;
    Ok(aliases.into_iter().collect())
}

fn ssh_config_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escaped = false;
    for ch in line.chars() {
        if escaped { word.push(ch); escaped = false; continue; }
        if ch == '\\' && quote != Some('\'') { escaped = true; continue; }
        if let Some(current) = quote {
            if ch == current { quote = None; } else { word.push(ch); }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch == '#' {
            break;
        } else if ch.is_whitespace() {
            if !word.is_empty() { words.push(std::mem::take(&mut word)); }
        } else { word.push(ch); }
    }
    if !word.is_empty() { words.push(word); }
    words
}

fn collect_ssh_config_hosts(
    path: &std::path::Path, base: &std::path::Path, home: &std::path::Path,
    visited: &mut std::collections::HashSet<PathBuf>,
    aliases: &mut std::collections::BTreeSet<String>,
) -> Result<(), String> {
    if !path.is_file() { return Ok(()); }
    let canonical = std::fs::canonicalize(path).map_err(|err| err.to_string())?;
    if !visited.insert(canonical) { return Ok(()); }
    if visited.len() > 256 { return Err("SSH config includes too many files".to_string()); }
    let config = std::fs::read_to_string(path).map_err(|err| format!("Unable to read SSH config {}: {}", path.display(), err))?;
    for line in config.lines() {
        let line = line.trim();
        let Some(separator) = line.find(|ch: char| ch.is_whitespace() || ch == '=') else { continue; };
        let keyword = &line[..separator];
        let values = ssh_config_words(line[separator..].trim_start().trim_start_matches('=').trim_start());
        if keyword.eq_ignore_ascii_case("host") {
            for alias in values {
                if !alias.chars().any(|ch| matches!(ch, '*' | '?' | '!') || ch.is_whitespace())
                    && !alias.starts_with('-') && !contains_control_separator(&alias) {
                    aliases.insert(alias);
                }
            }
        } else if keyword.eq_ignore_ascii_case("include") {
            for pattern in values {
                let expanded = if let Some(suffix) = pattern.strip_prefix("~/") {
                    home.join(suffix)
                } else if std::path::Path::new(&pattern).is_absolute() {
                    PathBuf::from(pattern)
                } else { base.join(pattern) };
                let paths = glob::glob(&expanded.to_string_lossy()).map_err(|err| err.to_string())?;
                for included in paths {
                    let included = included.map_err(|err| err.to_string())?;
                    collect_ssh_config_hosts(&included, base, home, visited, aliases)?;
                }
            }
        }
    }
    Ok(())
}

pub fn remote_python_with_home(script: &str, variable: &str, home: &str) -> String {
    let home = serde_json::to_string(home).expect("serialize remote home");
    format!("import os\nos.environ[{variable:?}] = os.path.expanduser({home})\n{script}")
}

fn now_timestamp() -> i64 {
    chrono::Utc::now().timestamp()
}

fn store_path() -> Result<PathBuf, String> {
    Ok(account::get_data_dir()?.join(SSH_SERVERS_FILE))
}

fn default_codex_home() -> String {
    "~/.codex".to_string()
}

fn default_antigravity_home() -> String {
    "~/.gemini".to_string()
}

fn contains_control_separator(value: &str) -> bool {
    value.contains('\n') || value.contains('\r') || value.contains('\0')
}

fn normalize_text(value: &str) -> String {
    value.trim().to_string()
}

fn sanitize_error(error: impl ToString) -> String {
    let mut value = error.to_string();
    for marker in [
        "OPENAI_API_KEY",
        "access_token",
        "refresh_token",
        "id_token",
    ] {
        value = redact_secret_values(&value, marker);
    }
    value
}

fn redact_secret_values(value: &str, marker: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut remaining = value;
    while let Some(index) = remaining.find(marker) {
        let (before, matched_and_after) = remaining.split_at(index);
        output.push_str(before);
        output.push_str(marker);

        let after_marker = &matched_and_after[marker.len()..];
        let Some((delimiter_end, quote)) = secret_value_start(after_marker) else {
            remaining = after_marker;
            continue;
        };
        output.push_str(&after_marker[..delimiter_end]);

        let value_start = delimiter_end;
        let value_end = secret_value_end(&after_marker[value_start..], quote);
        output.push_str("[redacted]");
        remaining = &after_marker[value_start + value_end..];
    }
    output.push_str(remaining);
    output
}

fn secret_value_start(value: &str) -> Option<(usize, Option<char>)> {
    let mut chars = value.char_indices().peekable();
    let mut end = 0;
    while let Some((index, ch)) = chars.peek().copied() {
        if ch.is_whitespace() || ch == '"' || ch == '\'' {
            end = index + ch.len_utf8();
            chars.next();
        } else {
            break;
        }
    }
    let (_, delimiter) = chars.next()?;
    if delimiter != '=' && delimiter != ':' {
        return None;
    }
    end += delimiter.len_utf8();
    while let Some((index, ch)) = chars.peek().copied() {
        if ch.is_whitespace() {
            end = index + ch.len_utf8();
            chars.next();
        } else {
            break;
        }
    }
    if let Some((index, quote @ ('"' | '\''))) = chars.peek().copied() {
        return Some((index + quote.len_utf8(), Some(quote)));
    }
    Some((end, None))
}

fn secret_value_end(value: &str, quote: Option<char>) -> usize {
    match quote {
        Some(quote) => value.find(quote).unwrap_or(value.len()),
        None => value
            .find(|ch: char| ch.is_whitespace() || ch == ',' || ch == ';' || ch == '}')
            .unwrap_or(value.len()),
    }
}

fn validate_server(server: &SshServer) -> Result<(), String> {
    if server.name.trim().is_empty() {
        return Err("SSH server name is required".to_string());
    }
    for (label, value) in [
        ("host", server.host.as_str()),
        ("username", server.username.as_str()),
        ("codex_home", server.codex_home.as_str()),
        ("antigravity_home", server.antigravity_home.as_str()),
    ] {
        if value.trim().is_empty() && !(label == "username" && matches!(server.auth, SshAuthConfig::SshConfig)) {
            return Err(format!("SSH server {} is required", label));
        }
        if contains_control_separator(value) {
            return Err(format!(
                "SSH server {} contains unsupported characters",
                label
            ));
        }
    }
    if contains_control_separator(&server.workbuddy_home) {
        return Err("SSH server workbuddy_home contains unsupported characters".to_string());
    }
    if contains_control_separator(&server.workbuddy_ai_home) {
        return Err("SSH server workbuddy_ai_home contains unsupported characters".to_string());
    }
    if server.host.starts_with('-') || server.host.chars().any(char::is_whitespace) {
        return Err("SSH host must be a hostname or SSH config alias".to_string());
    }
    if server.port == 0 {
        return Err("SSH server port must be between 1 and 65535".to_string());
    }
    match &server.auth {
        SshAuthConfig::Agent | SshAuthConfig::SshConfig => {}
        SshAuthConfig::PrivateKeyFile { path } => {
            if path.trim().is_empty() {
                return Err("SSH private key path is required".to_string());
            }
            if contains_control_separator(path) {
                return Err("SSH private key path contains unsupported characters".to_string());
            }
        }
    }
    Ok(())
}

fn normalize_server(
    mut server: SshServer,
    existing: Option<&SshServer>,
) -> Result<SshServer, String> {
    let now = now_timestamp();
    if server.id.trim().is_empty() {
        server.id = Uuid::new_v4().to_string();
    } else {
        server.id = normalize_text(&server.id);
    }
    server.name = normalize_text(&server.name);
    server.host = normalize_text(&server.host);
    server.username = normalize_text(&server.username);
    server.codex_home = normalize_text(&server.codex_home);
    if server.codex_home.is_empty() {
        server.codex_home = default_codex_home();
    }
    server.antigravity_home = normalize_text(&server.antigravity_home);
    if server.antigravity_home.is_empty() {
        server.antigravity_home = default_antigravity_home();
    }
    server.workbuddy_home = normalize_text(&server.workbuddy_home);
    server.workbuddy_ai_home = normalize_text(&server.workbuddy_ai_home);
    if server.port == 0 {
        server.port = 22;
    }
    if server.created_at <= 0 {
        server.created_at = existing.map(|item| item.created_at).unwrap_or(now);
    }
    server.updated_at = now;
    if let Some(existing) = existing {
        if server.antigravity_account_policy.is_none() {
            server.antigravity_account_policy = existing.antigravity_account_policy.clone();
        }
        if server.last_sync.is_none() {
            server.last_sync = existing.last_sync.clone();
        }
        if server.last_antigravity_sync.is_none() {
            server.last_antigravity_sync = existing.last_antigravity_sync.clone();
        }
        if server.last_workbuddy_sync.is_none() {
            server.last_workbuddy_sync = existing.last_workbuddy_sync.clone();
        }
        if server.last_workbuddy_ai_sync.is_none() {
            server.last_workbuddy_ai_sync = existing.last_workbuddy_ai_sync.clone();
        }
    }
    if let Some(policy) = &server.antigravity_account_policy {
        if !(0..=99).contains(&policy.quota_threshold) {
            return Err("Remote quota threshold must be between 0 and 99".into());
        }
    }
    validate_server(&server)?;
    Ok(server)
}

pub fn load_store() -> Result<SshServerStore, String> {
    let path = store_path()?;
    if !path.exists() {
        return Ok(SshServerStore::default());
    }
    let content = std::fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read SSH servers store: {}", e))?;
    let mut store: SshServerStore = atomic_write::parse_json_with_auto_restore(&path, &content)
        .map_err(|e| format!("Failed to parse SSH servers store: {}", e))?;
    if store.version.trim().is_empty() {
        store.version = STORE_VERSION.to_string();
    }
    for server in &mut store.servers {
        if server.antigravity_home.trim().is_empty() {
            server.antigravity_home = default_antigravity_home();
        }
        if server.codex_home.trim().is_empty() {
            server.codex_home = default_codex_home();
        }
    }
    if let Some(selected_id) = store.selected_server_id.clone() {
        if !store.servers.iter().any(|server| server.id == selected_id) {
            store.selected_server_id = None;
        }
    }
    if store.version != STORE_VERSION {
        // Preserve the legacy selection for each enabled platform; recover a unique
        // enabled host if the other platform displaced the shared selection.
        store.selected_antigravity_server_id = migrate_selection(&store, true);
        store.selected_server_id = migrate_selection(&store, false);
        store.version = STORE_VERSION.to_string();
        save_store(&store)?;
    }
    Ok(store)
}

fn migrate_selection(store: &SshServerStore, antigravity: bool) -> Option<String> {
    let enabled = |server: &&SshServer| if antigravity { server.sync_on_antigravity_switch } else { server.sync_on_codex_switch };
    if let Some(server) = store.servers.iter().find(|s| Some(&s.id) == store.selected_server_id.as_ref()).filter(enabled) {
        return Some(server.id.clone());
    }
    let mut candidates = store.servers.iter().filter(enabled);
    let first = candidates.next()?;
    if candidates.next().is_none() { Some(first.id.clone()) } else { None }
}

fn save_store(store: &SshServerStore) -> Result<(), String> {
    let path = store_path()?;
    let content = serde_json::to_string_pretty(store)
        .map_err(|e| format!("Failed to serialize SSH servers store: {}", e))?;
    atomic_write::write_string_atomic(&path, &content)
}

pub fn list_servers() -> Result<SshServerList, String> {
    let store = load_store()?;
    Ok(SshServerList {
        selected_server_id: store.selected_server_id,
        selected_antigravity_server_id: store.selected_antigravity_server_id,
        selected_workbuddy_server_id: store.selected_workbuddy_server_id,
        selected_workbuddy_ai_server_id: store.selected_workbuddy_ai_server_id,
        servers: store.servers,
    })
}

pub fn upsert_server(server: SshServer) -> Result<SshServerList, String> {
    let mut store = load_store()?;
    store.version = STORE_VERSION.to_string();
    let existing_index = store.servers.iter().position(|item| item.id == server.id);
    let existing = existing_index.and_then(|index| store.servers.get(index));
    let server = normalize_server(server, existing)?;
    if let Some(index) = existing_index {
        store.servers[index] = server;
    } else {
        store.servers.push(server);
    }
    save_store(&store)?;
    list_servers()
}

pub fn delete_server(server_id: &str) -> Result<SshServerList, String> {
    let mut store = load_store()?;
    let server_id = server_id.trim();
    store.servers.retain(|server| server.id != server_id);
    if store.selected_antigravity_server_id.as_deref() == Some(server_id) { store.selected_antigravity_server_id = None; }
    if store.selected_workbuddy_server_id.as_deref() == Some(server_id) { store.selected_workbuddy_server_id = None; }
    if store.selected_workbuddy_ai_server_id.as_deref() == Some(server_id) { store.selected_workbuddy_ai_server_id = None; }
    if store.selected_server_id.as_deref() == Some(server_id) {
        store.selected_server_id = None;
    }
    save_store(&store)?;
    list_servers()
}

pub fn select_server(server_id: Option<String>, platform: Option<String>) -> Result<SshServerList, String> {
    let mut store = load_store()?;
    let selected = server_id.and_then(|value| {
        let trimmed = value.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    });
    if let Some(selected_id) = selected.as_deref() {
        if !store.servers.iter().any(|server| server.id == selected_id) {
            return Err(format!("SSH server not found: {}", selected_id));
        }
    }
    match platform.as_deref().unwrap_or("codex") {
        "codex" => store.selected_server_id = selected,
        "antigravity" => store.selected_antigravity_server_id = selected,
        "workbuddy" => store.selected_workbuddy_server_id = selected,
        "workbuddy_ai" | "workbuddy-ai" => store.selected_workbuddy_ai_server_id = selected,
        other => return Err(format!("Unknown SSH platform: {}", other)),
    }
    save_store(&store)?;
    list_servers()
}

fn selected_server_from_store(store: &SshServerStore) -> Option<SshServer> {
    let selected_id = store.selected_server_id.as_deref()?;
    store
        .servers
        .iter()
        .find(|server| server.id == selected_id)
        .cloned()
}

/// OpenSSH 参数：非交互、握手超时与私钥 IdentitiesOnly，避免 agent 里一堆 key 拖慢/超时。
fn build_ssh_args(server: &SshServer, connect_timeout_secs: u64) -> Vec<String> {
    let connect_timeout = connect_timeout_secs.clamp(3, 30);
    let mut args = vec![
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "NumberOfPasswordPrompts=0".to_string(),
        "-o".to_string(),
        format!("ConnectTimeout={}", connect_timeout),
        "-o".to_string(),
        "ServerAliveInterval=5".to_string(),
        "-o".to_string(),
        "ServerAliveCountMax=2".to_string(),
    ];
    if !matches!(server.auth, SshAuthConfig::SshConfig) {
        args.extend(["-p".to_string(), server.port.to_string()]);
    }
    if let SshAuthConfig::PrivateKeyFile { path } = &server.auth {
        // 与手动 `ssh -o IdentitiesOnly=yes -i key` 对齐：只用指定私钥，不试 agent 其它身份
        args.push("-o".to_string());
        args.push("IdentitiesOnly=yes".to_string());
        args.push("-i".to_string());
        args.push(path.clone());
    }
    // Pass the original alias unchanged: OpenSSH resolves HostName, User, Port,
    // IdentityFile, Include, ProxyJump and other options from its config.
    args.push(if matches!(server.auth, SshAuthConfig::SshConfig) {
        server.host.clone()
    } else {
        format!("{}@{}", server.username, server.host)
    });
    args
}

pub async fn run_ssh(
    server: &SshServer,
    timeout_secs: u64,
    remote_args: &[&str],
    stdin_payload: Option<String>,
) -> Result<String, String> {
    // 握手超时与整段墙钟分开：ConnectTimeout 用连接上限，命令本身可更长
    let connect_timeout = CONNECTION_TIMEOUT_SECS.min(timeout_secs);
    let mut command = Command::new("ssh");
    command.args(build_ssh_args(server, connect_timeout));
    command.args(remote_args);
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    if stdin_payload.is_some() {
        command.stdin(Stdio::piped());
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = command
        .spawn()
        .map_err(|e| format!("ssh_binary_missing: {}", e))?;
    if let Some(payload) = stdin_payload {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "ssh_connection_failed: stdin unavailable".to_string())?;
        stdin
            .write_all(payload.as_bytes())
            .await
            .map_err(|e| format!("ssh_connection_failed: {}", e))?;
        // 尽快关闭 stdin，避免远端 sh -s 一直等 EOF
        drop(stdin);
    }

    let output = timeout(Duration::from_secs(timeout_secs), child.wait_with_output())
        .await
        .map_err(|_| "ssh_connection_failed: SSH command timed out".to_string())?
        .map_err(|e| format!("ssh_connection_failed: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let category = if stderr.to_ascii_lowercase().contains("permission denied") {
            "ssh_auth_failed"
        } else {
            "ssh_connection_failed"
        };
        return Err(format!(
            "{}: {}",
            category,
            sanitize_error(if stderr.is_empty() {
                format!("exit status {}", output.status)
            } else {
                stderr
            })
        ));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

pub async fn test_connection(server_id: &str) -> Result<String, String> {
    let store = load_store()?;
    let server = store
        .servers
        .iter()
        .find(|server| server.id == server_id)
        .cloned()
        .ok_or_else(|| format!("SSH server not found: {}", server_id))?;
    let output = run_ssh(
        &server,
        TEST_COMMAND_TIMEOUT_SECS,
        &["printf", "cockpit-tools-ssh-ok"],
        None,
    )
    .await?;
    if output.trim() == "cockpit-tools-ssh-ok" {
        Ok(output)
    } else {
        Err("ssh_connection_failed: unexpected SSH test output".to_string())
    }
}

fn read_remote_config_script() -> &'static str {
    r#"set -eu
codex_home=$1
case "$codex_home" in
  "~") codex_home="$HOME" ;;
  "~/"*) codex_home="$HOME/${codex_home#??}" ;;
esac
target="$codex_home/config.toml"
if [ -f "$target" ]; then
  printf '__COCKPIT_EXISTS__\n'
  cat "$target"
elif [ -e "$target" ]; then
  printf 'config.toml is not a regular file\n' >&2
  exit 3
else
  printf '__COCKPIT_MISSING__\n'
fi
"#
}

async fn read_remote_config_toml(server: &SshServer) -> Result<Option<String>, String> {
    let script = read_remote_config_script();
    let output = run_ssh(
        server,
        SYNC_TIMEOUT_SECS,
        &["sh", "-s", "--", &server.codex_home],
        Some(script.to_string()),
    )
    .await
    .map_err(|e| format!("ssh_remote_read_failed: {}", sanitize_error(e)))?;
    if let Some(rest) = output.strip_prefix("__COCKPIT_EXISTS__\n") {
        return Ok(Some(rest.to_string()));
    }
    if output.trim() == "__COCKPIT_MISSING__" {
        return Ok(None);
    }
    Err("ssh_remote_read_failed: unexpected remote read response".to_string())
}

fn build_codex_upload_script(bundle: &codex_account::CodexAccountProjectionBundle) -> String {
    let mut payload = String::new();
    for file in &bundle.files {
        payload.push_str(&format!(
            "{}\t{:o}\t{}\t{}\n",
            file.relative_path,
            file.mode,
            file.sha256,
            STANDARD.encode(file.content.as_bytes())
        ));
    }
    format!(
        r#"set -eu
codex_home=$1
case "$codex_home" in
  "~") codex_home="$HOME" ;;
  "~/"*) codex_home="$HOME/${{codex_home#??}}" ;;
esac
mkdir -p "$codex_home"
chmod 700 "$codex_home" 2>/dev/null || true
tmp_dir="$codex_home/.cockpit-codex-sync.$$"
rm -rf "$tmp_dir"
mkdir -p "$tmp_dir"
cleanup() {{ rm -rf "$tmp_dir"; }}
trap cleanup EXIT INT TERM
cat <<'__COCKPIT_CODEX_PAYLOAD__' | while IFS='	' read -r rel mode expected encoded; do
{payload}__COCKPIT_CODEX_PAYLOAD__
  [ -n "$rel" ] || continue
  case "$rel" in
    auth.json|config.toml|.cockpit_codex_auth.json) ;;
    *) printf 'invalid relative path: %s\n' "$rel" >&2; exit 4 ;;
  esac
  tmp="$tmp_dir/$rel"
  target="$codex_home/$rel"
  if ! printf '%s' "$encoded" | base64 -d > "$tmp" 2>/dev/null; then
    printf '%s' "$encoded" | base64 -D > "$tmp"
  fi
  chmod "$mode" "$tmp" 2>/dev/null || true
  mv "$tmp" "$target"
  chmod "$mode" "$target" 2>/dev/null || true
  if command -v sha256sum >/dev/null 2>&1; then
    hash_output="$(sha256sum "$target")"
  else
    hash_output="$(shasum -a 256 "$target")"
  fi
  actual="$(printf '%s\n' "$hash_output" | awk '{{print $1}}')"
  if [ "$actual" != "$expected" ]; then
    printf 'hash mismatch for %s\n' "$rel" >&2
    exit 5
  fi
  printf '%s\t%s\n' "$rel" "$actual"
done
"#
    )
}

async fn upload_and_verify_bundle(
    server: &SshServer,
    bundle: &codex_account::CodexAccountProjectionBundle,
) -> Result<(), String> {
    let script = build_codex_upload_script(bundle);
    let output = run_ssh(
        server,
        SYNC_TIMEOUT_SECS,
        &["sh", "-s", "--", &server.codex_home],
        Some(script),
    )
    .await
    .map_err(|e| format!("ssh_remote_write_failed: {}", sanitize_error(e)))?;

    for file in &bundle.files {
        let verified = output
            .lines()
            .any(|line| line == format!("{}\t{}", file.relative_path, file.sha256));
        if !verified {
            return Err(format!(
                "ssh_remote_verify_failed: missing verification for {}",
                file.relative_path
            ));
        }
    }
    Ok(())
}

/// 远端刷新 Codex app-server：
/// 在 Linux 上执行深度进程终止（含 VS Code remote 进程和残留 host）与 daemon 重启，
/// 并对齐 setup_codex_account_restart.sh 的权限与 identity 状态写入；非 Linux 下执行兼容回退。
fn reload_app_server_script() -> &'static str {
    r#"set +e
os_platform="$(uname -s 2>/dev/null || echo Unknown)"
codex_home="$1"
case "$codex_home" in
  "~") codex_home="$HOME" ;;
  "~/"*) codex_home="$HOME/${codex_home#??}" ;;
esac
[ -n "$codex_home" ] || codex_home="$HOME/.codex"
export CODEX_HOME="$codex_home"

if [ "$os_platform" = "Darwin" ]; then
  for app in "$HOME/Applications/ChatGPT.app" /Applications/ChatGPT.app "$HOME/Applications/Codex.app" /Applications/Codex.app; do
    [ -d "$app" ] || continue
    name="$(basename "$app" .app)"
    pids="$(ps -u "$(id -u)" -o pid= -o comm= | awk -v executable="$app/Contents/MacOS/$name" '$2 == executable { print $1 }')"
    [ -n "$pids" ] || continue
    kill -TERM $pids || exit 1
    sleep 2
    open -a "$app" || exit 1
    printf 'desktop-relaunched\n'
    exit 0
  done
fi

if [ "$os_platform" = "Linux" ]; then
  chmod 600 "$codex_home/auth.json" 2>/dev/null || true
  chmod 600 "$codex_home/config.toml" 2>/dev/null || true

  if command -v python3 >/dev/null 2>&1; then
    python3 - "$codex_home" <<'PY_EOF'
import os, sys, signal, time, pathlib, json, hashlib, subprocess

uid = os.getuid()
codex_home = pathlib.Path(sys.argv[1]).expanduser()
auth_file = codex_home / "auth.json"

state_dir = pathlib.Path.home() / ".local" / "state" / "codex-auth-account-monitor"
if auth_file.exists():
    try:
        doc = json.loads(auth_file.read_text(encoding="utf-8"))
        ident = doc.get("tokens", {}).get("account_id") or doc.get("account_id")
        if not ident and "tokens" in doc:
            import base64
            tok = doc["tokens"].get("id_token") or doc["tokens"].get("access_token")
            if tok and "." in tok:
                parts = tok.split(".")
                if len(parts) == 3:
                    payload = json.loads(base64.urlsafe_b64decode(parts[1] + "=="))
                    ident = payload.get("account_id") or payload.get("chatgpt_account_id") or payload.get("sub")
        if ident:
            digest = hashlib.sha256(str(ident).encode("utf-8")).hexdigest()
            state_dir.mkdir(parents=True, exist_ok=True)
            state_file = state_dir / "identity.sha256"
            state_file.write_text(digest + "\n", encoding="ascii")
    except Exception:
        pass

terminated = []
self_pid = os.getpid()
proc = pathlib.Path("/proc")
if proc.exists():
    for p in proc.iterdir():
        if not p.name.isdigit():
            continue
        pid = int(p.name)
        if pid == self_pid:
            continue
        try:
            if p.stat().st_uid != uid:
                continue
            exe = os.readlink(p / "exe")
            cmdline = (p / "cmdline").read_bytes().replace(b"\0", b" ").decode("utf-8", "ignore")
            is_codex = False
            exe_name = pathlib.Path(exe).name
            if exe_name in ("codex", "codex-code-mode-host"):
                is_codex = True
            elif "codex app-server" in cmdline or "codex/packages/standalone" in exe or "openai.chatgpt" in exe:
                is_codex = True

            if is_codex:
                os.kill(pid, signal.SIGTERM)
                terminated.append(pid)
        except Exception:
            continue

    if terminated:
        time.sleep(1.0)
        for pid in terminated:
            try:
                os.kill(pid, 0)
                os.kill(pid, signal.SIGKILL)
            except Exception:
                pass

daemon_status = "none"
codex_bin = None
for candidate in [
    "codex",
    str(pathlib.Path.home() / ".local/bin/codex"),
    str(codex_home / "packages/standalone/current/bin/codex"),
]:
    try:
        res = subprocess.run(["which", candidate] if candidate == "codex" else ["test", "-x", candidate], capture_output=True)
        if res.returncode == 0:
            codex_bin = candidate
            break
    except Exception:
        pass

if codex_bin:
    try:
        p = subprocess.run([codex_bin, "app-server", "daemon", "restart"], timeout=5, capture_output=True, text=True)
        if p.returncode == 0:
            daemon_status = "restarted"
        else:
            p2 = subprocess.run([codex_bin, "app-server", "daemon", "start"], timeout=5, capture_output=True, text=True)
            daemon_status = "started" if p2.returncode == 0 else "failed"
    except Exception as e:
        daemon_status = f"error:{e}"

success = daemon_status in ("restarted", "started")
print(f"linux-codex-restarted: terminated={len(terminated)}, daemon={daemon_status}", file=sys.stdout if success else sys.stderr)
sys.exit(0 if success else 1)
PY_EOF
    exit $?
  fi

  # Linux 但无 python3 时的纯 shell 回退
  pids="$(ps -u "$(id -u)" -o pid= -o args= 2>/dev/null | awk '
/codex app-server/ || /codex.*code_mode_host/ || /openai\.chatgpt/ || /packages\/standalone\/.*codex/ { print $1 }
' || true)"
  pids="$(printf '%s\n' "$pids" | tr -s '[:space:]' ' ' | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
  if [ -n "$pids" ]; then
    kill -TERM $pids 2>/dev/null || true
    sleep 1
    for pid in $pids; do
      if kill -0 "$pid" 2>/dev/null; then
        kill -KILL "$pid" 2>/dev/null || true
      fi
    done
  fi

  codex_bin="codex"
  if ! command -v codex >/dev/null 2>&1; then
    if [ -x "$HOME/.local/bin/codex" ]; then
      codex_bin="$HOME/.local/bin/codex"
    elif [ -x "$codex_home/packages/standalone/current/bin/codex" ]; then
      codex_bin="$codex_home/packages/standalone/current/bin/codex"
    else
      codex_bin=""
    fi
  fi

  daemon_status="none"
  if [ -n "$codex_bin" ]; then
    if command -v timeout >/dev/null 2>&1; then
      if timeout 5 "$codex_bin" app-server daemon restart >/dev/null 2>&1; then
        daemon_status="restarted"
      elif timeout 5 "$codex_bin" app-server daemon start >/dev/null 2>&1; then
        daemon_status="started"
      else
        daemon_status="failed"
      fi
    else
      if "$codex_bin" app-server daemon restart >/dev/null 2>&1; then
        daemon_status="restarted"
      elif "$codex_bin" app-server daemon start >/dev/null 2>&1; then
        daemon_status="started"
      else
        daemon_status="failed"
      fi
    fi
  fi
  printf 'linux-codex-restarted: terminated=shell, daemon=%s\n' "$daemon_status"
  case "$daemon_status" in
    restarted|started) exit 0 ;;
    *) printf 'Codex daemon restart failed: %s\n' "$daemon_status" >&2; exit 1 ;;
  esac
fi

# 3) 非 Linux 平台（如 macOS/BSD）优先 daemon restart，限制 5s
if command -v codex >/dev/null 2>&1; then
  if command -v timeout >/dev/null 2>&1; then
    timeout 5 codex app-server daemon restart >/dev/null 2>&1
    rc=$?
  else
    codex app-server daemon restart >/dev/null 2>&1
    rc=$?
  fi
  if [ "${rc:-1}" -eq 0 ]; then
    printf 'daemon-restarted\n'
    exit 0
  fi
fi

# 4) 非 Linux 下尝试结束仍在跑的 app-server（没有则直接成功）
pids="$(ps -u "$(id -u)" -o pid= -o args= 2>/dev/null | awk '
/codex app-server --listen/ || /codex app-server proxy/ { print $1 }
' || true)"
pids="$(printf '%s\n' "$pids" | tr -s '[:space:]' ' ' | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
if [ -z "$pids" ]; then
  printf 'no-app-server\n'
  exit 0
fi

kill -TERM $pids 2>/dev/null || true
sleep 1
for pid in $pids; do
  if kill -0 "$pid" 2>/dev/null; then
    kill -KILL "$pid" 2>/dev/null || true
  fi
done
printf 'app-server-terminated\n'
exit 0
"#
}

fn successful_codex_reload_status(line: &str) -> bool {
    matches!(line, "daemon-restarted" | "app-server-terminated" | "no-app-server" | "desktop-relaunched")
        || (line.starts_with("linux-codex-restarted: ")
            && matches!(line.rsplit_once(", daemon=").map(|(_, status)| status), Some("restarted" | "started")))
}

async fn reload_remote_codex_app_server(server: &SshServer) -> Result<(), String> {
    let output = run_ssh(
        server,
        APP_SERVER_RELOAD_TIMEOUT_SECS,
        &["sh", "-s", "--", &server.codex_home],
        Some(reload_app_server_script().to_string()),
    )
    .await
    .map_err(|e| format!("ssh_remote_app_server_reload_failed: {}", sanitize_error(e)))?;

    let recognized_status = output.lines().map(str::trim).find(|line| successful_codex_reload_status(line));

    if let Some(status) = recognized_status {
        logger::log_info(&format!(
            "[Codex SSH] 远端 app-server 刷新成功: server_id={}, status={}",
            server.id, status
        ));
        Ok(())
    } else {
        Err(format!(
            "ssh_remote_app_server_reload_failed: unexpected reload response: {}",
            sanitize_error(output.trim())
        ))
    }
}

fn result_from_status(server: &SshServer, status: SshCodexSyncStatus) -> SshCodexSyncResult {
    SshCodexSyncResult {
        server_id: server.id.clone(),
        server_name: server.name.clone(),
        account_id: status.account_id,
        account_email: status.account_email,
        token_generation: status.token_generation,
        bundle_hash: status.bundle_hash,
        verified: status.verified,
        error: status.error,
        synced_at: status.synced_at,
    }
}

fn persist_sync_status(
    server_id: &str,
    status: SshCodexSyncStatus,
) -> Result<SshCodexSyncResult, String> {
    let mut store = load_store()?;
    let index = store
        .servers
        .iter()
        .position(|server| server.id == server_id)
        .ok_or_else(|| format!("SSH server not found: {}", server_id))?;
    store.servers[index].last_sync = Some(status.clone());
    store.servers[index].updated_at = now_timestamp();
    let result = result_from_status(&store.servers[index], status);
    save_store(&store)?;
    Ok(result)
}

async fn sync_account_to_server(server: SshServer, account: &CodexAccount) -> SshCodexSyncResult {
    let synced_at = now_timestamp();
    let sync_attempt = async {
        validate_server(&server)?;
        let existing_config = read_remote_config_toml(&server).await?;
        let bundle =
            codex_account::build_projection_bundle_for_remote(account, existing_config.as_deref())
                .map_err(|e| format!("codex_bundle_failed: {}", sanitize_error(e)))?;
        // 鉴权落盘 + 校验是硬条件
        upload_and_verify_bundle(&server, &bundle).await?;
        // A verified file upload alone does not mean the running daemon adopted it.
        reload_remote_codex_app_server(&server).await.map_err(|error| {
            format!("鉴权已写入并校验，但远端 Codex 重启失败: {}", error)
        })?;
        Ok::<_, String>(bundle)
    }
    .await;

    let status = match sync_attempt {
        Ok(bundle) => SshCodexSyncStatus {
            account_id: bundle.account_id,
            account_email: bundle.account_email,
            token_generation: bundle.token_generation,
            bundle_hash: bundle.bundle_hash,
            synced_at,
            verified: true,
            error: None,
        },
        Err(error) => SshCodexSyncStatus {
            account_id: account.id.clone(),
            account_email: account.email.clone(),
            token_generation: account.token_generation,
            bundle_hash: String::new(),
            synced_at,
            verified: false,
            error: Some(sanitize_error(error)),
        },
    };

    match persist_sync_status(&server.id, status.clone()) {
        Ok(result) => result,
        Err(error) => {
            logger::log_warn(&format!(
                "[Codex SSH] 保存同步状态失败: server_id={}, error={}",
                server.id, error
            ));
            result_from_status(&server, status)
        }
    }
}

pub async fn sync_current_account_to_server(
    server_id: Option<String>,
) -> Result<SshCodexSyncResult, String> {
    let _guard = CODEX_SYNC_LOCK.lock().await;
    let account = codex_account::get_current_account()
        .ok_or_else(|| "codex_bundle_failed: no current Codex account".to_string())?;
    let store = load_store()?;
    let server = if let Some(server_id) = server_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        store
            .servers
            .iter()
            .find(|server| server.id == server_id)
            .cloned()
            .ok_or_else(|| format!("SSH server not found: {}", server_id))?
    } else {
        selected_server_from_store(&store)
            .ok_or_else(|| "ssh_not_configured: no selected SSH server".to_string())?
    };
    Ok(sync_account_to_server(server, &account).await)
}

fn codex_sync_targets(store: &SshServerStore) -> Vec<SshServer> {
    store.servers.iter().filter(|server| server.sync_on_codex_switch).cloned().collect()
}

pub async fn sync_enabled_servers_after_codex_switch(
    account: &CodexAccount,
) -> Vec<SshCodexSyncResult> {
    let _guard = CODEX_SYNC_LOCK.lock().await;
    let store = match load_store() {
        Ok(store) => store,
        Err(error) => {
            logger::log_warn(&format!("[Codex SSH] 读取 SSH 服务器配置失败: {}", error));
            return Vec::new();
        }
    };
    let account = codex_account::load_account(&account.id).unwrap_or_else(|| account.clone());
    let mut results = Vec::new();
    // Persist each result sequentially: concurrent store read/modify/write cycles
    // could overwrite another host's status. A failed host does not stop others.
    for server in codex_sync_targets(&store) {
        results.push(sync_account_to_server(server, &account).await);
    }
    results
}

fn verified_codex_sync(server: &SshServer) -> Option<&SshCodexSyncStatus> {
    server
        .last_sync
        .as_ref()
        .filter(|status| server.sync_on_codex_switch && status.verified)
}

/// Distribute rotations from TokenKeeper, manual refresh or quota recovery to
/// hosts already using the same OAuth account. Explicit sync handles account changes.
pub async fn refresh_synced_codex_credentials() -> Result<Vec<SshCodexSyncResult>, String> {
    let _guard = CODEX_SYNC_LOCK.lock().await;
    let store = load_store()?;
    let synced_servers = store
        .servers
        .iter()
        .filter_map(|server| verified_codex_sync(server).map(|status| (server, status)));
    if synced_servers.clone().next().is_none() {
        return Ok(Vec::new());
    }
    let Some(account) = codex_account::get_current_account() else {
        return Ok(Vec::new());
    };
    if account.is_api_key_auth()
        || account.is_agent_identity_auth()
        || account.is_web_session_auth()
        || !codex_account::account_has_refresh_token(&account)
        || !synced_servers
            .clone()
            .any(|(_, status)| status.account_id == account.id)
    {
        return Ok(Vec::new());
    }

    let account = codex_account::keepalive_managed_account(
        &account.id,
        "TokenKeeper SSH 授权保活",
        CODEX_SSH_REFRESH_LEAD_SECONDS,
    )
    .await?;
    if account.requires_reauth
        || crate::modules::codex_oauth::is_token_expired(&account.tokens.access_token)
    {
        return Ok(Vec::new());
    }

    let mut results = Vec::new();
    let targets = synced_servers.filter(|(_, status)| {
        status.account_id == account.id && status.token_generation < account.token_generation
    });
    for (server, _) in targets {
        match update_remote_codex_credentials(server, &account).await {
            Ok(Some(result)) => results.push(result),
            Ok(None) => {}
            Err(error) => logger::log_warn(&format!(
                "[Codex SSH] 更新远端凭据失败: server_id={}, error={}",
                server.id, error
            )),
        }
    }
    Ok(results)
}

async fn update_remote_codex_credentials(
    server: &SshServer,
    account: &CodexAccount,
) -> Result<Option<SshCodexSyncResult>, String> {
    validate_server(server)?;
    let encoded = STANDARD.encode(codex_account::build_ssh_oauth_refresh_payload(account)?);
    let script = format!("payload = {encoded:?}\n{}", include_str!("codex_ssh_refresh.py"));
    let output = run_ssh(
        server,
        SYNC_TIMEOUT_SECS,
        &["python3", "-"],
        Some(remote_python_with_home(&script, "CODEX_HOME", &server.codex_home)),
    )
    .await?;
    for line in output.lines().map(str::trim) {
        if line == "cockpit-codex-refresh-skipped" {
            return Ok(None);
        }
        if let Some(hash) = line.strip_prefix("cockpit-codex-refresh-verified ") {
            if hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                let result = persist_sync_status(&server.id, SshCodexSyncStatus {
                    account_id: account.id.clone(),
                    account_email: account.email.clone(),
                    token_generation: account.token_generation,
                    bundle_hash: hash.to_string(),
                    synced_at: now_timestamp(),
                    verified: true,
                    error: None,
                })?;
                return Ok(Some(result));
            }
        }
    }
    Err("ssh_remote_verify_failed: missing credential verification".to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AntigravityAccountProjectionBundle {
    pub account_id: String,
    pub account_email: String,
    pub files: Vec<AntigravityProjectionFile>,
    pub bundle_hash: String,
    pub keyring_payload: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AntigravityProjectionFile {
    pub relative_path: String,
    pub mode: u32,
    pub sha256: String,
    pub content: String,
}

fn sha256_hex_bytes(content: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(content);
    format!("{:x}", hasher.finalize())
}

fn build_antigravity_bundle_hash(files: &[AntigravityProjectionFile]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for file in files {
        // Delivery metadata changes every sync; only credential files determine
        // whether the running desktop needs a new account projection.
        if file.relative_path == ".cockpit_antigravity_auth.json" { continue; }
        hasher.update(file.relative_path.as_bytes());
        hasher.update(b"\0");
        hasher.update(file.sha256.as_bytes());
        hasher.update(b"\0");
    }
    format!("{:x}", hasher.finalize())
}

pub fn build_antigravity_projection_bundle(
    account: &Account,
) -> Result<AntigravityAccountProjectionBundle, String> {
    let expiry = chrono::DateTime::from_timestamp(account.token.expiry_timestamp, 0)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);

    let token_json = serde_json::json!({
        "token": {
            "access_token": account.token.access_token,
            "token_type": "Bearer",
            "refresh_token": account.token.refresh_token,
            "expiry": expiry,
        },
        "auth_method": "consumer",
        "id_token": account.token.id_token,
        "id_token_email": account.email,
    });
    let token_content = serde_json::to_string_pretty(&token_json)
        .map_err(|e| format!("序列化 Antigravity Token 失败: {}", e))?;

    let keyring_payload =
        super::antigravity_credential::build_antigravity_credential_payload(account)?;

    let marker_json = serde_json::json!({
        "account_id": account.id,
        "account_email": account.email,
        "synced_at": now_timestamp(),
        "source": "cockpit-tools",
        "projection_version": 2,
    });
    let marker_content = serde_json::to_string_pretty(&marker_json)
        .map_err(|e| format!("序列化 Antigravity 投影标记失败: {}", e))?;

    let files = vec![
        AntigravityProjectionFile {
            relative_path: "jetski-standalone-oauth-token".to_string(),
            mode: 0o600,
            sha256: sha256_hex_bytes(token_content.as_bytes()),
            content: token_content.clone(),
        },
        AntigravityProjectionFile {
            relative_path: "antigravity-cli/antigravity-oauth-token".to_string(),
            mode: 0o600,
            sha256: sha256_hex_bytes(token_content.as_bytes()),
            content: token_content,
        },
        AntigravityProjectionFile {
            relative_path: ".cockpit_antigravity_auth.json".to_string(),
            mode: 0o600,
            sha256: sha256_hex_bytes(marker_content.as_bytes()),
            content: marker_content,
        },
    ];

    let bundle_hash = build_antigravity_bundle_hash(&files);

    Ok(AntigravityAccountProjectionBundle {
        account_id: account.id.clone(),
        account_email: account.email.clone(),
        files,
        bundle_hash,
        keyring_payload,
    })
}

const MACOS_KEYCHAIN_GUI_SCRIPT: &str = r#"
if [ "$(uname -s)" = "Darwin" ]; then
  # SSH has a different security session; always write in the desktop session.
  keyring_status=0
  python3 - '__PAYLOAD__' "${previous_snapshot:-}" <<'KEYCHAIN_GUI_PY' || keyring_status=$?
import os,sys,time,tempfile,pathlib,plistlib,subprocess,shutil,uuid,json
with tempfile.TemporaryDirectory(prefix='cockpit-keychain-') as root:
    folder=pathlib.Path(root)
    label='com.cockpit.antigravity-auth.' + str(uuid.uuid4())
    runner=folder/'runner.py'
    runner.write_text(r'''import subprocess,sys,pathlib,json,base64
args=sys.argv[3:]
previous=sys.argv[2]
result_file=pathlib.Path(sys.argv[1])
lookup=[args[0],"find-generic-password","-s","gemini","-a","antigravity","-w"]
def write_result(code,error):
    pending=result_file.with_suffix('.tmp')
    pending.write_text(json.dumps({"code":code,"error":error}))
    pending.replace(result_file)
if previous:
    sys.path.insert(0,str(pathlib.Path(previous).parent))
    from antigravity_ssh_refresh import SKIPPED, may_refresh_keyring
    current=subprocess.run(lookup,capture_output=True,text=True)
    if current.returncode not in (0, 44):
        write_result(1,"Could not read the remote Keychain item")
        sys.exit(0)
    prefix="go-keyring-base64:"
    incoming=base64.b64decode(args[args.index("-w")+1][len(prefix):])
    stored=current.stdout.strip()
    try:
        if stored.startswith(prefix):
            stored=base64.b64decode(stored[len(prefix):],validate=True)
    except ValueError:
        stored=b""
    if current.returncode or not may_refresh_keyring(stored,pathlib.Path(previous).read_bytes(),incoming):
        write_result(SKIPPED,"")
        sys.exit(0)
else:
    current=subprocess.run(lookup[:-1],capture_output=True)
    if current.returncode not in (0, 44):
        write_result(1,"Could not check the remote Keychain item")
        sys.exit(0)
# Keep the ACL and existing login intact if the update fails.
if current.returncode == 0:
    args.insert(2,"-U")
    args.remove("-A")
result=subprocess.run(args,capture_output=True,text=True)
code,error=result.returncode,result.stderr
if code == 0:
    readback=subprocess.run(lookup,capture_output=True,text=True)
    if readback.returncode or readback.stdout.rstrip("\n") != args[args.index("-w")+1]:
        code,error=1,"Keychain read-back did not match the synced credential"
write_result(code,error)
sys.exit(code)
''')
    runner.chmod(0o700)
    result=folder/'result'
    program=[sys.executable,str(runner),str(result),sys.argv[2],shutil.which('security') or '/usr/bin/security',
        'add-generic-password','-s','gemini','-a','antigravity','-w','go-keyring-base64:'+sys.argv[1],'-A']
    plist=folder/'job.plist'
    plist.write_bytes(plistlib.dumps(dict(Label=label,ProgramArguments=program,RunAtLoad=True,
        StandardOutPath=str(folder/'out'),StandardErrorPath=str(folder/'err'))))
    plist.chmod(0o600)
    domain='gui/'+str(os.getuid())
    boot=subprocess.run(['launchctl','bootstrap',domain,str(plist)],capture_output=True,text=True)
    if boot.returncode:
        raise SystemExit('macos_keychain_gui_unavailable: log in to the remote Mac desktop before syncing')
    try:
        deadline=time.monotonic()+15
        while not result.exists() and time.monotonic()<deadline: time.sleep(0.1)
        if not result.exists():
            raise SystemExit('macos_keychain_gui_write_timeout: desktop credential writer did not finish; check for a Keychain permission prompt on the remote Mac')
        status=json.loads(result.read_text())
        if status['code']==10 and sys.argv[2]:
            raise SystemExit(10)
        if status['code']!=0:
            raise SystemExit('macos_keychain_gui_write_failed: '+status['error'].replace('go-keyring-base64:'+sys.argv[1], '[redacted]').strip())
    finally:
        subprocess.run(['launchctl','bootout',domain+'/'+label],capture_output=True)
KEYCHAIN_GUI_PY
  if [ "$keyring_status" -eq 10 ]; then
    printf 'cockpit-antigravity-refresh-skipped\n'
    exit 0
  fi
  [ "$keyring_status" -eq 0 ] || exit "$keyring_status"
fi
"#;

fn build_antigravity_upload_script(
    bundle: &AntigravityAccountProjectionBundle,
    previous_hash: Option<&str>,
) -> String {
    let mut payload = String::new();
    for file in bundle.files.iter().filter(|file| {
        previous_hash.is_none() || file.relative_path != ".cockpit_antigravity_auth.json"
    }) {
        payload.push_str(&format!(
            "{}\t{:o}\t{}\t{}\n",
            file.relative_path,
            file.mode,
            file.sha256,
            STANDARD.encode(file.content.as_bytes())
        ));
    }
    let keyring_payload_b64 = STANDARD.encode(bundle.keyring_payload.as_bytes());
    let refresh_check = previous_hash.map_or_else(String::new, |hash| {
        let account_id = STANDARD.encode(&bundle.account_id);
        let hash = crate::modules::codex_ssh::shell_single_quote(hash);
        let helper = include_str!("antigravity_ssh_refresh.py");
        format!(
            r#"
previous_snapshot="$tmp_dir/previous"
if [ "$(uname -s)" = Darwin ]; then
  # A background refresh must never switch a desktop back from a unified login.
  for selector in antigravity-unified-session jetski-standalone-oauth-token-unified-session; do
    if [ -e "$antigravity_home/$selector" ] || [ -L "$antigravity_home/$selector" ]; then
      printf 'cockpit-antigravity-session-changed\n'
      exit 0
    fi
  done
fi
cat > "$tmp_dir/antigravity_ssh_refresh.py" <<'__COCKPIT_REFRESH_CHECK__'
{helper}
__COCKPIT_REFRESH_CHECK__
refresh_status=0
python3 "$tmp_dir/antigravity_ssh_refresh.py" snapshot "$antigravity_home" '{account_id}' {hash} "$payload_file" > "$previous_snapshot" || refresh_status=$?
check_refresh_status "$refresh_status"
cli_previous="$tmp_dir/previous-cli"
if [ -f "$antigravity_home/antigravity-cli/antigravity-oauth-token" ]; then
  cp "$antigravity_home/antigravity-cli/antigravity-oauth-token" "$cli_previous"
fi
"#
        )
    });

    let linux_keyring_script = include_str!("antigravity_ssh_keyring.py");
    let cli_script = include_str!("antigravity_ssh_cli.py");
    let script = format!(
        r#"set -eu
umask 077
antigravity_home=$1
case "$antigravity_home" in
  "~") antigravity_home="$HOME" ;;
  "~/"*) antigravity_home="$HOME/${{antigravity_home#??}}" ;;
esac
mkdir -p "$antigravity_home"
chmod 700 "$antigravity_home" 2>/dev/null || true
tmp_dir="$antigravity_home/.cockpit-antigravity-sync.$$"
rm -rf "$tmp_dir"
mkdir -p "$tmp_dir"
cleanup() {{ rm -rf "$tmp_dir"; }}
trap cleanup EXIT INT TERM
cat > "$tmp_dir/cli.py" <<'__COCKPIT_CLI__'
{cli_script}
__COCKPIT_CLI__
cli_keyring_fallback=""
payload_file="$tmp_dir/keyring-payload"
if ! printf '%s' '{keyring_payload_b64}' | base64 -d > "$payload_file" 2>/dev/null; then
  printf '%s' '{keyring_payload_b64}' | base64 -D > "$payload_file"
fi
previous_snapshot=""
check_refresh_status() {{
  if [ "$1" -eq 10 ]; then
    printf 'cockpit-antigravity-refresh-skipped\n'
    exit 0
  fi
  [ "$1" -eq 0 ] || exit "$1"
}}
{refresh_check}

install_projection() {{
cat <<'__COCKPIT_ANTIGRAVITY_PAYLOAD__' | while IFS='	' read -r rel mode expected encoded; do
{payload}__COCKPIT_ANTIGRAVITY_PAYLOAD__
  [ -n "$rel" ] || continue
  case "$rel" in
    jetski-standalone-oauth-token|antigravity-cli/antigravity-oauth-token|.cockpit_antigravity_auth.json) ;;
    *) printf 'invalid relative path: %s\n' "$rel" >&2; exit 4 ;;
  esac
  mkdir -p "$tmp_dir/$(dirname -- "$rel")" "$antigravity_home/$(dirname -- "$rel")"
  tmp="$tmp_dir/$rel"
  target="$antigravity_home/$rel"
  if ! printf '%s' "$encoded" | base64 -d > "$tmp" 2>/dev/null; then
    printf '%s' "$encoded" | base64 -D > "$tmp"
  fi
  chmod 700 "$antigravity_home/$(dirname -- "$rel")"
  chmod "$mode" "$tmp"
  mv "$tmp" "$target"
  chmod "$mode" "$target" 2>/dev/null || true
  if command -v sha256sum >/dev/null 2>&1; then
    hash_output="$(sha256sum "$target")"
  else
    hash_output="$(shasum -a 256 "$target")"
  fi
  actual="$(printf '%s\n' "$hash_output" | awk '{{print $1}}')"
  if [ "$actual" != "$expected" ]; then
    printf 'hash mismatch for %s\n' "$rel" >&2
    exit 5
  fi
  printf '%s\t%s\n' "$rel" "$actual"
done
}}

__COCKPIT_MACOS_KEYCHAIN__

if [ -z "$previous_snapshot" ]; then
  install_projection
fi

if [ "$(uname -s)" = Linux ]; then
  USER_BUS="/run/user/$(id -u)/bus"
  if [ ! -S "$USER_BUS" ]; then
    printf 'Linux keyring unavailable: log in to the remote desktop to start its session bus.\n' >&2
    cli_keyring_fallback="--required"
  else
  export DBUS_SESSION_BUS_ADDRESS="unix:path=$USER_BUS"
  if command -v python3 >/dev/null 2>&1 && python3 -c 'import dbus' 2>/dev/null; then
    cat > "$tmp_dir/keyring.py" <<'__COCKPIT_LINUX_KEYRING__'
{linux_keyring_script}
__COCKPIT_LINUX_KEYRING__
    if [ -n "$previous_snapshot" ]; then
      keyring_status=0
      python3 "$tmp_dir/keyring.py" "$previous_snapshot" < "$payload_file" || keyring_status=$?
    else
      keyring_status=0
      python3 "$tmp_dir/keyring.py" < "$payload_file" || keyring_status=$?
    fi
    if [ "$keyring_status" -eq 11 ]; then
      cli_keyring_fallback="--required"
    else
      check_refresh_status "$keyring_status"
    fi
  elif command -v secret-tool >/dev/null 2>&1; then
    if [ -n "$previous_snapshot" ]; then
      secret-tool lookup service gemini username antigravity > "$tmp_dir/existing-keyring" || check_refresh_status 10
      keyring_status=0
      python3 "$tmp_dir/antigravity_ssh_refresh.py" keyring "$tmp_dir/existing-keyring" "$previous_snapshot" "$payload_file" || keyring_status=$?
      check_refresh_status "$keyring_status"
    fi
    secret-tool store --label=gemini service gemini username antigravity < "$payload_file"
    if [ "$(secret-tool lookup service gemini username antigravity)" != "$(cat "$payload_file")" ]; then
      printf 'Linux keyring read-back did not match the synced credential.\n' >&2
      exit 6
    fi
  else
    printf 'Linux keyring sync needs python3-dbus or secret-tool on the remote host.\n' >&2
    exit 6
  fi
  fi
fi

if [ -n "$previous_snapshot" ]; then
  if ! cmp -s "$antigravity_home/jetski-standalone-oauth-token" "$previous_snapshot"; then
    check_refresh_status 10
  fi
  if [ -f "$cli_previous" ]; then
    cmp -s "$antigravity_home/antigravity-cli/antigravity-oauth-token" "$cli_previous" || check_refresh_status 10
  elif [ -f "$antigravity_home/antigravity-cli/antigravity-oauth-token" ]; then
    check_refresh_status 10
  fi
  install_projection
fi

# Preserve native SSH detection so current agy can use its file credential store.
python3 "$tmp_dir/cli.py" $cli_keyring_fallback

"#
    );
    script.replace("__COCKPIT_MACOS_KEYCHAIN__", &MACOS_KEYCHAIN_GUI_SCRIPT.replace("__PAYLOAD__", &keyring_payload_b64))
}

#[derive(PartialEq)]
enum AntigravityUploadOutcome {
    Skipped,
    SessionChanged,
    Desktop,
    CliOnly,
}

async fn upload_and_verify_antigravity_bundle(
    server: &SshServer,
    bundle: &AntigravityAccountProjectionBundle,
    previous_hash: Option<&str>,
) -> Result<AntigravityUploadOutcome, String> {
    let script = build_antigravity_upload_script(bundle, previous_hash);
    let output = run_ssh(
        server,
        SYNC_TIMEOUT_SECS,
        &["sh", "-s", "--", &server.antigravity_home],
        Some(script),
    )
    .await
    .map_err(|e| format!("ssh_remote_write_failed: {}", sanitize_error(e)))?;

    if previous_hash.is_some() {
        for line in output.lines().map(str::trim) {
            match line {
                "cockpit-antigravity-session-changed" => return Ok(AntigravityUploadOutcome::SessionChanged),
                "cockpit-antigravity-refresh-skipped" => return Ok(AntigravityUploadOutcome::Skipped),
                _ => {}
            }
        }
    }
    for file in bundle.files.iter().filter(|file| {
        previous_hash.is_none() || file.relative_path != ".cockpit_antigravity_auth.json"
    }) {
        let verified = output
            .lines()
            .any(|line| line == format!("{}\t{}", file.relative_path, file.sha256));
        if !verified {
            return Err(format!(
                "ssh_remote_verify_failed: missing verification for {}",
                file.relative_path
            ));
        }
    }
    if output.lines().any(|line| line == "cockpit-antigravity-cli-only") {
        logger::log_warn("[Antigravity SSH] CLI authentication verified; desktop keyring remains unavailable.");
        Ok(AntigravityUploadOutcome::CliOnly)
    } else {
        Ok(AntigravityUploadOutcome::Desktop)
    }
}

fn result_from_antigravity_status(
    server: &SshServer,
    status: SshAntigravitySyncStatus,
) -> SshAntigravitySyncResult {
    SshAntigravitySyncResult {
        server_id: server.id.clone(),
        server_name: server.name.clone(),
        account_id: status.account_id,
        account_email: status.account_email,
        bundle_hash: status.bundle_hash,
        verified: status.verified,
        error: status.error,
        synced_at: status.synced_at,
    }
}

fn persist_antigravity_sync_status(
    server_id: &str,
    status: SshAntigravitySyncStatus,
) -> Result<SshAntigravitySyncResult, String> {
    let mut store = load_store()?;
    let index = store
        .servers
        .iter()
        .position(|server| server.id == server_id)
        .ok_or_else(|| format!("SSH server not found: {}", server_id))?;
    store.servers[index].last_antigravity_sync = Some(status.clone());
    store.servers[index].updated_at = now_timestamp();
    let result = result_from_antigravity_status(&store.servers[index], status);
    save_store(&store)?;
    Ok(result)
}

fn reload_antigravity_script(account_id: &str) -> String {
    r#"set -eu
if [ "$(uname -s)" = "Darwin" ]; then
  antigravity_home=$1
  desktop_session() {
    python3 - "$antigravity_home" '__ACCOUNT_ID__' "$1" <<'SESSION_PY'
__MACOS_SESSION__
SESSION_PY
  }
  for app in "$HOME/Applications/Antigravity.app" /Applications/Antigravity.app; do
    [ -d "$app" ] || continue
    pids="$(ps -u "$(id -u)" -o pid= -o comm= | awk -v executable="$app/Contents/MacOS/Antigravity" '$2 == executable { print $1 }')"
    [ -n "$pids" ] || continue
    kill -TERM $pids || exit 1
    for attempt in 1 2 3 4 5; do
      alive=""
      for pid in $pids; do kill -0 "$pid" 2>/dev/null && alive="$alive $pid" || true; done
      [ -n "$alive" ] || break
      sleep 1
    done
    for pid in $pids; do
      if kill -0 "$pid" 2>/dev/null; then kill -KILL "$pid" || exit 1; fi
    done
    if ! desktop_session prepare; then
      # Don't leave a previously running desktop closed on a profile error.
      open -n -a "$app" || true
      exit 1
    fi
    open -n -a "$app" || exit 1
    new_pids=""
    for attempt in 1 2 3 4 5; do
      new_pids="$(ps -u "$(id -u)" -o pid= -o comm= | awk -v executable="$app/Contents/MacOS/Antigravity" '$2 == executable { print $1 }')"
      [ -n "$new_pids" ] && [ "$new_pids" != "$pids" ] && break
      sleep 1
    done
    if [ -z "$new_pids" ] || [ "$new_pids" = "$pids" ]; then
      printf 'antigravity_restart_failed: no fresh desktop process\n' >&2
      exit 1
    fi
    sleep 2
    kill -0 $new_pids 2>/dev/null || exit 1
    desktop_session verify
    printf 'desktop-relaunched\n'
    exit 0
  done
  desktop_session prepare
  desktop_session verify
  printf 'no-antigravity-process\n'
  exit 0
fi

main_pid=""
main_exe=""
main_display=""
main_xauth=""
main_wayland=""
main_runtime=""
main_dbus=""

for p in $(pgrep -u "$(id -u)" -x antigravity 2>/dev/null || true); do
  [ -d "/proc/$p" ] || continue
  exe=$(readlink -f "/proc/$p/exe" 2>/dev/null || true)
  cmd=$(tr '\0' ' ' < "/proc/$p/cmdline" 2>/dev/null || true)
  case "$exe" in
    */antigravity)
      case "$cmd" in
        *--type=*) ;;
        *)
          main_pid="$p"
          main_exe="$exe"
          main_display=$(tr '\0' '\n' < "/proc/$p/environ" | sed -n 's/^DISPLAY=//p')
          main_xauth=$(tr '\0' '\n' < "/proc/$p/environ" | sed -n 's/^XAUTHORITY=//p')
          main_wayland=$(tr '\0' '\n' < "/proc/$p/environ" | sed -n 's/^WAYLAND_DISPLAY=//p')
          main_runtime=$(tr '\0' '\n' < "/proc/$p/environ" | sed -n 's/^XDG_RUNTIME_DIR=//p')
          main_dbus=$(tr '\0' '\n' < "/proc/$p/environ" | sed -n 's/^DBUS_SESSION_BUS_ADDRESS=//p')
          break
          ;;
      esac
      ;;
  esac
done

if [ -z "$main_pid" ]; then
  printf 'no-antigravity-process\n'
  exit 0
fi

# Terminate only this installation's desktop processes.
all_pids=""
for p in $(pgrep -u "$(id -u)" -x antigravity 2>/dev/null || true); do
  if [ "$(readlink -f "/proc/$p/exe" 2>/dev/null || true)" = "$main_exe" ]; then
    all_pids="$all_pids $p"
  fi
done
for p in $all_pids; do
  kill -TERM "$p" 2>/dev/null || true
done
sleep 2

for p in $all_pids; do
  if kill -0 "$p" 2>/dev/null; then
    kill -KILL "$p" 2>/dev/null || true
  fi
done
sleep 1

if [ -n "$main_exe" ] && [ -x "$main_exe" ]; then
  [ -n "$main_display" ] && export DISPLAY="$main_display"
  [ -n "$main_xauth" ] && export XAUTHORITY="$main_xauth"
  [ -n "$main_wayland" ] && export WAYLAND_DISPLAY="$main_wayland"
  [ -n "$main_runtime" ] && export XDG_RUNTIME_DIR="$main_runtime"
  [ -n "$main_dbus" ] && export DBUS_SESSION_BUS_ADDRESS="$main_dbus"
  nohup "$main_exe" </dev/null >/dev/null 2>&1 &
  launched=$!
  sleep 2
  if [ "$(readlink -f "/proc/$launched/exe" 2>/dev/null)" != "$main_exe" ]; then
    printf 'antigravity_restart_failed: Linux desktop process did not stay running\n' >&2
    exit 1
  fi
  printf 'desktop-relaunched\n'
  exit 0
fi

printf 'processes-terminated\n'
exit 0
"#
    .replace("__MACOS_SESSION__", include_str!("antigravity_ssh_macos.py"))
    .replace("__ACCOUNT_ID__", &STANDARD.encode(account_id))
}

async fn reload_remote_antigravity_server(server: &SshServer, account_id: &str) -> Result<(), String> {
    let output = run_ssh(
        server,
        APP_SERVER_RELOAD_TIMEOUT_SECS,
        &["sh", "-s", "--", &server.antigravity_home],
        Some(reload_antigravity_script(account_id)),
    )
    .await
    .map_err(|e| format!("ssh_remote_antigravity_reload_failed: {}", sanitize_error(e)))?;

    let status = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if matches!(
        status,
        "desktop-relaunched" | "processes-terminated" | "no-antigravity-process"
    ) {
        Ok(())
    } else {
        Err(format!(
            "ssh_remote_antigravity_reload_failed: unexpected reload response: {}",
            sanitize_error(status)
        ))
    }
}

async fn sync_antigravity_account_to_server(
    server: SshServer,
    account: &Account,
) -> SshAntigravitySyncResult {
    let synced_at = now_timestamp();
    let sync_attempt = async {
        validate_server(&server)?;
        if !antigravity_account_allowed(&server, account) {
            return Err("Account is excluded from this remote machine".to_string());
        }
        let prepared = account::prepare_account_for_injection(&account.id).await?;
        let bundle = build_antigravity_projection_bundle(&prepared)
            .map_err(|e| format!("antigravity_bundle_failed: {}", sanitize_error(e)))?;
        let outcome = upload_and_verify_antigravity_bundle(&server, &bundle, None).await?;
        if outcome == AntigravityUploadOutcome::Desktop {
            reload_remote_antigravity_server(&server, &bundle.account_id).await?;
        }
        Ok::<_, String>(bundle)
    }
    .await;

    let status = match sync_attempt {
        Ok(bundle) => SshAntigravitySyncStatus {
            account_id: bundle.account_id,
            account_email: bundle.account_email,
            bundle_hash: bundle.bundle_hash,
            synced_at,
            verified: true,
            error: None,
        },
        Err(error) => SshAntigravitySyncStatus {
            account_id: account.id.clone(),
            account_email: account.email.clone(),
            bundle_hash: String::new(),
            synced_at,
            verified: false,
            error: Some(sanitize_error(error)),
        },
    };

    match persist_antigravity_sync_status(&server.id, status.clone()) {
        Ok(result) => result,
        Err(error) => {
            logger::log_warn(&format!(
                "[Antigravity SSH] 保存同步状态失败: server_id={}, error={}",
                server.id, error
            ));
            result_from_antigravity_status(&server, status)
        }
    }
}

pub async fn sync_current_antigravity_account_to_server(
    server_id: Option<String>,
) -> Result<SshAntigravitySyncResult, String> {
    let _guard = ANTIGRAVITY_SYNC_LOCK.lock().await;
    let store = load_store()?;
    let server = if let Some(server_id) = server_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        store
            .servers
            .iter()
            .find(|server| server.id == server_id)
            .cloned()
            .ok_or_else(|| format!("SSH server not found: {}", server_id))?
    } else {
        store.selected_antigravity_server_id.as_ref().and_then(|id| store.servers.iter().find(|s| &s.id == id)).cloned()
            .ok_or_else(|| "ssh_not_configured: no selected SSH server".to_string())?
    };
    let account = if independent_antigravity(&server) {
        let accounts = account::list_accounts()?;
        select_remote_antigravity_account(&server, &accounts)
            .cloned()
            .ok_or_else(|| "No eligible Antigravity account in this remote pool".to_string())?
    } else {
        account::get_current_account()?
            .ok_or_else(|| "No current Antigravity account".to_string())?
    };
    if !antigravity_account_allowed(&server, &account) {
        return Err("Account is excluded from this remote machine".into());
    }
    Ok(sync_antigravity_account_to_server(server, &account).await)
}

pub async fn sync_antigravity_account_to_server_by_id(
    server_id: String,
    account_id: String,
) -> Result<SshAntigravitySyncResult, String> {
    let _guard = ANTIGRAVITY_SYNC_LOCK.lock().await;
    let trimmed_server_id = server_id.trim();
    if trimmed_server_id.is_empty() {
        return Err("SSH server ID is required".to_string());
    }
    let trimmed_account_id = account_id.trim();
    if trimmed_account_id.is_empty() {
        return Err("Account ID is required".to_string());
    }
    let store = load_store()?;
    let server = store
        .servers
        .iter()
        .find(|server| server.id == trimmed_server_id)
        .cloned()
        .ok_or_else(|| format!("SSH server not found: {}", trimmed_server_id))?;
    let account = account::load_account(trimmed_account_id)?;
    if !antigravity_account_allowed(&server, &account) {
        return Err("Account is excluded from this remote machine".to_string());
    }
    let result = sync_antigravity_account_to_server(server, &account).await;
    crate::host_runtime::emit("antigravity:ssh-sync-result", &result);
    Ok(result)
}

pub async fn sync_selected_server_after_antigravity_switch(
    account: &Account,
) -> Option<SshAntigravitySyncResult> {
    let _guard = ANTIGRAVITY_SYNC_LOCK.lock().await;
    let store = match load_store() {
        Ok(store) => store,
        Err(error) => {
            logger::log_warn(&format!("[Antigravity SSH] 读取 SSH 服务器配置失败: {}", error));
            return None;
        }
    };
    let server = store.selected_antigravity_server_id.as_ref().and_then(|id| store.servers.iter().find(|s| &s.id == id)).cloned()?;
    if !server.sync_on_antigravity_switch || independent_antigravity(&server)
        || !antigravity_account_allowed(&server, account) {
        return None;
    }
    Some(sync_antigravity_account_to_server(server, account).await)
}

// Serialize remote projections so refreshes and manual sync cannot race.
static ANTIGRAVITY_SYNC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn independent_antigravity(server: &SshServer) -> bool {
    server.antigravity_account_policy.as_ref().is_some_and(|policy|
        matches!(policy.mode, AntigravitySshAccountMode::Independent))
}

fn antigravity_account_allowed(server: &SshServer, account: &Account) -> bool {
    !account.disabled && !antigravity_account_excluded(server, &account.id)
}

fn antigravity_account_excluded(server: &SshServer, account_id: &str) -> bool {
    server.antigravity_account_policy.as_ref().is_some_and(|policy| {
        policy.excluded_account_ids.iter().any(|excluded| excluded == account_id)
    })
}

/// Renew the login already synced to each enabled host, independent of quota or pool mode.
pub async fn refresh_synced_antigravity_credentials(
    lead_seconds: i64,
) -> Result<Vec<SshAntigravitySyncResult>, String> {
    let Ok(_guard) = ANTIGRAVITY_SYNC_LOCK.try_lock() else {
        return Ok(Vec::new());
    };
    let store = load_store()?;
    let mut accounts = std::collections::HashMap::new();
    let mut results = Vec::new();
    for server in store.servers.iter().filter(|server| server.sync_on_antigravity_switch) {
        let Some(previous) = server.last_antigravity_sync.as_ref().filter(|status| status.verified) else {
            continue;
        };
        if antigravity_account_excluded(server, &previous.account_id) {
            continue;
        }
        use std::collections::hash_map::Entry;
        let bundle = match accounts.entry(previous.account_id.as_str()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let result = prepare_antigravity_ssh_renewal(&previous.account_id, lead_seconds).await;
                if let Err(error) = &result {
                    logger::log_warn(&format!("[Antigravity SSH] Renewing {} failed: {}",
                        previous.account_id, sanitize_error(error)));
                }
                entry.insert(result)
            }
        };
        let Ok(Some(bundle)) = bundle else { continue; };
        if bundle.bundle_hash == previous.bundle_hash {
            continue;
        }
        match sync_antigravity_ssh_renewal(server, bundle, previous).await {
            Ok(Some(result)) => results.push(result),
            Ok(None) => {}
            Err(error) => logger::log_warn(&format!("[Antigravity SSH] Updating {} failed: {}",
                server.id, sanitize_error(error))),
        }
    }
    Ok(results)
}

async fn prepare_antigravity_ssh_renewal(
    account_id: &str,
    lead_seconds: i64,
) -> Result<Option<AntigravityAccountProjectionBundle>, String> {
    let account = account::refresh_account_token_for_ssh(account_id, lead_seconds).await?;
    if account.disabled || account.pending_oauth || account.token.access_token.trim().is_empty()
        || account.token.refresh_token.trim().is_empty() || account.token.expiry_timestamp <= now_timestamp()
    {
        return Ok(None);
    }
    build_antigravity_projection_bundle(&account).map(Some)
}

async fn sync_antigravity_ssh_renewal(
    server: &SshServer,
    bundle: &AntigravityAccountProjectionBundle,
    previous: &SshAntigravitySyncStatus,
) -> Result<Option<SshAntigravitySyncResult>, String> {
    validate_server(server)?;
    let outcome = upload_and_verify_antigravity_bundle(server, bundle, Some(&previous.bundle_hash)).await?;
    // Remote task recovery uses synced_at as the account switch time.
    let status = match outcome {
        AntigravityUploadOutcome::Skipped => return Ok(None),
        AntigravityUploadOutcome::SessionChanged => SshAntigravitySyncStatus {
            verified: false,
            error: Some(ANTIGRAVITY_SESSION_CHANGED.into()),
            ..previous.clone()
        },
        _ => SshAntigravitySyncStatus {
            bundle_hash: bundle.bundle_hash.clone(),
            ..previous.clone()
        },
    };
    persist_antigravity_sync_status(&server.id, status).map(Some)
}

const ANTIGRAVITY_SESSION_CHANGED: &str =
    "Antigravity switched to a unified session on this Mac. Sync an account to resume management.";

fn select_remote_antigravity_account<'a>(server: &SshServer, accounts: &'a [Account]) -> Option<&'a Account> {
    let threshold = server.antigravity_account_policy.as_ref()?.quota_threshold;
    let eligible = |account: &&Account| antigravity_account_allowed(server, account)
        && account::is_remote_auto_switch_candidate(account, threshold);
    // Keep the remote account until its quota is low; local account scope is irrelevant.
    if let Some(current) = server.last_antigravity_sync.as_ref().filter(|status| status.verified) {
        if let Some(account) = accounts.iter().filter(eligible).find(|a| a.id == current.account_id) {
            return Some(account);
        }
    }
    accounts.iter().filter(eligible).min_by(|a, b| account::compare_auto_switch_candidates(a, b))
}

/// Runs on quota checks even when local automatic switching is disabled.
pub async fn run_remote_antigravity_auto_switch() -> Result<(), String> {
    let Ok(_guard) = ANTIGRAVITY_SYNC_LOCK.try_lock() else { return Ok(()); };
    let store = load_store()?;
    let accounts = account::list_accounts()?;
    for server in store.servers.iter().filter(|s| s.sync_on_antigravity_switch && independent_antigravity(s)) {
        if server.last_antigravity_sync.as_ref().is_some_and(|status|
            !status.verified && (status.error.as_deref() == Some(ANTIGRAVITY_SESSION_CHANGED)
                || now_timestamp() - status.synced_at < 60)) {
            continue;
        }
        let Some(target) = select_remote_antigravity_account(server, &accounts) else { continue; };
        if server.last_antigravity_sync.as_ref().is_some_and(|status|
            status.verified && status.account_id == target.id) {
            continue;
        }
        let result = sync_antigravity_account_to_server(server.clone(), target).await;
        crate::host_runtime::emit("antigravity:ssh-sync-result", &result);
        if !result.verified {
            logger::log_warn(&format!("[Antigravity SSH] Remote auto switch failed: {}",
                result.error.unwrap_or_default()));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// WorkBuddy SSH remote sync
// ---------------------------------------------------------------------------

static WORKBUDDY_SYNC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, Clone)]
pub struct WorkbuddyAccountProjectionBundle {
    pub account_id: String,
    pub account_email: String,
    pub session_json: String,
    pub access_token: String,
    pub bundle_hash: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

pub fn build_workbuddy_projection_bundle(
    account: &WorkbuddyAccount,
) -> Result<WorkbuddyAccountProjectionBundle, String> {
    if account.access_token.trim().is_empty() {
        return Err("WorkBuddy account is missing access_token".to_string());
    }
    if account
        .auth_raw
        .as_ref()
        .is_some_and(workbuddy_account::contains_encrypted_wrapper)
        || account
            .profile_raw
            .as_ref()
            .is_some_and(workbuddy_account::contains_encrypted_wrapper)
    {
        return Err(
            "workbuddy_encrypted_account: account contains official encrypted fields that cannot be projected over SSH as plaintext"
                .to_string(),
        );
    }

    let mut session = workbuddy_account::build_default_client_auth_session(account);
    if let Some(obj) = session.as_object_mut() {
        for key in ["accessToken", "access_token", "token"] {
            if obj.contains_key(key) {
                obj.insert(
                    key.to_string(),
                    serde_json::Value::String(account.access_token.clone()),
                );
            }
        }
        if let Some(refresh_token) = account.refresh_token.as_deref() {
            for key in ["refreshToken", "refresh_token"] {
                if obj.contains_key(key) {
                    obj.insert(
                        key.to_string(),
                        serde_json::Value::String(refresh_token.to_string()),
                    );
                }
            }
        }
    }
    for key in ["account", "auth", "accounts", "allAccounts"] {
        if session.get(key).is_none() {
            return Err(format!(
                "WorkBuddy projection session is missing required field: {}",
                key
            ));
        }
    }
    let session_json = serde_json::to_string_pretty(&session)
        .map_err(|e| format!("Failed to serialize WorkBuddy session JSON: {}", e))?;
    let bundle_hash = sha256_hex(session_json.as_bytes());
    Ok(WorkbuddyAccountProjectionBundle {
        account_id: account.id.clone(),
        account_email: account.email.clone(),
        session_json,
        access_token: account.access_token.clone(),
        bundle_hash,
    })
}

fn workbuddy_remote_sync_script() -> &'static str {
    r#"import json, os, sys, shutil, tempfile, platform

payload = json.loads(sys.stdin.read())
workbuddy_home = (payload.get("workbuddy_home") or "").strip()
session_json = payload["session_json"]
expected_token = payload["access_token"]
skip_if_encrypted = True

def resolve_auth_dir():
    if workbuddy_home:
        expanded = os.path.expanduser(workbuddy_home)
        if not os.path.isabs(expanded):
            raise SystemExit("ssh_remote_workbuddy_invalid_home: must be absolute or start with ~")
        return expanded
    home = os.path.expanduser("~")
    if platform.system() == "Darwin":
        return os.path.join(home, "Library", "Application Support", "CodeBuddyExtension", "Data", "Public", "auth")
    return os.path.join(home, ".local", "share", "CodeBuddyExtension", "Data", "Public", "auth")

def contains_encrypted(value):
    if isinstance(value, dict):
        if "$wbEncrypted" in value:
            return True
        return any(contains_encrypted(v) for v in value.values())
    if isinstance(value, list):
        return any(contains_encrypted(v) for v in value)
    return False

auth_dir = resolve_auth_dir()
os.makedirs(auth_dir, mode=0o700, exist_ok=True)
auth_file = os.path.join(auth_dir, "workbuddy-desktop.info")
logout_marker = auth_file + ".logged-out"

if os.path.exists(auth_file):
    try:
        with open(auth_file, "r", encoding="utf-8") as f:
            existing = json.load(f)
    except Exception as exc:
        raise SystemExit(f"ssh_remote_workbuddy_invalid_existing_json: {exc}")
    if skip_if_encrypted and contains_encrypted(existing):
        raise SystemExit("ssh_remote_workbuddy_encrypted: remote workbuddy-desktop.info uses official encryption")
    backup_file = auth_file + ".cockpit.bak"
    shutil.copy2(auth_file, backup_file)
    try:
        os.chmod(backup_file, 0o600)
    except OSError:
        pass

fd, tmp_path = tempfile.mkstemp(prefix=".workbuddy-auth-", dir=auth_dir)
try:
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write(session_json)
        f.flush()
        os.fsync(f.fileno())
    os.chmod(tmp_path, 0o600)
    os.replace(tmp_path, auth_file)
finally:
    if os.path.exists(tmp_path):
        os.unlink(tmp_path)

if os.path.exists(logout_marker):
    os.unlink(logout_marker)

with open(auth_file, "r", encoding="utf-8") as f:
    written = json.load(f)

for required in ("account", "auth", "accounts", "allAccounts"):
    if required not in written:
        raise SystemExit(f"ssh_remote_workbuddy_verify_failed: missing {required}")
if written.get("auth", {}).get("accessToken") != expected_token:
    raise SystemExit("ssh_remote_workbuddy_verify_failed: accessToken mismatch")

print(json.dumps({"ok": True, "auth_file": auth_file}))"#
}

fn result_from_workbuddy_status(
    server: &SshServer,
    status: SshWorkbuddySyncStatus,
) -> SshWorkbuddySyncResult {
    SshWorkbuddySyncResult {
        server_id: server.id.clone(),
        server_name: server.name.clone(),
        account_id: status.account_id,
        account_email: status.account_email,
        bundle_hash: status.bundle_hash,
        verified: status.verified,
        error: status.error,
        synced_at: status.synced_at,
    }
}

fn persist_workbuddy_sync_status(
    server_id: &str,
    status: SshWorkbuddySyncStatus,
) -> Result<SshWorkbuddySyncResult, String> {
    let mut store = load_store()?;
    let index = store
        .servers
        .iter()
        .position(|server| server.id == server_id)
        .ok_or_else(|| format!("SSH server not found: {}", server_id))?;
    store.servers[index].last_workbuddy_sync = Some(status.clone());
    store.servers[index].updated_at = now_timestamp();
    let server = store.servers[index].clone();
    save_store(&store)?;
    Ok(result_from_workbuddy_status(&server, status))
}

fn encode_powershell_utf16le_base64(script: &str) -> String {
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    STANDARD.encode(bytes)
}

fn workbuddy_windows_relaunch_helper_ps() -> &'static str {
    r#"param([int]$TargetSession, [string]$ExePath, [string]$WorkDir, [string]$ResultPath)
$ErrorActionPreference = "Stop"
$cs = @'
using System;
using System.Runtime.InteropServices;
public static class CockpitWtsLaunch {
  [DllImport("wtsapi32.dll", SetLastError = true)]
  public static extern bool WTSQueryUserToken(uint SessionId, out IntPtr phToken);
  [DllImport("kernel32.dll", SetLastError = true)]
  public static extern bool CloseHandle(IntPtr h);
  [DllImport("advapi32.dll", SetLastError = true)]
  public static extern bool DuplicateTokenEx(IntPtr hExisting, uint access, IntPtr attr, int impLevel, int tokType, out IntPtr hNew);
  [DllImport("userenv.dll", SetLastError = true)]
  public static extern bool CreateEnvironmentBlock(out IntPtr env, IntPtr tok, bool inherit);
  [DllImport("userenv.dll", SetLastError = true)]
  public static extern bool DestroyEnvironmentBlock(IntPtr env);
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  public struct STARTUPINFO {
    public int cb; public string lpReserved; public string lpDesktop; public string lpTitle;
    public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags;
    public short wShowWindow, cbReserved2; public IntPtr lpReserved2, hStdInput, hStdOutput, hStdError;
  }
  [StructLayout(LayoutKind.Sequential)]
  public struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
  [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
  public static extern bool CreateProcessAsUser(
    IntPtr hToken, string lpApp, string lpCmd, IntPtr lpPA, IntPtr lpTA,
    bool inherit, uint dwFlags, IntPtr lpEnv, string lpDir,
    ref STARTUPINFO si, out PROCESS_INFORMATION pi);
  public static string Launch(uint sid, string exePath, string workDir) {
    IntPtr userTok = IntPtr.Zero, dupTok = IntPtr.Zero, env = IntPtr.Zero;
    try {
      if (!WTSQueryUserToken(sid, out userTok)) return "WTSQueryUserToken_err=" + Marshal.GetLastWin32Error();
      if (!DuplicateTokenEx(userTok, 0x02000000, IntPtr.Zero, 2, 1, out dupTok)) return "DuplicateTokenEx_err=" + Marshal.GetLastWin32Error();
      CreateEnvironmentBlock(out env, dupTok, false);
      STARTUPINFO si = new STARTUPINFO();
      si.cb = Marshal.SizeOf(si);
      si.lpDesktop = "winsta0\\default";
      si.dwFlags = 1; // STARTF_USESHOWWINDOW
      si.wShowWindow = 1; // SW_SHOWNORMAL
      PROCESS_INFORMATION pi;
      uint flags = env != IntPtr.Zero ? 0x00000400u : 0u; // CREATE_UNICODE_ENVIRONMENT
      string cmd = "\"" + exePath + "\"";
      if (!CreateProcessAsUser(dupTok, exePath, cmd, IntPtr.Zero, IntPtr.Zero, false, flags, env, workDir, ref si, out pi))
        return "CreateProcessAsUser_err=" + Marshal.GetLastWin32Error();
      CloseHandle(pi.hProcess);
      CloseHandle(pi.hThread);
      return "OK pid=" + pi.dwProcessId;
    } finally {
      if (env != IntPtr.Zero) DestroyEnvironmentBlock(env);
      if (dupTok != IntPtr.Zero) CloseHandle(dupTok);
      if (userTok != IntPtr.Zero) CloseHandle(userTok);
    }
  }
}
'@
try {
  Add-Type -TypeDefinition $cs
  $res = [CockpitWtsLaunch]::Launch([uint32]$TargetSession, $ExePath, $WorkDir)
  [IO.File]::WriteAllText($ResultPath, $res, (New-Object System.Text.UTF8Encoding($false)))
} catch {
  [IO.File]::WriteAllText($ResultPath, ("ERR=" + $_.Exception.Message), (New-Object System.Text.UTF8Encoding($false)))
}
"#
}

fn workbuddy_windows_remote_sync_ps() -> &'static str {
    r#"param($payload)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
$edition = [string]$payload.edition
$customHome = ([string]$payload.workbuddy_home).Trim()
$sessionJson = [string]$payload.session_json
$expectedToken = [string]$payload.access_token
$targetUid = ([string]$payload.target_uid).Trim()
$shareSessions = $true
if ($null -ne $payload.share_sessions) { $shareSessions = [bool]$payload.share_sessions }

if ($edition -eq "workbuddy_ai") {
  $configDirName = ".workbuddy-ai"
  $authFileName = "workbuddy-desktop-ai.info"
  $appDirs = @("WorkBuddyAI", "WorkBuddy AI", "workbuddy-ai")
  $launcherName = "WorkBuddyAI.exe"
  $appExeName = "WorkBuddyAI-app.exe"
  $procNames = @("WorkBuddyAI-app", "WorkBuddyAI")
} else {
  $configDirName = ".workbuddy"
  $authFileName = "workbuddy-desktop.info"
  $appDirs = @("WorkBuddy", "workbuddy")
  $launcherName = "WorkBuddy.exe"
  $appExeName = "WorkBuddy-app.exe"
  $procNames = @("WorkBuddy-app", "WorkBuddy")
}

$defaultConfigDir = Join-Path $env:USERPROFILE $configDirName
$localAuth = Join-Path $defaultConfigDir (Join-Path "auth" $authFileName)
$sharedAuth = Join-Path $env:LOCALAPPDATA (Join-Path "CodeBuddyExtension\Data\Public\auth" $authFileName)
if ($customHome) {
  $authDir = $customHome
  $authFile = Join-Path $authDir $authFileName
  $parentDir = Split-Path -Parent $customHome
  if ((Split-Path -Leaf $customHome) -eq "auth" -and $parentDir) {
    $configDir = $parentDir
  } else {
    $configDir = $customHome
  }
} elseif ((Test-Path $localAuth) -or (Test-Path ($localAuth.Replace(".info", ".info.migrated"))) -or (Test-Path ($localAuth + ".logged-out"))) {
  $authFile = $localAuth
  $authDir = Split-Path -Parent $authFile
  $configDir = $defaultConfigDir
} else {
  $authFile = $sharedAuth
  $authDir = Split-Path -Parent $authFile
  $configDir = $defaultConfigDir
}

New-Item -ItemType Directory -Force -Path $authDir | Out-Null

$launcher = $null
$nodeExe = $null
foreach ($d in $appDirs) {
  $base = Join-Path $env:LOCALAPPDATA (Join-Path "Programs" $d)
  $candLauncher = Join-Path $base $launcherName
  if (Test-Path $candLauncher) { $launcher = $candLauncher }
  $versionsDir = Join-Path $base "versions"
  if (Test-Path $versionsDir) {
    $candNode = Get-ChildItem -Path $versionsDir -Directory | Sort-Object { try { [version]$_.Name } catch { [version]"0.0" } } -Descending | ForEach-Object { Join-Path $_.FullName $appExeName } | Where-Object { Test-Path $_ } | Select-Object -First 1
    if ($candNode) { $nodeExe = $candNode; break }
  }
}

$encryptedExisting = $false
if (Test-Path $authFile) {
  $existingRaw = Get-Content -Raw -Encoding UTF8 $authFile
  if ($existingRaw -match '"\$wbEncrypted"') { $encryptedExisting = $true }
}

foreach ($pn in $procNames) {
  Get-Process -Name $pn -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
}
Start-Sleep -Milliseconds 600

$finalJson = $sessionJson
if ($encryptedExisting) {
  if (-not $nodeExe) { throw "ssh_remote_workbuddy_key_exe_missing" }
  $tmpIn = Join-Path $env:TEMP ("wb_sync_in_" + [guid]::NewGuid().ToString("N") + ".json")
  $tmpOut = Join-Path $env:TEMP ("wb_sync_out_" + [guid]::NewGuid().ToString("N") + ".json")
  $tmpJs = Join-Path $env:TEMP ("wb_sync_" + [guid]::NewGuid().ToString("N") + ".js")
  try {
    [IO.File]::WriteAllText($tmpIn, $sessionJson, (New-Object System.Text.UTF8Encoding($false)))
    $nodeScript = @'
const fs = require("fs");
const crypto = require("crypto");
const inPath = process.argv[2];
const outPath = process.argv[3];
const expected = process.argv[4];
const storage = process._linkedBinding("electron_browser_workbuddy_storage");
const p = JSON.parse(storage.loggerGet());
if (p.version !== 1 || typeof p.atRestSecretKey !== "string") process.exit(2);
const key = crypto.createHash("sha256").update(p.atRestSecretKey, "utf8").digest();
const keyId = crypto.createHash("sha256").update(key).digest("hex").slice(0, 16);
function u32(n) { const b = Buffer.alloc(4); b.writeUInt32BE(n); return b; }
const aad = Buffer.concat([
  Buffer.from("WB-AAD\0\x01", "binary"),
  u32(5), Buffer.from("WBEV1"),
  u32(6), Buffer.from("sym-v1"),
  u32(1),
  u32(keyId.length), Buffer.from(keyId),
  Buffer.from([2, 0, 0]),
]);
function seal(str) {
  const nonce = crypto.randomBytes(12);
  const c = crypto.createCipheriv("aes-256-gcm", key, nonce);
  c.setAAD(aad);
  const ct = Buffer.concat([c.update(str, "utf8"), c.final()]);
  const tag = c.getAuthTag();
  const env = { suite: 1, keyId, nonce: nonce.toString("base64"), authTag: tag.toString("base64"), ciphertext: ct.toString("base64") };
  return { "$wbEncrypted": 1, envelope: Buffer.from(JSON.stringify(env)).toString("base64") };
}
function open(w) {
  const env = JSON.parse(Buffer.from(w.envelope, "base64").toString("utf8"));
  const d = crypto.createDecipheriv("aes-256-gcm", key, Buffer.from(env.nonce, "base64"));
  d.setAAD(aad);
  d.setAuthTag(Buffer.from(env.authTag, "base64"));
  return Buffer.concat([d.update(Buffer.from(env.ciphertext, "base64")), d.final()]).toString("utf8");
}
function encField(obj, k) { if (obj && typeof obj[k] === "string") obj[k] = seal(obj[k]); }
const session = JSON.parse(fs.readFileSync(inPath, "utf8"));
if (session.auth) { encField(session.auth, "accessToken"); encField(session.auth, "refreshToken"); }
if (session.account) { encField(session.account, "nickname"); encField(session.account, "phoneNumber"); encField(session.account, "departmentFullName"); }
for (const col of ["accounts", "allAccounts"]) {
  if (Array.isArray(session[col])) {
    for (const item of session[col]) { encField(item, "nickname"); encField(item, "phoneNumber"); encField(item, "departmentFullName"); }
  }
}
if (open(session.auth.accessToken) !== expected) process.exit(4);
fs.writeFileSync(outPath, JSON.stringify(session, null, 2), "utf8");
'@
    [IO.File]::WriteAllText($tmpJs, $nodeScript, (New-Object System.Text.UTF8Encoding($false)))
    $env:ELECTRON_RUN_AS_NODE = "1"
    Remove-Item Env:NODE_OPTIONS -ErrorAction SilentlyContinue
    $proc = Start-Process -FilePath $nodeExe -ArgumentList @("`"$tmpJs`"", "`"$tmpIn`"", "`"$tmpOut`"", "`"$expectedToken`"") -Wait -PassThru -NoNewWindow
    if ($proc.ExitCode -ne 0 -or -not (Test-Path $tmpOut)) { throw "ssh_remote_workbuddy_encrypt_failed:$($proc.ExitCode)" }
    $finalJson = [IO.File]::ReadAllText($tmpOut, [System.Text.Encoding]::UTF8)
  } finally {
    Remove-Item Env:ELECTRON_RUN_AS_NODE -ErrorAction SilentlyContinue
    Remove-Item $tmpIn, $tmpOut, $tmpJs -Force -ErrorAction SilentlyContinue
  }
}

if (Test-Path $authFile) {
  Copy-Item -Path $authFile -Destination ($authFile + ".cockpit.bak") -Force
}

$tmpTarget = Join-Path $authDir (".workbuddy-auth-" + [guid]::NewGuid().ToString("N") + ".tmp")
[IO.File]::WriteAllText($tmpTarget, $finalJson, (New-Object System.Text.UTF8Encoding($false)))
Move-Item -Path $tmpTarget -Destination $authFile -Force

$logoutMarker = $authFile + ".logged-out"
if (Test-Path $logoutMarker) { Remove-Item $logoutMarker -Force }

$written = Get-Content -Raw -Encoding UTF8 $authFile | ConvertFrom-Json
foreach ($req in @("account", "auth", "accounts", "allAccounts")) {
  if ($null -eq $written.$req) { throw "ssh_remote_workbuddy_verify_failed:missing_$req" }
}
if (-not $encryptedExisting -and $written.auth.accessToken -ne $expectedToken) {
  throw "ssh_remote_workbuddy_verify_failed:token_mismatch"
}
if (-not $targetUid -and $written.account.uid) {
  $targetUid = ([string]$written.account.uid).Trim()
}

$remappedSessions = 0
$remappedSpaces = 0
$dbPath = Join-Path $configDir "workbuddy.db"
if ($shareSessions -and $targetUid -and $nodeExe -and (Test-Path $dbPath)) {
  foreach ($suffix in @("", "-wal", "-shm")) {
    $src = $dbPath + $suffix
    if (Test-Path $src) {
      Copy-Item -Path $src -Destination ($src + ".cockpit.bak") -Force
    }
  }
  $tmpDbOut = Join-Path $env:TEMP ("wb_remap_out_" + [guid]::NewGuid().ToString("N") + ".json")
  $tmpDbJs = Join-Path $env:TEMP ("wb_remap_" + [guid]::NewGuid().ToString("N") + ".js")
  try {
    $remapJs = @'
const fs = require("fs");
const { DatabaseSync } = require("node:sqlite");
const dbPath = process.argv[2];
const targetUid = String(process.argv[3] || "").trim();
const outPath = process.argv[4];
function validUid(u) {
  return u && u === u.trim() && !u.includes("/") && !u.includes("\\") && !u.includes("..") && !u.includes("\0");
}
if (!validUid(targetUid)) {
  fs.writeFileSync(outPath, JSON.stringify({ updatedSessions: 0, updatedSpaces: 0 }), "utf8");
  process.exit(0);
}
const db = new DatabaseSync(dbPath);
try {
  db.exec("PRAGMA busy_timeout = 5000");
  const colsOf = (table) => new Set(
    db.prepare(`SELECT name FROM pragma_table_info('${table}')`).all().map((r) => String(r.name))
  );
  const sessionCols = colsOf("sessions");
  if (sessionCols.size === 0) {
    fs.writeFileSync(outPath, JSON.stringify({ updatedSessions: 0, updatedSpaces: 0 }), "utf8");
    process.exit(0);
  }
  const hasLocalSession = sessionCols.has("transport");
  const sessionLocalFilter = hasLocalSession ? " AND transport = 'local'" : "";
  const spaceCols = colsOf("spaces");
  const hasSpaces = spaceCols.size > 0;
  const hasLocalSpace = hasSpaces && spaceCols.has("transport");
  const hasSpaceId = hasSpaces && sessionCols.has("space_id");
  const spaceFolderCols = colsOf("space_folders");
  const canMatchSpaces =
    hasSpaceId &&
    ["transport", "device_id", "name", "primary_folder_path", "create_folder_path", "source_kind", "status", "created_at"]
      .every((c) => spaceCols.has(c)) &&
    spaceFolderCols.has("space_id") &&
    spaceFolderCols.has("path");

  const sources = new Set();
  for (const row of db.prepare(
    `SELECT DISTINCT user_id FROM sessions WHERE (deleted_at IS NULL OR deleted_at = -1)${sessionLocalFilter} AND user_id IS NOT NULL AND user_id != ''`
  ).all()) {
    const u = String(row.user_id || "").trim();
    if (u && u !== targetUid && validUid(u)) sources.add(u);
  }
  if (hasSpaces) {
    const spaceDiscoveryLocal = hasLocalSpace ? " AND transport = 'local'" : "";
    for (const row of db.prepare(
      `SELECT DISTINCT user_id FROM spaces WHERE (deleted_at IS NULL OR deleted_at = -1)${spaceDiscoveryLocal} AND user_id IS NOT NULL AND user_id != ''`
    ).all()) {
      const u = String(row.user_id || "").trim();
      if (u && u !== targetUid && validUid(u)) sources.add(u);
    }
  }

  let updatedSessions = 0;
  let updatedSpaces = 0;
  for (const sourceUid of sources) {
    db.exec("BEGIN");
    try {
      let reuse = false;
      if (canMatchSpaces) {
        db.exec("DROP TABLE IF EXISTS temp.matching_spaces; CREATE TEMP TABLE matching_spaces(source TEXT PRIMARY KEY, destination TEXT NOT NULL);");
        db.prepare(`
          WITH local AS MATERIALIZED (
            SELECT id, user_id, device_id, name, source_kind, created_at,
                   COALESCE(primary_folder_path, create_folder_path) AS folder
            FROM spaces
            WHERE user_id IN (?1, ?2) AND transport = 'local' AND status = 'active'
              AND (deleted_at IS NULL OR deleted_at = -1)
              AND COALESCE(primary_folder_path, create_folder_path, '') != ''
          ), folders AS (
            SELECT space_id, json_group_array(path) AS paths FROM (
              SELECT space_id, path FROM space_folders JOIN local ON local.id = space_id
              ORDER BY space_id, path
            ) GROUP BY space_id
          ), ranked AS (
            SELECT id, user_id, first_value(id) OVER (
              PARTITION BY device_id, name, source_kind, folder, paths
              ORDER BY (user_id = ?2) DESC, created_at, id
            ) AS destination
            FROM local LEFT JOIN folders ON space_id = id
          )
          INSERT INTO temp.matching_spaces SELECT id, destination FROM ranked
          WHERE user_id = ?1 AND id != destination
        `).run(sourceUid, targetUid);
        reuse = true;
      }

      if (hasSpaces) {
        let spaceFilter = "user_id = ?1 AND user_id != ?2 AND (deleted_at IS NULL OR deleted_at = -1)";
        if (hasLocalSpace) spaceFilter += " AND transport = 'local'";
        if (reuse) spaceFilter += " AND id NOT IN (SELECT source FROM temp.matching_spaces)";
        updatedSpaces += Number(db.prepare(`UPDATE spaces SET user_id = ?2 WHERE ${spaceFilter}`).run(sourceUid, targetUid).changes || 0);
      }

      let assignment = "user_id = ?2";
      if (hasSpaceId) {
        assignment += ", space_id = CASE WHEN space_id IS NULL OR space_id = '-1' THEN space_id ";
        if (reuse) {
          assignment += "WHEN space_id IN (SELECT source FROM temp.matching_spaces) THEN (SELECT destination FROM temp.matching_spaces WHERE source = sessions.space_id) ";
        }
        assignment += "WHEN space_id IN (SELECT id FROM spaces WHERE user_id = ?2 AND (deleted_at IS NULL OR deleted_at = -1)) THEN space_id ELSE NULL END";
      }
      updatedSessions += Number(db.prepare(
        `UPDATE sessions SET ${assignment} WHERE user_id = ?1 AND user_id != ?2 AND (deleted_at IS NULL OR deleted_at = -1)${sessionLocalFilter}`
      ).run(sourceUid, targetUid).changes || 0);
      db.exec("COMMIT");
    } catch (err) {
      try { db.exec("ROLLBACK"); } catch (_) {}
      throw err;
    }
  }
  fs.writeFileSync(outPath, JSON.stringify({ updatedSessions, updatedSpaces }), "utf8");
} finally {
  db.close();
}
'@
    [IO.File]::WriteAllText($tmpDbJs, $remapJs, (New-Object System.Text.UTF8Encoding($false)))
    $env:ELECTRON_RUN_AS_NODE = "1"
    Remove-Item Env:NODE_OPTIONS -ErrorAction SilentlyContinue
    $dbProc = Start-Process -FilePath $nodeExe -ArgumentList @("`"$tmpDbJs`"", "`"$dbPath`"", "`"$targetUid`"", "`"$tmpDbOut`"") -Wait -PassThru -NoNewWindow
    if ($dbProc.ExitCode -ne 0 -or -not (Test-Path $tmpDbOut)) { throw "ssh_remote_workbuddy_remap_failed:$($dbProc.ExitCode)" }
    $remapRes = [IO.File]::ReadAllText($tmpDbOut, [System.Text.Encoding]::UTF8) | ConvertFrom-Json
    $remappedSessions = [int]$remapRes.updatedSessions
    $remappedSpaces = [int]$remapRes.updatedSpaces
  } finally {
    Remove-Item Env:ELECTRON_RUN_AS_NODE -ErrorAction SilentlyContinue
    Remove-Item $tmpDbOut, $tmpDbJs -Force -ErrorAction SilentlyContinue
  }
}

$relaunched = $false
$relaunchMethod = ""
$relaunchSession = -1
$relaunchError = ""
if ($launcher -and (Test-Path $launcher)) {
  Remove-Item Env:ELECTRON_RUN_AS_NODE -ErrorAction SilentlyContinue
  $launcherDir = Split-Path -Parent $launcher
  $sshSession = (Get-Process -Id $PID).SessionId
  $explorers = @(Get-Process -Name explorer -ErrorAction SilentlyContinue | Sort-Object StartTime -Descending)
  $exp = $explorers | Select-Object -First 1
  if ($sshSession -eq 0 -and $exp) {
    $targetSession = [int]$exp.SessionId
    try {
      $quserOut = & "$env:SystemRoot\System32\quser.exe" 2>$null
      if ($quserOut) {
        foreach ($line in $quserOut) {
          if ($line -match '\s+(\d+)\s+Active\b') {
            $activeId = [int]$matches[1]
            if ($explorers | Where-Object { $_.SessionId -eq $activeId }) {
              $targetSession = $activeId
              break
            }
          }
        }
      }
    } catch {}
    $relaunchSession = $targetSession
    $helperSrc = [string]$payload.relaunch_helper
    if ($helperSrc) {
      $tmpHelper = Join-Path $env:TEMP ("wb_relaunch_" + [guid]::NewGuid().ToString("N") + ".ps1")
      $tmpRes = Join-Path $env:TEMP ("wb_relaunch_" + [guid]::NewGuid().ToString("N") + ".txt")
      $sysTaskName = "CockpitToolsRelaunch_" + [guid]::NewGuid().ToString("N")
      try {
        [IO.File]::WriteAllText($tmpHelper, $helperSrc, (New-Object System.Text.UTF8Encoding($false)))
        $psExe = Join-Path $env:SystemRoot "System32\WindowsPowerShell\v1.0\powershell.exe"
        $helperArgs = "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$tmpHelper`" -TargetSession $targetSession -ExePath `"$launcher`" -WorkDir `"$launcherDir`" -ResultPath `"$tmpRes`""
        $sysAction = New-ScheduledTaskAction -Execute $psExe -Argument $helperArgs
        $sysPrincipal = New-ScheduledTaskPrincipal -UserId "NT AUTHORITY\SYSTEM" -LogonType ServiceAccount -RunLevel Highest
        Register-ScheduledTask -TaskName $sysTaskName -Action $sysAction -Principal $sysPrincipal -Force | Out-Null
        Start-ScheduledTask -TaskName $sysTaskName
        for ($i = 0; $i -lt 16; $i++) {
          Start-Sleep -Milliseconds 500
          $started = @(Get-Process -Name $procNames -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -eq $targetSession })
          if ($started.Count -gt 0) {
            $relaunched = $true
            $relaunchMethod = "system_wts"
            break
          }
          if ((Test-Path $tmpRes) -and ((Get-Content -Raw $tmpRes) -notmatch '^OK ')) {
            break
          }
        }
        if (-not $relaunched -and (Test-Path $tmpRes)) {
          $relaunchError = (Get-Content -Raw $tmpRes).Trim()
        }
      } catch {
        $relaunchError = $_.Exception.Message
      } finally {
        Unregister-ScheduledTask -TaskName $sysTaskName -Confirm:$false -ErrorAction SilentlyContinue | Out-Null
        Remove-Item $tmpHelper, $tmpRes -Force -ErrorAction SilentlyContinue
      }
    }
    if (-not $relaunched) {
      $taskName = "CockpitToolsRelaunch_" + [guid]::NewGuid().ToString("N")
      try {
        $targetExp = ($explorers | Where-Object { $_.SessionId -eq $targetSession } | Select-Object -First 1)
        if (-not $targetExp) { $targetExp = $exp }
        $expOwner = (Get-WmiObject Win32_Process -Filter ("ProcessId=" + $targetExp.Id) -ErrorAction SilentlyContinue).GetOwner()
        $whoamiExe = Join-Path $env:SystemRoot "System32\whoami.exe"
        $userId = if ($expOwner -and $expOwner.Domain) { "$($expOwner.Domain)\$($expOwner.User)" } else { (& $whoamiExe).Trim() }
        $action = New-ScheduledTaskAction -Execute $launcher -WorkingDirectory $launcherDir
        $principal = New-ScheduledTaskPrincipal -UserId $userId -LogonType Interactive
        Register-ScheduledTask -TaskName $taskName -Action $action -Principal $principal -Force | Out-Null
        Start-ScheduledTask -TaskName $taskName
        for ($i = 0; $i -lt 12; $i++) {
          Start-Sleep -Milliseconds 500
          if (@(Get-Process -Name $procNames -ErrorAction SilentlyContinue).Count -gt 0) {
            $relaunched = $true
            $relaunchMethod = "interactive_task"
            $relaunchError = ""
            break
          }
        }
        if (-not $relaunched) {
          $info = Get-ScheduledTaskInfo -TaskName $taskName -ErrorAction SilentlyContinue
          $relaunchError = "interactive_task_failed:" + $info.LastTaskResult
        }
      } catch {
        if (-not $relaunchError) { $relaunchError = $_.Exception.Message }
      } finally {
        Unregister-ScheduledTask -TaskName $taskName -Confirm:$false -ErrorAction SilentlyContinue | Out-Null
      }
    }
  } else {
    Start-Process -FilePath $launcher -WorkingDirectory $launcherDir | Out-Null
    $relaunched = $true
    $relaunchMethod = "direct"
    $relaunchSession = [int]$sshSession
  }
}
Write-Output (@{ ok = $true; auth_file = $authFile; encrypted = $encryptedExisting; relaunched = $relaunched; relaunch_method = $relaunchMethod; relaunch_session = $relaunchSession; relaunch_error = $relaunchError; remapped_sessions = $remappedSessions; remapped_spaces = $remappedSpaces } | ConvertTo-Json -Compress)"#
}

async fn is_remote_windows(server: &SshServer) -> bool {
    let probe = "$ProgressPreference='SilentlyContinue';Write-Output $env:OS";
    let encoded = encode_powershell_utf16le_base64(probe);
    run_ssh(
        server,
        10,
        &[
            "powershell",
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &encoded,
        ],
        None,
    )
    .await
    .map(|out| {
        out.lines()
            .any(|line| line.trim().eq_ignore_ascii_case("Windows_NT"))
    })
    .unwrap_or(false)
}

async fn upload_and_verify_workbuddy_bundle_for_edition(
    server: &SshServer,
    bundle: &WorkbuddyAccountProjectionBundle,
    edition: &str,
    custom_home: &str,
    target_uid: Option<&str>,
    share_sessions: bool,
) -> Result<(), String> {
    let output = if is_remote_windows(server).await {
        let payload = serde_json::json!({
            "edition": edition,
            "workbuddy_home": custom_home,
            "session_json": bundle.session_json,
            "access_token": bundle.access_token,
            "target_uid": target_uid.unwrap_or(""),
            "share_sessions": share_sessions,
            "script": workbuddy_windows_remote_sync_ps(),
            "relaunch_helper": workbuddy_windows_relaunch_helper_ps(),
        });
        let payload_json = serde_json::to_string(&payload)
            .map_err(|e| format!("Failed to serialize WorkBuddy SSH payload: {}", e))?;
        // Keep -EncodedCommand compact so it fits inside cmd.exe's 8191-char limit
        // and avoids quoting/MSYS path mangling across cmd, PowerShell, and Git Bash.
        let bootstrap = "[Console]::InputEncoding=[Text.Encoding]::UTF8;[Console]::OutputEncoding=[Text.Encoding]::UTF8;$ProgressPreference='SilentlyContinue';$j=[Console]::In.ReadToEnd()|ConvertFrom-Json;&([scriptblock]::Create($j.script)) $j";
        let encoded_ps = encode_powershell_utf16le_base64(bootstrap);
        run_ssh(
            server,
            SYNC_TIMEOUT_SECS,
            &[
                "powershell",
                "-NoProfile",
                "-NonInteractive",
                "-EncodedCommand",
                &encoded_ps,
            ],
            Some(payload_json),
        )
        .await?
    } else {
        let payload = serde_json::json!({
            "edition": edition,
            "workbuddy_home": custom_home,
            "session_json": bundle.session_json,
            "access_token": bundle.access_token,
        });
        let payload_json = serde_json::to_string(&payload)
            .map_err(|e| format!("Failed to serialize WorkBuddy SSH payload: {}", e))?;
        let encoded_script = STANDARD.encode(workbuddy_remote_sync_script());
        let remote_cmd = format!(
            "python3 -c \"import base64; exec(base64.b64decode('{}').decode())\"",
            encoded_script
        );
        run_ssh(server, SYNC_TIMEOUT_SECS, &[&remote_cmd], Some(payload_json)).await?
    };

    let stdout = output.trim();
    if stdout.is_empty() {
        return Err("ssh_remote_workbuddy_verify_failed: empty remote response".to_string());
    }
    let last_line = stdout.lines().last().unwrap_or(stdout);
    let parsed: serde_json::Value = serde_json::from_str(last_line).map_err(|e| {
        format!(
            "ssh_remote_workbuddy_verify_failed: invalid remote JSON ({}): {}",
            e,
            sanitize_error(last_line)
        )
    })?;
    if parsed.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(format!(
            "ssh_remote_workbuddy_verify_failed: unexpected response: {}",
            sanitize_error(last_line)
        ));
    }
    if parsed.get("relaunched").and_then(serde_json::Value::as_bool) == Some(false) {
        let relaunch_error = parsed
            .get("relaunch_error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if !relaunch_error.is_empty() {
            logger::log_warn(&format!(
                "[WorkBuddy SSH] Remote auth synced, but relaunch failed: host={}, error={}",
                server.host,
                sanitize_error(relaunch_error)
            ));
        }
    }
    Ok(())
}

async fn upload_and_verify_workbuddy_bundle(
    server: &SshServer,
    bundle: &WorkbuddyAccountProjectionBundle,
    target_uid: Option<&str>,
) -> Result<(), String> {
    let share_sessions = crate::modules::config::get_user_config().workbuddy_share_sessions_on_switch;
    upload_and_verify_workbuddy_bundle_for_edition(
        server,
        bundle,
        "workbuddy",
        &server.workbuddy_home,
        target_uid,
        share_sessions,
    )
    .await
}

static WORKBUDDY_AI_SYNC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn build_workbuddy_ai_projection_bundle(
    account: &WorkbuddyAccount,
) -> Result<WorkbuddyAccountProjectionBundle, String> {
    let mut normalized = account.clone();
    if let Some(raw) = account.auth_raw.as_ref() {
        if workbuddy_account::contains_encrypted_wrapper(raw) {
            workbuddy_auth_crypto::prepare_international()?;
            normalized.auth_raw = Some(workbuddy_auth_crypto::decode_for_edition(raw, true)?);
        }
    }
    if let Some(raw) = account.profile_raw.as_ref() {
        if workbuddy_account::contains_encrypted_wrapper(raw) {
            workbuddy_auth_crypto::prepare_international()?;
            let wrapped = serde_json::json!({ "account": raw });
            let decoded = workbuddy_auth_crypto::decode_for_edition(&wrapped, true)?;
            normalized.profile_raw = decoded.get("account").cloned();
        }
    }
    build_workbuddy_projection_bundle(&normalized)
}

fn persist_workbuddy_ai_sync_status(
    server_id: &str,
    status: SshWorkbuddySyncStatus,
) -> Result<SshWorkbuddySyncResult, String> {
    let mut store = load_store()?;
    let index = store
        .servers
        .iter()
        .position(|server| server.id == server_id)
        .ok_or_else(|| format!("SSH server not found: {}", server_id))?;
    store.servers[index].last_workbuddy_ai_sync = Some(status.clone());
    store.servers[index].updated_at = now_timestamp();
    let server = store.servers[index].clone();
    save_store(&store)?;
    Ok(result_from_workbuddy_status(&server, status))
}

async fn sync_workbuddy_ai_account_to_server(
    server: SshServer,
    account: &WorkbuddyAccount,
) -> SshWorkbuddySyncResult {
    let synced_at = now_timestamp();
    let attempt = async {
        validate_server(&server)?;
        let acct = account.clone();
        let bundle = tokio::task::spawn_blocking(move || build_workbuddy_ai_projection_bundle(&acct))
            .await
            .map_err(|e| format!("workbuddy_ai_bundle_task_failed: {e}"))??;
        let share_sessions =
            crate::modules::config::get_user_config().workbuddy_ai_share_sessions_on_switch;
        upload_and_verify_workbuddy_bundle_for_edition(
            &server,
            &bundle,
            "workbuddy_ai",
            &server.workbuddy_ai_home,
            account.uid.as_deref(),
            share_sessions,
        )
        .await?;
        Ok::<_, String>(bundle)
    }
    .await;

    let status = match attempt {
        Ok(bundle) => SshWorkbuddySyncStatus {
            account_id: bundle.account_id,
            account_email: bundle.account_email,
            bundle_hash: bundle.bundle_hash,
            synced_at,
            verified: true,
            error: None,
        },
        Err(error) => SshWorkbuddySyncStatus {
            account_id: account.id.clone(),
            account_email: account.email.clone(),
            bundle_hash: String::new(),
            synced_at,
            verified: false,
            error: Some(sanitize_error(error)),
        },
    };

    match persist_workbuddy_ai_sync_status(&server.id, status.clone()) {
        Ok(result) => result,
        Err(error) => {
            logger::log_warn(&format!(
                "[WorkBuddy AI SSH] Failed to persist sync status: server_id={}, error={}",
                server.id, error
            ));
            result_from_workbuddy_status(&server, status)
        }
    }
}

pub async fn sync_current_workbuddy_ai_account_to_server(
    server_id: Option<String>,
) -> Result<SshWorkbuddySyncResult, String> {
    let _guard = WORKBUDDY_AI_SYNC_LOCK.lock().await;
    let store = load_store()?;
    let server = if let Some(server_id) = server_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        store
            .servers
            .iter()
            .find(|server| server.id == server_id)
            .cloned()
            .ok_or_else(|| format!("SSH server not found: {}", server_id))?
    } else {
        store
            .selected_workbuddy_ai_server_id
            .as_ref()
            .and_then(|id| store.servers.iter().find(|s| &s.id == id))
            .cloned()
            .ok_or_else(|| "ssh_not_configured: no selected WorkBuddy AI SSH server".to_string())?
    };
    let current_id = workbuddy_ai_account::current_id()?
        .or_else(|| {
            crate::modules::provider_current_state::get_current_account_id("workbuddy_ai")
                .ok()
                .flatten()
        })
        .ok_or_else(|| "No current WorkBuddy AI account".to_string())?;
    let account = workbuddy_ai_account::load(&current_id)?;
    Ok(sync_workbuddy_ai_account_to_server(server, &account).await)
}

pub async fn sync_workbuddy_ai_account_to_server_by_id(
    server_id: String,
    account_id: String,
) -> Result<SshWorkbuddySyncResult, String> {
    let _guard = WORKBUDDY_AI_SYNC_LOCK.lock().await;
    let store = load_store()?;
    let server = store
        .servers
        .iter()
        .find(|server| server.id == server_id.trim())
        .cloned()
        .ok_or_else(|| format!("SSH server not found: {}", server_id))?;
    let account = workbuddy_ai_account::load(account_id.trim())?;
    let result = sync_workbuddy_ai_account_to_server(server, &account).await;
    crate::host_runtime::emit("workbuddy_ai:ssh-sync-result", &result);
    Ok(result)
}

pub async fn sync_selected_server_after_workbuddy_ai_switch(
    account: &WorkbuddyAccount,
) -> Option<SshWorkbuddySyncResult> {
    let _guard = WORKBUDDY_AI_SYNC_LOCK.lock().await;
    let store = load_store().ok()?;
    let server = store
        .selected_workbuddy_ai_server_id
        .as_ref()
        .and_then(|id| store.servers.iter().find(|s| &s.id == id))
        .cloned()?;
    if !server.sync_on_workbuddy_ai_switch {
        return None;
    }
    Some(sync_workbuddy_ai_account_to_server(server, account).await)
}

async fn sync_workbuddy_account_to_server(
    server: SshServer,
    account: &WorkbuddyAccount,
) -> SshWorkbuddySyncResult {
    let synced_at = now_timestamp();
    let attempt = async {
        validate_server(&server)?;
        let bundle = build_workbuddy_projection_bundle(account)?;
        upload_and_verify_workbuddy_bundle(&server, &bundle, account.uid.as_deref()).await?;
        Ok::<_, String>(bundle)
    }
    .await;

    let status = match attempt {
        Ok(bundle) => SshWorkbuddySyncStatus {
            account_id: bundle.account_id,
            account_email: bundle.account_email,
            bundle_hash: bundle.bundle_hash,
            synced_at,
            verified: true,
            error: None,
        },
        Err(error) => SshWorkbuddySyncStatus {
            account_id: account.id.clone(),
            account_email: account.email.clone(),
            bundle_hash: String::new(),
            synced_at,
            verified: false,
            error: Some(sanitize_error(error)),
        },
    };

    match persist_workbuddy_sync_status(&server.id, status.clone()) {
        Ok(result) => result,
        Err(error) => {
            logger::log_warn(&format!(
                "[WorkBuddy SSH] Failed to persist sync status: server_id={}, error={}",
                server.id, error
            ));
            result_from_workbuddy_status(&server, status)
        }
    }
}

pub async fn sync_current_workbuddy_account_to_server(
    server_id: Option<String>,
) -> Result<SshWorkbuddySyncResult, String> {
    let _guard = WORKBUDDY_SYNC_LOCK.lock().await;
    let store = load_store()?;
    let server = if let Some(server_id) = server_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        store
            .servers
            .iter()
            .find(|server| server.id == server_id)
            .cloned()
            .ok_or_else(|| format!("SSH server not found: {}", server_id))?
    } else {
        store
            .selected_workbuddy_server_id
            .as_ref()
            .and_then(|id| store.servers.iter().find(|s| &s.id == id))
            .cloned()
            .ok_or_else(|| "ssh_not_configured: no selected WorkBuddy SSH server".to_string())?
    };
    let accounts = workbuddy_account::list_accounts_checked()?;
    let current_id = workbuddy_account::resolve_current_account_id(&accounts)
        .or_else(|| {
            crate::modules::provider_current_state::get_current_account_id("workbuddy")
                .ok()
                .flatten()
        })
        .ok_or_else(|| "No current WorkBuddy account".to_string())?;
    let account = workbuddy_account::load_account(&current_id)
        .ok_or_else(|| format!("WorkBuddy account not found: {}", current_id))?;
    Ok(sync_workbuddy_account_to_server(server, &account).await)
}

pub async fn sync_workbuddy_account_to_server_by_id(
    server_id: String,
    account_id: String,
) -> Result<SshWorkbuddySyncResult, String> {
    let _guard = WORKBUDDY_SYNC_LOCK.lock().await;
    let trimmed_server_id = server_id.trim();
    if trimmed_server_id.is_empty() {
        return Err("SSH server ID is required".to_string());
    }
    let trimmed_account_id = account_id.trim();
    if trimmed_account_id.is_empty() {
        return Err("Account ID is required".to_string());
    }
    let store = load_store()?;
    let server = store
        .servers
        .iter()
        .find(|server| server.id == trimmed_server_id)
        .cloned()
        .ok_or_else(|| format!("SSH server not found: {}", trimmed_server_id))?;
    let account = workbuddy_account::load_account(trimmed_account_id)
        .ok_or_else(|| format!("WorkBuddy account not found: {}", trimmed_account_id))?;
    let result = sync_workbuddy_account_to_server(server, &account).await;
    crate::host_runtime::emit("workbuddy:ssh-sync-result", &result);
    Ok(result)
}

pub async fn sync_selected_server_after_workbuddy_switch(
    account: &WorkbuddyAccount,
) -> Option<SshWorkbuddySyncResult> {
    let _guard = WORKBUDDY_SYNC_LOCK.lock().await;
    let store = match load_store() {
        Ok(store) => store,
        Err(error) => {
            logger::log_warn(&format!(
                "[WorkBuddy SSH] Failed to read SSH server config: {}",
                error
            ));
            return None;
        }
    };
    let server = store
        .selected_workbuddy_server_id
        .as_ref()
        .and_then(|id| store.servers.iter().find(|s| &s.id == id))
        .cloned()?;
    if !server.sync_on_workbuddy_switch {
        return None;
    }
    Some(sync_workbuddy_account_to_server(server, account).await)
}

pub async fn refresh_synced_workbuddy_credentials() -> Result<Vec<SshWorkbuddySyncResult>, String>
{
    let Ok(_guard) = WORKBUDDY_SYNC_LOCK.try_lock() else {
        return Ok(Vec::new());
    };
    let store = load_store()?;
    let mut results = Vec::new();
    for server in store
        .servers
        .iter()
        .filter(|server| server.sync_on_workbuddy_switch)
    {
        let Some(previous) = server
            .last_workbuddy_sync
            .as_ref()
            .filter(|status| status.verified)
        else {
            continue;
        };
        let refreshed = match workbuddy_account::refresh_account_token(&previous.account_id).await {
            Ok(account) => account,
            Err(error) => {
                logger::log_warn(&format!(
                    "[WorkBuddy SSH] Renewing {} failed: {}",
                    previous.account_id,
                    sanitize_error(error)
                ));
                continue;
            }
        };
        let bundle = match build_workbuddy_projection_bundle(&refreshed) {
            Ok(bundle) => bundle,
            Err(error) => {
                logger::log_warn(&format!(
                    "[WorkBuddy SSH] Building bundle for {} failed: {}",
                    previous.account_id,
                    sanitize_error(error)
                ));
                continue;
            }
        };
        if bundle.bundle_hash == previous.bundle_hash {
            continue;
        }
        results.push(sync_workbuddy_account_to_server(server.clone(), &refreshed).await);
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct StoreBackup {
        path: PathBuf,
        original: Option<Vec<u8>>,
    }

    impl StoreBackup {
        fn capture() -> Self {
            let path = store_path().expect("resolve ssh server store path");
            let original = std::fs::read(&path).ok();
            Self { path, original }
        }
    }

    impl Drop for StoreBackup {
        fn drop(&mut self) {
            if let Some(original) = self.original.as_ref() {
                if let Some(parent) = self.path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&self.path, original);
            } else if self.path.exists() {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    fn valid_server() -> SshServer {
        SshServer {
            id: "server-1".to_string(),
            name: "Dev".to_string(),
            host: "example.com".to_string(),
            port: 22,
            username: "alice".to_string(),
            codex_home: "~/.codex".to_string(),
            antigravity_home: "~/.gemini".to_string(),
            workbuddy_home: String::new(),
            workbuddy_ai_home: String::new(),
            auth: SshAuthConfig::Agent,
            sync_on_codex_switch: true,
            sync_on_antigravity_switch: false,
            sync_on_workbuddy_switch: false,
            sync_on_workbuddy_ai_switch: false,
            antigravity_account_policy: None,
            created_at: 1,
            updated_at: 1,
            last_sync: None,
            last_antigravity_sync: None,
            last_workbuddy_sync: None,
            last_workbuddy_ai_sync: None,
        }
    }

    fn remote_account(id: &str, percentage: i32) -> Account {
        let token = crate::models::token::TokenData::new(
            "test".into(), "test".into(), 3600, None, None, None);
        let mut account = Account::new(id.into(), format!("{id}@example.test"), token);
        let mut quota = crate::models::QuotaData::new();
        for name in ["gemini-5h", "gemini-weekly", "3p-5h", "3p-weekly"] {
            quota.models.push(crate::models::quota::ModelQuota {
                name: name.into(), display_name: None, percentage, reset_time: String::new(),
            });
        }
        account.quota = Some(quota);
        account
    }

    fn independent_server() -> SshServer {
        let mut server = valid_server();
        server.antigravity_account_policy = Some(crate::models::ssh_server::AntigravitySshAccountPolicy {
            mode: AntigravitySshAccountMode::Independent,
            excluded_account_ids: vec!["premium".into()],
            quota_threshold: 20,
        });
        server
    }

    #[test]
    fn remote_pool_excludes_premium_and_keeps_healthy_remote_account() {
        let mut server = independent_server();
        let accounts = vec![remote_account("premium", 100), remote_account("cheap", 50),
            remote_account("backup", 80)];
        assert!(!antigravity_account_allowed(&server, &accounts[0]));
        assert_eq!(select_remote_antigravity_account(&server, &accounts).unwrap().id, "backup");
        server.last_antigravity_sync = Some(SshAntigravitySyncStatus {
            account_id: "cheap".into(), account_email: "cheap@example.test".into(),
            bundle_hash: "hash".into(), synced_at: 1, verified: true, error: None,
        });
        assert_eq!(select_remote_antigravity_account(&server, &accounts).unwrap().id, "cheap");
        let mut depleted = accounts.clone();
        depleted[1].quota.as_mut().unwrap().models[0].percentage = 20;
        assert_eq!(select_remote_antigravity_account(&server, &depleted).unwrap().id, "backup");
        depleted[2].disabled = true;
        assert!(select_remote_antigravity_account(&server, &depleted).is_none());
    }

    #[test]
    fn remote_pool_never_falls_back_to_excluded_or_unknown_quota_accounts() {
        let server = independent_server();
        let mut unknown = remote_account("unknown", 100);
        unknown.quota = None;
        assert!(select_remote_antigravity_account(&server, &[remote_account("premium", 100), unknown]).is_none());
        let mut forbidden = remote_account("forbidden", 100);
        forbidden.quota.as_mut().unwrap().is_forbidden = true;
        assert!(select_remote_antigravity_account(&server, &[forbidden]).is_none());
        let mut stale = remote_account("stale", 100);
        stale.quota.as_mut().unwrap().quota_summary_stale = true;
        assert!(select_remote_antigravity_account(&server, &[stale]).is_none());
        let mut follow = server.clone();
        follow.antigravity_account_policy.as_mut().unwrap().mode = AntigravitySshAccountMode::FollowLocal;
        assert!(!independent_antigravity(&follow));
        assert!(!antigravity_account_allowed(&follow, &remote_account("premium", 100)));
        let mut all_excluded = server.clone();
        all_excluded.antigravity_account_policy.as_mut().unwrap().excluded_account_ids.push("cheap".into());
        assert!(select_remote_antigravity_account(&all_excluded, &[remote_account("cheap", 100)]).is_none());
    }

    #[test]
    fn remote_policy_survives_toggle_updates_and_legacy_stores() {
        let existing = independent_server();
        let updated = normalize_server(valid_server(), Some(&existing)).unwrap();
        assert!(independent_antigravity(&updated));
        assert_eq!(updated.antigravity_account_policy.unwrap().excluded_account_ids, vec!["premium"]);
        let legacy = serde_json::to_value(valid_server()).unwrap();
        assert!(legacy.get("antigravity_account_policy").is_none());
        let restored: SshServer = serde_json::from_value(legacy).unwrap();
        assert!(!independent_antigravity(&restored));
        let roundtrip: SshServer = serde_json::from_str(&serde_json::to_string(&existing).unwrap()).unwrap();
        assert!(independent_antigravity(&roundtrip));
        let mut invalid = existing;
        invalid.antigravity_account_policy.as_mut().unwrap().quota_threshold = 100;
        assert!(normalize_server(invalid, None).is_err());
    }

    #[tokio::test]
    async fn sync_antigravity_account_by_id_rejects_blank_identifiers() {
        let missing_server = sync_antigravity_account_to_server_by_id("   ".into(), "acc-1".into()).await;
        assert!(missing_server.is_err());
        let missing_account = sync_antigravity_account_to_server_by_id("srv-1".into(), "  ".into()).await;
        assert!(missing_account.is_err());
    }

    #[test]
    fn codex_sync_includes_all_enabled_hosts_regardless_of_selection() {
        let mut first = valid_server();
        first.id = "server".into();
        let mut second = first.clone();
        second.id = "daily".into();
        let mut disabled = first.clone();
        disabled.id = "disabled".into();
        disabled.sync_on_codex_switch = false;
        disabled.sync_on_antigravity_switch = true;
        let mut store = SshServerStore { selected_server_id: Some("daily".into()),
            servers: vec![first, second, disabled], ..Default::default() };
        for selected in [Some("daily".into()), Some("disabled".into()), None] {
            store.selected_server_id = selected;
            assert_eq!(codex_sync_targets(&store).iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["server", "daily"]);
        }
        for server in &mut store.servers { server.sync_on_codex_switch = false; }
        assert!(codex_sync_targets(&store).is_empty());
    }

    #[test]
    fn antigravity_auth_hash_ignores_sync_time_but_tracks_credentials() {
        let mut files = vec![
            AntigravityProjectionFile { relative_path: "jetski-standalone-oauth-token".into(), mode: 0o600, sha256: "token-a".into(), content: String::new() },
            AntigravityProjectionFile { relative_path: ".cockpit_antigravity_auth.json".into(), mode: 0o600, sha256: "time-a".into(), content: String::new() },
        ];
        let first = build_antigravity_bundle_hash(&files);
        files[1].sha256 = "time-b".into();
        assert_eq!(first, build_antigravity_bundle_hash(&files));
        files[0].sha256 = "token-b".into();
        assert_ne!(first, build_antigravity_bundle_hash(&files));
    }

    #[test]
    fn platform_selection_migrates_displaced_codex_host() {
        let mut codex = valid_server();
        codex.id = "codex".into();
        let mut ag = codex.clone();
        ag.id = "ag".into();
        ag.sync_on_codex_switch = false;
        ag.sync_on_antigravity_switch = true;
        let store = SshServerStore { selected_server_id: Some("ag".into()), servers: vec![codex, ag], ..Default::default() };
        assert_eq!(migrate_selection(&store, false).as_deref(), Some("codex"));
        assert_eq!(migrate_selection(&store, true).as_deref(), Some("ag"));
    }

    #[test]
    fn macos_keychain_generated_gui_writer_is_valid_python() {
        use std::io::Write;
        let helper = MACOS_KEYCHAIN_GUI_SCRIPT.split_once("<<'KEYCHAIN_GUI_PY'").unwrap().1
            .split_once('\n').unwrap().1
            .split("\nKEYCHAIN_GUI_PY").next().unwrap();
        let validation = r#"
import ast,sys
source=sys.stdin.read()
tree=ast.parse(source)
writers=[node.value.args[0].value for node in ast.walk(tree)
    if isinstance(node,ast.Expr) and isinstance(node.value,ast.Call)
    and isinstance(node.value.func,ast.Attribute) and node.value.func.attr=='write_text'
    and node.value.args and isinstance(node.value.args[0],ast.Constant)
    and isinstance(node.value.args[0].value,str) and 'import subprocess' in node.value.args[0].value]
assert len(writers)==1
compile(writers[0], 'generated-keychain-writer.py', 'exec')
"#;
        let mut child = std::process::Command::new("python3").args(["-c", validation])
            .stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(helper.as_bytes()).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }

    #[test]
    fn macos_keychain_falls_back_to_the_logged_in_gui_session() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("cockpit-keychain-gui-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let fixtures = [
            ("uname", "#!/bin/sh\necho Darwin\n"),
            ("security", "#!/bin/sh\n[ \"$COCKPIT_GUI_TEST\" = 1 ] || exit 1\n[ \"$2\" != -U ] || exit 1\nif [ \"$1\" = find-generic-password ]; then\n  [ -f \"$HOME/gui-keychain-call\" ] || exit 44\n  sed -n '/^go-keyring-base64:/p' \"$HOME/gui-keychain-call\"\n  exit\nfi\nprintf '%s\\n' \"$@\" > \"$HOME/gui-keychain-call\"\n"),
            ("launchctl", "#!/usr/bin/python3\nimport sys,plistlib,subprocess,os\nif sys.argv[1]=='bootstrap':\n p=plistlib.load(open(sys.argv[-1],'rb'))\n sys.exit(subprocess.run(p['ProgramArguments'],env=dict(os.environ,COCKPIT_GUI_TEST='1')).returncode)\n")
        ];
        for (name, text) in fixtures {
            let path = dir.join("bin").join(name);
            std::fs::write(&path, text).unwrap();
            #[cfg(unix)] {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        let script = MACOS_KEYCHAIN_GUI_SCRIPT.replace("__PAYLOAD__", "ZHVtbXk=");
        let mut child = std::process::Command::new("sh").arg("-s")
            .env("HOME", &dir).env("PATH", format!("{}:/usr/bin:/bin", dir.join("bin").display()))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(std::fs::read_to_string(dir.join("gui-keychain-call")).unwrap().contains("go-keyring-base64:ZHVtbXk="));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn macos_sync_scripts_expand_homes_verify_hashes_and_write_keychain() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("cockpit-macos-sync-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/uname"), "#!/bin/sh\necho Darwin\n").unwrap();
        std::fs::write(dir.join("bin/security"), "#!/bin/sh\nif [ \"$1\" = find-generic-password ]; then\n  [ -f \"$HOME/keychain-call\" ] || exit 44\n  sed -n '/^go-keyring-base64:/p' \"$HOME/keychain-call\"\n  exit\nfi\nprintf '%s\\n' \"$@\" > \"$HOME/keychain-call\"\n").unwrap();
        std::fs::write(dir.join("bin/launchctl"), "#!/usr/bin/python3\nimport sys,plistlib,subprocess\nif sys.argv[1]=='bootstrap':\n p=plistlib.load(open(sys.argv[-1],'rb'))\n sys.exit(subprocess.run(p['ProgramArguments']).returncode)\n").unwrap();
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            for name in ["uname", "security", "launchctl"] {
                std::fs::set_permissions(dir.join("bin").join(name), std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        let content = "dummy credential";
        let hash = sha256_hex_bytes(content.as_bytes());
        let codex: codex_account::CodexAccountProjectionBundle = serde_json::from_value(serde_json::json!({
            "account_id":"test", "account_email":"test@example.com", "token_generation":1,
            "bundle_hash":"test", "files":[{"relative_path":"auth.json", "mode":384, "sha256":hash, "content":content}]
        })).unwrap();
        let ag: AntigravityAccountProjectionBundle = serde_json::from_value(serde_json::json!({
            "account_id":"test", "account_email":"test@example.com", "bundle_hash":"test", "keyring_payload":"dummy keyring",
            "files":[{"relative_path":"jetski-standalone-oauth-token", "mode":384, "sha256":hash, "content":content}]
        })).unwrap();
        let scripts = [("codex", build_codex_upload_script(&codex), "~/.codex", "auth.json"),
            ("antigravity", build_antigravity_upload_script(&ag, None), "~/.gemini", "jetski-standalone-oauth-token")];
        for (name, script, home, file) in scripts {
            if let Ok(export) = std::env::var("COCKPIT_SSH_FIXTURE_EXPORT_DIR") {
                std::fs::create_dir_all(&export).unwrap();
                std::fs::write(std::path::Path::new(&export).join(format!("{}.sh", name)), &script).unwrap();
            }
            let mut child = std::process::Command::new("sh").args(["-s", "--", home])
                .env("HOME", &dir).env("PATH", format!("{}:/usr/bin:/bin", dir.join("bin").display()))
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            child.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            assert_eq!(std::fs::read_to_string(dir.join(&home[2..]).join(file)).unwrap(), content);
            assert!(String::from_utf8_lossy(&output.stdout).contains(&hash));
        }
        let keychain = std::fs::read_to_string(dir.join("keychain-call")).unwrap();
        assert!(keychain.contains("-s\ngemini\n-a\nantigravity"));
        assert!(keychain.contains("go-keyring-base64:"));
        assert!(!dir.join("~").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_ssh_renewal_updates_the_existing_login_and_preserves_newer_credentials() {
        use std::io::Write;
        use std::os::unix::{fs::PermissionsExt, net::UnixListener};

        let root = std::env::temp_dir().join(format!("ag-{}", Uuid::new_v4().simple()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for (name, script) in [
            ("uname", "#!/bin/sh\nprintf '%s\\n' \"$COCKPIT_TEST_PLATFORM\"\n"),
            ("launchctl", "#!/usr/bin/python3\nimport plistlib,subprocess,sys\nif sys.argv[1]=='bootstrap':\n subprocess.run(plistlib.load(open(sys.argv[-1],'rb'))['ProgramArguments'],check=True)\n"),
            ("security", r#"#!/bin/sh
case "$1" in
  find-generic-password) [ -f "$HOME/keyring" ] || exit 44; cat "$HOME/keyring" ;;
  delete-generic-password) printf 'delete\n' >> "$HOME/keyring-operations" ;;
  add-generic-password)
    printf '%s\n' "$2" >> "$HOME/keyring-operations"
    while [ "$1" != -w ]; do shift; done
    printf '%s\n' "$2" > "$HOME/keyring" ;;
esac
"#),
            ("python3", "#!/bin/sh\n[ \"$*\" != '-c import dbus' ] || exit 1\nexec /usr/bin/python3 \"$@\"\n"),
            ("secret-tool", r#"#!/bin/sh
case "$1" in
  lookup) cat "$HOME/keyring" ;;
  store) cat > "$HOME/keyring" ;;
esac
"#),
        ] {
            let path = bin.join(name);
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let socket = root.join("bus");
        let _listener = UnixListener::bind(&socket).unwrap();

        let mut account = remote_account("managed", 100);
        let original = build_antigravity_projection_bundle(&account).unwrap();
        account.token.access_token = "new-access".into();
        account.token.refresh_token = "rotated-refresh".into();
        account.token.expiry_timestamp += 60;
        let renewed = build_antigravity_projection_bundle(&account).unwrap();
        account.token.access_token = "latest-access".into();
        account.token.expiry_timestamp += 60;
        let latest = build_antigravity_projection_bundle(&account).unwrap();

        for platform in ["Darwin", "Linux"] {
            let home = root.join(platform);
            std::fs::create_dir(&home).unwrap();
            let run = |bundle, previous| {
                let script = build_antigravity_upload_script(bundle, previous)
                    .replace(
                        "USER_BUS=\"/run/user/$(id -u)/bus\"",
                        &format!("USER_BUS=\"{}\"", socket.display()),
                    )
                    .replace("\"/usr/local/bin\"", "\"$HOME/disabled-bin\"");
                let mut child = std::process::Command::new("sh")
                    .args(["-s", "--", "~/.gemini"])
                    .env("HOME", &home)
                    .env("COCKPIT_TEST_PLATFORM", platform)
                    .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                    .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
                    .spawn().unwrap();
                child.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
                let output = child.wait_with_output().unwrap();
                assert!(output.status.success(), "{platform}: {}", String::from_utf8_lossy(&output.stderr));
                String::from_utf8(output.stdout).unwrap()
            };

            run(&original, None);
            let token_path = home.join(".gemini/jetski-standalone-oauth-token");
            let marker_path = home.join(".gemini/.cockpit_antigravity_auth.json");
            if platform == "Darwin" {
                let selector = home.join(".gemini/antigravity-unified-session");
                std::fs::write(&selector, "").unwrap();
                let keyring = std::fs::read(home.join("keyring")).unwrap();
                assert_eq!(run(&renewed, Some(original.bundle_hash.as_str())).trim(),
                    "cockpit-antigravity-session-changed");
                assert!(selector.exists());
                assert_eq!(std::fs::read(home.join("keyring")).unwrap(), keyring);
                assert_eq!(std::fs::read_to_string(&token_path).unwrap(), original.files[0].content);
                std::fs::remove_file(selector).unwrap();
                // Full switches must update an existing item without deleting its ACL.
                run(&original, None);
            }
            let mut marker: serde_json::Value = serde_json::from_slice(&std::fs::read(&marker_path).unwrap()).unwrap();
            marker["synced_at"] = 1.into();
            let marker = marker.to_string();
            std::fs::write(&marker_path, &marker).unwrap();
            let output = run(&renewed, Some(original.bundle_hash.as_str()));
            assert!(output.contains(&renewed.files[0].sha256));
            assert_eq!(std::fs::read_to_string(&token_path).unwrap(), renewed.files[0].content);
            assert_eq!(std::fs::read_to_string(&marker_path).unwrap(), marker);
            let cli_path = home.join(".gemini/antigravity-cli/antigravity-oauth-token");
            assert_eq!(std::fs::read_to_string(&cli_path).unwrap(), renewed.files[0].content);
            std::fs::write(&cli_path, &latest.files[0].content).unwrap();
            assert_eq!(run(&renewed, Some(original.bundle_hash.as_str())).trim(), "cockpit-antigravity-refresh-skipped");
            assert_eq!(std::fs::read_to_string(&cli_path).unwrap(), latest.files[0].content);
            std::fs::remove_file(&cli_path).unwrap();
            assert_eq!(run(&renewed, Some(original.bundle_hash.as_str())).trim(), "cockpit-antigravity-refresh-skipped");
            std::fs::write(&cli_path, &renewed.files[0].content).unwrap();
            // Retry after the upload succeeded but its acknowledgment was lost.
            assert!(run(&renewed, Some(original.bundle_hash.as_str())).contains(&renewed.files[0].sha256));

            let keyring = home.join("keyring");
            let newer_keyring = if platform == "Darwin" {
                format!("go-keyring-base64:{}\n", STANDARD.encode(latest.keyring_payload.as_bytes()))
            } else {
                latest.keyring_payload.clone()
            };
            std::fs::write(&keyring, &newer_keyring).unwrap();
            assert_eq!(run(&renewed, Some(original.bundle_hash.as_str())).trim(), "cockpit-antigravity-refresh-skipped");
            assert_eq!(std::fs::read_to_string(&keyring).unwrap(), newer_keyring);
            std::fs::remove_file(&keyring).unwrap();
            assert_eq!(run(&latest, Some(renewed.bundle_hash.as_str())).trim(), "cockpit-antigravity-refresh-skipped");
            assert!(!keyring.exists());
            assert_eq!(std::fs::read_to_string(&token_path).unwrap(), renewed.files[0].content);
            if platform == "Darwin" {
                assert_eq!(std::fs::read_to_string(home.join("keyring-operations")).unwrap(), "-s\n-U\n-U\n-U\n");
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_locked_keyring_requires_successful_cli_authentication() {
        use std::io::Write;
        use std::os::unix::{fs::PermissionsExt, net::UnixListener};
        let root = std::env::temp_dir().join(format!("ag-cli-{}", Uuid::new_v4().simple()));
        let bin = root.join("bin");
        let home = root.join("home");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        for (name, script) in [
            ("uname", "#!/bin/sh\necho Linux\n"),
            ("python3", r#"#!/bin/sh
if [ "$*" = '-c import dbus' ]; then exit 0; fi
case "$1" in */keyring.py) exit "${KEYRING_STATUS:-11}" ;; esac
exec /usr/bin/python3 "$@"
"#),
            ("agy", r#"#!/bin/sh
[ "$1 $2" = 'usage --json' ] || exit 2
[ -f "$HOME/.gemini/antigravity-cli/antigravity-oauth-token" ] || exit 3
[ "${AGY_STATUS:-0}" = 0 ] || { echo 'private error'; exit 1; }
printf '{"quota":{"remaining":0}}\n'
"#),
        ] {
            let path = bin.join(name);
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let socket = root.join("bus");
        let _listener = UnixListener::bind(&socket).unwrap();
        let bundle = build_antigravity_projection_bundle(&remote_account("managed", 100)).unwrap();
        let run = |keyring: &str, agy: &str, bus: &std::path::Path| {
            let script = build_antigravity_upload_script(&bundle, None)
                .replace("USER_BUS=\"/run/user/$(id -u)/bus\"",
                         &format!("USER_BUS=\"{}\"", bus.display()));
            let mut child = std::process::Command::new("sh")
                .args(["-s", "--", "~/.gemini"])
                .env("HOME", &home)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("KEYRING_STATUS", keyring).env("AGY_STATUS", agy)
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
                .spawn().unwrap();
            child.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
            child.wait_with_output().unwrap()
        };
        let ok = run("11", "0", &socket);
        assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
        assert!(String::from_utf8_lossy(&ok.stdout).contains("cockpit-antigravity-cli-authenticated"));
        assert!(String::from_utf8_lossy(&ok.stderr).contains("Desktop keyring unavailable"));
        let cli = home.join(".gemini/antigravity-cli/antigravity-oauth-token");
        assert_eq!(std::fs::read_to_string(&cli).unwrap(), bundle.files[0].content);
        assert_eq!(std::fs::metadata(&cli).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(cli.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(!run("11", "1", &socket).status.success());
        assert!(!run("1", "0", &socket).status.success());
        assert!(run("11", "0", &root.join("no-bus")).status.success());
        std::fs::remove_file(bin.join("agy")).unwrap();
        assert!(!run("11", "0", &socket).status.success());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ssh_config_dropdown_reads_includes_quotes_and_filters_patterns() {
        let dir = std::env::temp_dir().join(format!("cockpit-ssh-config-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("conf.d")).unwrap();
        std::fs::write(dir.join("config"), "Host macbookair daily !excluded *.local ?wild\nInclude conf.d/*.conf\nhost=quoted other # comment\n").unwrap();
        std::fs::write(dir.join("conf.d/remote.conf"), "Host \"pve-ubuntu\" daily\nInclude config\n").unwrap();
        let mut aliases = std::collections::BTreeSet::new();
        collect_ssh_config_hosts(&dir.join("config"), &dir, &dir, &mut std::collections::HashSet::new(), &mut aliases).unwrap();
        assert_eq!(aliases.into_iter().collect::<Vec<_>>(), ["daily", "macbookair", "other", "pve-ubuntu", "quoted"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ssh_config_alias_preserves_openssh_connection_settings() {
        let mut server = valid_server();
        server.auth = SshAuthConfig::SshConfig;
        server.host = "my-dev-host".to_string();
        server.username.clear();
        assert!(validate_server(&server).is_ok());
        let args = build_ssh_args(&server, 12);
        assert_eq!(args.last().unwrap(), "my-dev-host");
        for override_arg in ["-p", "-l", "-i", "IdentitiesOnly=yes", "-F"] {
            assert!(!args.iter().any(|arg| arg == override_arg));
        }
        assert!(args.iter().any(|arg| arg == "BatchMode=yes"));
        server.host = "-oProxyCommand=command".to_string();
        assert!(validate_server(&server).is_err());
    }

    #[test]
    fn validation_rejects_empty_host() {
        let mut server = valid_server();
        server.host.clear();
        assert!(validate_server(&server).is_err());
    }

    #[test]
    fn validation_rejects_private_key_without_path() {
        let mut server = valid_server();
        server.auth = SshAuthConfig::PrivateKeyFile {
            path: String::new(),
        };
        assert!(validate_server(&server).is_err());
    }

    #[test]
    fn ssh_args_include_batch_mode_without_disabling_host_key_checks() {
        let server = valid_server();
        let args = build_ssh_args(&server, 10);
        assert!(args.contains(&"BatchMode=yes".to_string()));
        assert!(args.contains(&"ConnectTimeout=10".to_string()));
        assert!(!args
            .iter()
            .any(|arg| arg.contains("StrictHostKeyChecking=no")));
        // agent 模式不强制 IdentitiesOnly
        assert!(!args.iter().any(|arg| arg == "IdentitiesOnly=yes"));
    }

    #[test]
    fn ssh_args_use_identities_only_for_private_key() {
        let mut server = valid_server();
        server.auth = SshAuthConfig::PrivateKeyFile {
            path: "/tmp/id_test".to_string(),
        };
        let args = build_ssh_args(&server, 12);
        assert!(args
            .windows(2)
            .any(|w| w[0] == "-o" && w[1] == "IdentitiesOnly=yes"));
        assert!(args
            .windows(2)
            .any(|w| w[0] == "-i" && w[1] == "/tmp/id_test"));
    }

    #[test]
    fn app_server_reload_script_restarts_or_terminates_codex_app_server() {
        let script = reload_app_server_script();
        assert!(script.contains("codex app-server daemon restart"));
        assert!(script.contains("timeout 5 codex app-server daemon restart"));
        assert!(script.contains("codex app-server --listen"));
        assert!(script.contains("codex app-server proxy"));
        assert!(script.contains("no-app-server"));
        assert!(!script.contains("pkill"));
        assert!(script.contains("os_platform="));
        assert!(script.contains("linux-codex-restarted"));
        assert!(script.contains("codex-auth-account-monitor"));
    }

    #[test]
    fn codex_reload_requires_successful_daemon_result() {
        for status in ["daemon-restarted", "desktop-relaunched",
            "linux-codex-restarted: terminated=2, daemon=restarted",
            "linux-codex-restarted: terminated=shell, daemon=started"] {
            assert!(successful_codex_reload_status(status), "{status}");
        }
        for status in ["", "linux-codex-restarted", "linux-codex-restarted: terminated=2, daemon=failed",
            "linux-codex-restarted: terminated=2, daemon=none",
            "linux-codex-restarted: terminated=2, daemon=error:timeout"] {
            assert!(!successful_codex_reload_status(status), "{status}");
        }
    }

    #[test]
    fn sanitize_error_redacts_secret_values() {
        let error = r#"access_token=abc123 refresh_token: 'def456' {"id_token":"ghi789","OPENAI_API_KEY":"sk-test"}"#;
        let sanitized = sanitize_error(error);
        assert!(sanitized.contains("access_token=[redacted]"));
        assert!(sanitized.contains("refresh_token: '[redacted]'"));
        assert!(sanitized.contains(r#""id_token":"[redacted]""#));
        assert!(sanitized.contains(r#""OPENAI_API_KEY":"[redacted]""#));
        assert!(!sanitized.contains("abc123"));
        assert!(!sanitized.contains("def456"));
        assert!(!sanitized.contains("ghi789"));
        assert!(!sanitized.contains("sk-test"));
    }

    #[test]
    fn validation_rejects_empty_antigravity_home() {
        let mut server = valid_server();
        server.antigravity_home.clear();
        assert!(validate_server(&server).is_err());
    }

    #[test]
    fn build_antigravity_bundle_generates_valid_files() {
        use crate::models::token::TokenData;

        let token = TokenData::new(
            "test_access_token".to_string(),
            "test_refresh_token".to_string(),
            3600,
            Some("user@example.com".to_string()),
            None,
            None,
        );
        let mut account = Account::new(
            "test_id".to_string(),
            "user@example.com".to_string(),
            token,
        );
        account.token.id_token = Some("test-id-token".into());

        let bundle = build_antigravity_projection_bundle(&account).unwrap();
        assert_eq!(bundle.account_id, "test_id");
        assert_eq!(bundle.account_email, "user@example.com");
        assert_eq!(bundle.files.len(), 3);

        let oauth_file = bundle
            .files
            .iter()
            .find(|f| f.relative_path == "jetski-standalone-oauth-token")
            .unwrap();
        assert_eq!(oauth_file.mode, 0o600);
        assert!(oauth_file.content.contains("test_access_token"));
        assert!(oauth_file.content.contains("test_refresh_token"));
        assert!(oauth_file.content.contains("consumer"));
        let cli_file = bundle.files.iter().find(|f| f.relative_path == "antigravity-cli/antigravity-oauth-token").unwrap();
        assert_eq!(cli_file.content, oauth_file.content);
        assert_eq!(cli_file.mode, 0o600);
        let content: serde_json::Value = serde_json::from_str(&cli_file.content).unwrap();
        assert_eq!(content["id_token_email"], "user@example.com");
        assert_eq!(content["id_token"], "test-id-token");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&bundle.keyring_payload).unwrap(), content);

        let marker_file = bundle
            .files
            .iter()
            .find(|f| f.relative_path == ".cockpit_antigravity_auth.json")
            .unwrap();
        assert_eq!(marker_file.mode, 0o600);
        assert!(marker_file.content.contains("cockpit-tools"));
    }

    #[cfg(unix)]
    #[test]
    fn macos_antigravity_reload_selects_personal_login_even_when_closed() {
        use std::{fs, io::Write, os::unix::fs::PermissionsExt};

        let home = std::env::temp_dir().join(format!("ag-reload-{}", Uuid::new_v4()));
        let profile = home.join("Library/Application Support/Antigravity");
        let gemini = home.join("custom home");
        let bin = home.join("bin");
        for dir in [&profile, &gemini, &bin] {
            fs::create_dir_all(dir).unwrap();
        }
        for (name, script) in [("uname", "echo Darwin"), ("ps", "exit 0"), ("open", "exit 1")] {
            let path = bin.join(name);
            fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let bundle = build_antigravity_projection_bundle(&remote_account("target", 100)).unwrap();
        for file in &bundle.files {
            let path = gemini.join(&file.relative_path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, &file.content).unwrap();
        }
        let storage = profile.join("app_storage.json");
        let preferences = serde_json::json!({
            "agy.onboarding.lastLoginUsername": "old@example.test",
            "agy.onboarding.lastLoginIsGcpTos": "false",
            "jetski.onboarding.lastLoginUsername": "unacknowledged",
            "telemetryEnabled": false,
        });
        fs::write(&storage, preferences.to_string()).unwrap();
        let selectors = [
            gemini.join("antigravity-unified-session"),
            gemini.join("jetski-standalone-oauth-token-unified-session"),
            profile.join("credential-user-scope"),
        ];
        for path in &selectors {
            fs::write(path, "").unwrap();
        }
        let run = |id| {
            let mut child = std::process::Command::new("sh")
                .args(["-s", "--", "~/custom home"])
                .env("HOME", &home)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
                .spawn().unwrap();
            child.stdin.take().unwrap().write_all(reload_antigravity_script(id).as_bytes()).unwrap();
            child.wait_with_output().unwrap()
        };
        assert!(!run("stale").status.success());
        assert!(selectors.iter().all(|path| path.exists()));
        let output = run("target");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(output.stdout, b"no-antigravity-process\n");
        assert!(selectors.iter().all(|path| !path.exists()));
        let mut expected = preferences;
        expected["agy.onboarding.lastLoginUsername"] = "target@example.test".into();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&fs::read(storage).unwrap()).unwrap(), expected);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn antigravity_reload_script_contains_process_detection_and_relaunch() {
        let script = reload_antigravity_script("test");
        assert!(script.contains("antigravity"));
        assert!(script.contains("DBUS_SESSION_BUS_ADDRESS="));
        assert!(script.contains("desktop-relaunched"));
        assert!(script.contains("processes-terminated"));
        assert!(script.contains("no-antigravity-process"));
        assert!(script.contains("DISPLAY="));
        assert!(script.contains("XAUTHORITY="));
    }

    #[tokio::test]
    #[ignore]
    async fn live_ssh_own_syncs_current_codex_account() {
        if std::env::var("COCKPIT_LIVE_SSH_OWN_SYNC").ok().as_deref() != Some("1") {
            eprintln!("set COCKPIT_LIVE_SSH_OWN_SYNC=1 to run the live own SSH sync test");
            return;
        }

        let current = codex_account::get_current_account()
            .expect("a current Codex account is required for live SSH sync");
        let _backup = StoreBackup::capture();
        let now = now_timestamp();
        let server = SshServer {
            id: "live-ssh-own".to_string(),
            name: "own".to_string(),
            host: "own".to_string(),
            port: 22,
            username: "ubuntu".to_string(),
            codex_home: "~/.codex".to_string(),
            antigravity_home: "~/.gemini".to_string(),
            workbuddy_home: String::new(),
            workbuddy_ai_home: String::new(),
            auth: SshAuthConfig::Agent,
            sync_on_codex_switch: true,
            sync_on_antigravity_switch: false,
            sync_on_workbuddy_switch: false,
            sync_on_workbuddy_ai_switch: false,
            antigravity_account_policy: None,
            created_at: now,
            updated_at: now,
            last_sync: None,
            last_antigravity_sync: None,
            last_workbuddy_sync: None,
            last_workbuddy_ai_sync: None,
        };
        let store = SshServerStore {
            version: STORE_VERSION.to_string(),
            selected_server_id: Some(server.id.clone()),
            selected_antigravity_server_id: None,
            selected_workbuddy_server_id: None,
            selected_workbuddy_ai_server_id: None,
            servers: vec![server.clone()],
        };
        save_store(&store).expect("write live SSH server store");

        test_connection(&server.id)
            .await
            .expect("live SSH connection test should pass");
        let result = sync_current_account_to_server(Some(server.id.clone()))
            .await
            .expect("live SSH sync should return a result");

        assert!(
            result.verified,
            "live SSH sync should verify remote hashes: {:?}",
            result.error
        );
        assert_eq!(result.account_id, current.id);
        assert_eq!(result.account_email, current.email);
        assert_eq!(result.token_generation, current.token_generation);
    }

    #[tokio::test]
    #[ignore]
    async fn live_ssh_server_syncs_current_antigravity_account() {
        let home = dirs::home_dir().expect("get home dir");
        let real_cockpit_dir = home.join(".antigravity_cockpit");
        std::env::set_var("COCKPIT_TOOLS_DATA_DIR", &real_cockpit_dir);

        let current = account::get_current_account()
            .expect("read current antigravity account")
            .expect("a current Antigravity account is required for live SSH sync");
        let store = load_store().expect("load store");
        let server = store
            .servers
            .into_iter()
            .find(|s| s.name == "server" || s.host == "server" || s.host == "pve-ubuntu.local")
            .expect("ssh server named 'server' not found");

        test_connection(&server.id)
            .await
            .expect("ssh connection test should pass");

        let result = sync_current_antigravity_account_to_server(Some(server.id.clone()))
            .await
            .expect("sync current antigravity account to server");

        assert!(
            result.verified,
            "live SSH sync should verify remote hashes: {:?}",
            result.error
        );
        assert_eq!(result.account_id, current.id);
        assert_eq!(result.account_email, current.email);
    }

    #[tokio::test]
    #[ignore]
    async fn live_ssh_server_syncs_current_codex_account_real_store() {
        let home = dirs::home_dir().expect("get home dir");
        let real_cockpit_dir = home.join(".antigravity_cockpit");
        std::env::set_var("COCKPIT_TOOLS_DATA_DIR", &real_cockpit_dir);

        let current = codex_account::get_current_account()
            .expect("read current codex account");
        let store = load_store().expect("load store");
        let server = store
            .servers
            .into_iter()
            .find(|s| s.name == "server" || s.host == "server" || s.host == "pve-ubuntu.local")
            .expect("ssh server named 'server' not found");

        test_connection(&server.id)
            .await
            .expect("ssh connection test should pass");

        let result = sync_current_account_to_server(Some(server.id.clone()))
            .await
            .expect("sync current codex account to server");

        assert!(
            result.verified,
            "live SSH sync should verify remote hashes: {:?}",
            result.error
        );
        assert_eq!(result.account_id, current.id);
        assert_eq!(result.account_email, current.email);
    }

    fn test_workbuddy_account(auth_raw: Option<serde_json::Value>) -> WorkbuddyAccount {
        WorkbuddyAccount {
            id: "workbuddy_test_1".to_string(),
            email: "alice@example.test".to_string(),
            uid: Some("uid-123".to_string()),
            nickname: Some("Alice".to_string()),
            enterprise_id: None,
            enterprise_name: None,
            access_token: "wb-access-token".to_string(),
            refresh_token: Some("wb-refresh-token".to_string()),
            token_type: Some("Bearer".to_string()),
            expires_at: Some(4_102_444_800_000),
            domain: Some("www.workbuddy.cn".to_string()),
            plan_type: None,
            dosage_notify_code: None,
            dosage_notify_zh: None,
            dosage_notify_en: None,
            payment_type: None,
            quota_raw: None,
            auth_raw,
            profile_raw: None,
            usage_raw: None,
            status: None,
            status_reason: None,
            quota_query_last_error: None,
            quota_query_last_error_at: None,
            usage_updated_at: None,
            tags: None,
            created_at: 1,
            last_used: 1,
            last_checkin_time: None,
            checkin_streak: None,
            checkin_rewards: None,
            web_session_enabled: None,
        }
    }

    #[test]
    fn workbuddy_bundle_builds_official_fields_and_syncs_root_tokens() {
        let account = test_workbuddy_account(Some(serde_json::json!({
            "accessToken": "stale-root",
            "refreshToken": "stale-refresh",
            "auth": { "accessToken": "stale-nested" }
        })));
        let bundle = build_workbuddy_projection_bundle(&account).expect("build bundle");
        let parsed: serde_json::Value =
            serde_json::from_str(&bundle.session_json).expect("parse session json");
        for key in ["account", "auth", "accounts", "allAccounts"] {
            assert!(parsed.get(key).is_some(), "missing {key}");
        }
        assert_eq!(parsed["auth"]["accessToken"], "wb-access-token");
        assert_eq!(parsed["accessToken"], "wb-access-token");
        assert_eq!(parsed["refreshToken"], "wb-refresh-token");
        assert_eq!(bundle.bundle_hash.len(), 64);
    }

    #[test]
    fn workbuddy_bundle_rejects_encrypted_account_projection() {
        let account = test_workbuddy_account(Some(serde_json::json!({
            "auth": { "accessToken": { "$wbEncrypted": 1, "envelope": "abc" } }
        })));
        let err = build_workbuddy_projection_bundle(&account).unwrap_err();
        assert!(err.contains("workbuddy_encrypted_account"), "unexpected err: {err}");
    }

    #[test]
    fn workbuddy_remote_sync_script_writes_backs_up_clears_logout_and_refuses_encrypted() {
        let temp_dir = std::env::temp_dir().join(format!(
            "cockpit-wb-ssh-script-{}",
            Uuid::new_v4()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let script_body = workbuddy_remote_sync_script();
        let account = test_workbuddy_account(None);
        let bundle = build_workbuddy_projection_bundle(&account).expect("build bundle");
        let payload = serde_json::to_vec(&serde_json::json!({
            "workbuddy_home": temp_dir.to_string_lossy(),
            "session_json": bundle.session_json,
            "access_token": bundle.access_token,
        }))
        .unwrap();

        let run_script = || {
            use std::io::Write;
            let mut child = std::process::Command::new("python3")
                .args(["-c", script_body])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn python3");
            child.stdin.as_mut().unwrap().write_all(&payload).unwrap();
            child.wait_with_output().expect("wait python3")
        };

        // 1. Fresh write clears stale logout marker and verifies accessToken.
        let logout_marker = temp_dir.join("workbuddy-desktop.info.logged-out");
        std::fs::write(&logout_marker, b"1").unwrap();
        let out = run_script();
        assert!(out.status.success(), "fresh write failed: {:?}", out);
        assert!(!logout_marker.exists(), "logout marker should be removed");
        let auth_file = temp_dir.join("workbuddy-desktop.info");
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&auth_file).unwrap()).unwrap();
        assert_eq!(written["auth"]["accessToken"], "wb-access-token");

        // 2. Overwrite creates backup.
        let out = run_script();
        assert!(out.status.success(), "overwrite failed: {:?}", out);
        assert!(temp_dir.join("workbuddy-desktop.info.cockpit.bak").is_file());

        // 3. Encrypted remote file is refused without overwriting.
        std::fs::write(
            &auth_file,
            r#"{"auth":{"accessToken":{"$wbEncrypted":1,"envelope":"xyz"}}}"#,
        )
        .unwrap();
        let out = run_script();
        assert!(!out.status.success(), "encrypted remote file must be refused");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("ssh_remote_workbuddy_encrypted"),
            "unexpected stderr: {stderr}"
        );
        let untouched = std::fs::read_to_string(&auth_file).unwrap();
        assert!(untouched.contains("$wbEncrypted"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
