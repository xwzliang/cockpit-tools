use clap::ValueEnum;
use serde::Serialize;
use serde_json::{json, Value};
use std::io::IsTerminal;
use std::path::PathBuf;

pub const SCHEMA_VERSION: u32 = 1;

/// Exit code taxonomy aligned with `docs/CLI_DESIGN.md` §4.5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum ExitCode {
    Success = 0,
    General = 1,
    InvalidArgs = 2,
    NotFound = 3,
    AuthFailed = 4,
    NetworkError = 5,
    Busy = 6,
    DependencyMissing = 7,
    GuiRequired = 8,
    PartialFailure = 9,
    PreconditionFailed = 10,
    Interrupted = 130,
}

impl ExitCode {
    pub fn as_i32(self) -> i32 {
        self as i32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Table,
    Json,
    Jsonl,
    Yaml,
    Plain,
    Quiet,
}

#[derive(Debug, Clone)]
pub struct CliError {
    pub code: &'static str,
    pub message: String,
    pub hint: Option<String>,
    pub details: Option<Value>,
    pub exit_code: ExitCode,
}

impl CliError {
    pub fn new(exit_code: ExitCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
            details: None,
            exit_code,
        }
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn invalid_args(msg: impl Into<String>) -> Self {
        Self::new(ExitCode::InvalidArgs, "ERR_INVALID_ARGS", msg)
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::new(ExitCode::NotFound, "ERR_NOT_FOUND", msg)
    }

    pub fn gui_required(msg: impl Into<String>) -> Self {
        Self::new(ExitCode::GuiRequired, "ERR_GUI_REQUIRED", msg)
    }

    pub fn general(msg: impl Into<String>) -> Self {
        Self::new(ExitCode::General, "ERR_GENERAL", msg)
    }

    pub fn network(msg: impl Into<String>) -> Self {
        Self::new(ExitCode::NetworkError, "ERR_NETWORK", msg)
    }

    pub fn dependency(msg: impl Into<String>) -> Self {
        Self::new(ExitCode::DependencyMissing, "ERR_DEPENDENCY_MISSING", msg)
    }

    pub fn precondition(msg: impl Into<String>) -> Self {
        Self::new(ExitCode::PreconditionFailed, "ERR_PRECONDITION_FAILED", msg)
    }

    pub fn auth(msg: impl Into<String>) -> Self {
        Self::new(ExitCode::AuthFailed, "ERR_AUTH_FAILED", msg)
    }
}

impl From<String> for CliError {
    fn from(message: String) -> Self {
        Self::general(message)
    }
}

impl From<&str> for CliError {
    fn from(message: &str) -> Self {
        Self::general(message)
    }
}

#[derive(Debug, Clone)]
pub struct CliContext {
    pub format: OutputFormat,
    pub no_color: bool,
    pub no_input: bool,
    pub yes: bool,
    pub dry_run: bool,
    pub mask: bool,
    pub reveal_secrets: bool,
    pub no_daemon: bool,
    pub daemon_sock: Option<PathBuf>,
    pub timeout_secs: Option<u64>,
    pub verbose: u8,
    pub quiet: bool,
    pub data_dir: Option<PathBuf>,
    pub profile: Option<String>,
}

impl CliContext {
    pub fn effective_format(&self) -> OutputFormat {
        if self.quiet {
            OutputFormat::Quiet
        } else {
            self.format
        }
    }

    pub fn is_machine_output(&self) -> bool {
        matches!(
            self.effective_format(),
            OutputFormat::Json | OutputFormat::Jsonl | OutputFormat::Yaml
        )
    }

    pub fn is_interactive(&self) -> bool {
        !self.no_input && std::io::stdin().is_terminal() && !self.is_machine_output()
    }

    pub fn resolve_data_dir(&self) -> Result<PathBuf, CliError> {
        cockpit_core::modules::account::get_data_dir().map_err(CliError::general)
    }

    pub fn confirm(&self, prompt: &str) -> Result<bool, CliError> {
        if self.yes {
            return Ok(true);
        }
        if !self.is_interactive() {
            return Err(CliError::invalid_args(format!(
                "Confirmation required: {prompt}"
            ))
            .with_hint("Re-run with --yes (-y) in non-interactive mode."));
        }
        eprint!("{prompt} [y/N]: ");
        let _ = std::io::Write::flush(&mut std::io::stderr());
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|e| CliError::general(format!("Failed to read confirmation: {e}")))?;
        Ok(matches!(
            line.trim().to_ascii_lowercase().as_str(),
            "y" | "yes"
        ))
    }

    pub fn emit_ok<T: Serialize>(&self, command: &str, data: &T) -> Result<(), CliError> {
        self.emit_ok_with_warnings(command, data, &[])
    }

    pub fn emit_ok_with_warnings<T: Serialize>(
        &self,
        command: &str,
        data: &T,
        warnings: &[String],
    ) -> Result<(), CliError> {
        let mut value =
            serde_json::to_value(data).map_err(|e| CliError::general(format!("serialize: {e}")))?;
        if !self.reveal_secrets {
            redact_secrets_in_value(&mut value);
        }
        if self.mask {
            mask_pii_in_value(&mut value);
        }
        match self.effective_format() {
            OutputFormat::Quiet => Ok(()),
            OutputFormat::Json => {
                let envelope = json!({
                    "schema_version": SCHEMA_VERSION,
                    "ok": true,
                    "command": command,
                    "data": value,
                    "warnings": warnings,
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&envelope)
                        .map_err(|e| CliError::general(e.to_string()))?
                );
                Ok(())
            }
            OutputFormat::Jsonl => {
                let line = json!({
                    "schema_version": SCHEMA_VERSION,
                    "event": command,
                    "ts": chrono::Utc::now().to_rfc3339(),
                    "data": value,
                });
                println!(
                    "{}",
                    serde_json::to_string(&line).map_err(|e| CliError::general(e.to_string()))?
                );
                Ok(())
            }
            OutputFormat::Yaml => {
                let envelope = json!({
                    "schema_version": SCHEMA_VERSION,
                    "ok": true,
                    "command": command,
                    "data": value,
                    "warnings": warnings,
                });
                print!("{}", value_to_yaml(&envelope, 0));
                Ok(())
            }
            OutputFormat::Plain => {
                println!("{}", value_to_plain(&value));
                Ok(())
            }
            OutputFormat::Table => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value)
                        .map_err(|e| CliError::general(e.to_string()))?
                );
                Ok(())
            }
        }
    }

    pub fn emit_error(&self, command: &str, err: &CliError) {
        match self.effective_format() {
            OutputFormat::Json => {
                let envelope = json!({
                    "schema_version": SCHEMA_VERSION,
                    "ok": false,
                    "command": command,
                    "error": {
                        "code": err.code,
                        "message": err.message,
                        "hint": err.hint,
                        "details": err.details,
                    }
                });
                if let Ok(s) = serde_json::to_string_pretty(&envelope) {
                    println!("{s}");
                }
            }
            OutputFormat::Jsonl => {
                let line = json!({
                    "schema_version": SCHEMA_VERSION,
                    "event": "error",
                    "command": command,
                    "ts": chrono::Utc::now().to_rfc3339(),
                    "error": {
                        "code": err.code,
                        "message": err.message,
                        "hint": err.hint,
                        "details": err.details,
                    }
                });
                if let Ok(s) = serde_json::to_string(&line) {
                    println!("{s}");
                }
            }
            OutputFormat::Yaml => {
                let envelope = json!({
                    "schema_version": SCHEMA_VERSION,
                    "ok": false,
                    "command": command,
                    "error": {
                        "code": err.code,
                        "message": err.message,
                        "hint": err.hint,
                        "details": err.details,
                    }
                });
                print!("{}", value_to_yaml(&envelope, 0));
            }
            OutputFormat::Quiet => {}
            OutputFormat::Table | OutputFormat::Plain => {
                eprintln!("Error [{}]: {}", err.code, err.message);
                if let Some(hint) = &err.hint {
                    eprintln!("Hint: {hint}");
                }
            }
        }
    }
}

pub fn mask_secret(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    if s.len() <= 8 {
        return "****".to_string();
    }
    format!("{}****{}", &s[..3], &s[s.len() - 3..])
}

pub fn mask_email(s: &str) -> String {
    let Some((local, domain)) = s.split_once('@') else {
        return mask_secret(s);
    };
    let head: String = local.chars().take(2).collect();
    format!("{head}***@{domain}")
}

fn is_secret_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    matches!(
        k.as_str(),
        "password"
            | "webdav_sync_password"
            | "report_token"
            | "api_key"
            | "openai_api_key"
            | "access_token"
            | "refresh_token"
            | "id_token"
            | "secret"
            | "auth_token"
            | "private_key"
            | "passphrase"
            | "token"
    ) || k.ends_with("_password")
        || k.ends_with("_secret")
        || k.ends_with("_api_key")
        || k.ends_with("_access_token")
        || k.ends_with("_refresh_token")
}

pub fn redact_secrets_in_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if is_secret_key(k) {
                    if let Value::String(s) = v {
                        if !s.is_empty() {
                            *s = mask_secret(s);
                        }
                    }
                } else {
                    redact_secrets_in_value(v);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_secrets_in_value(item);
            }
        }
        _ => {}
    }
}

pub fn mask_pii_in_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                let kl = k.to_ascii_lowercase();
                if let Value::String(s) = v {
                    if !s.is_empty() && (kl == "email" || kl.ends_with("_email")) {
                        *s = mask_email(s);
                        continue;
                    }
                }
                mask_pii_in_value(v);
            }
        }
        Value::Array(items) => {
            for item in items {
                mask_pii_in_value(item);
            }
        }
        _ => {}
    }
}

fn value_to_plain(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .map(value_to_plain)
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| format!("{k}\t{}", value_to_plain(v)))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

pub fn value_to_yaml(v: &Value, indent: usize) -> String {
    let pad = " ".repeat(indent);
    match v {
        Value::Null => "null\n".to_string(),
        Value::Bool(b) => format!("{b}\n"),
        Value::Number(n) => format!("{n}\n"),
        Value::String(s) => {
            if s.is_empty()
                || s.contains('\n')
                || s.contains(':')
                || s.contains('#')
                || s.starts_with(' ')
                || s.ends_with(' ')
            {
                format!("{}\n", serde_json::to_string(s).unwrap_or_default())
            } else {
                format!("{s}\n")
            }
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                return "[]\n".to_string();
            }
            let mut out = String::new();
            for item in arr {
                match item {
                    Value::Object(_) | Value::Array(_) => {
                        out.push_str(&format!("{pad}-\n"));
                        out.push_str(&value_to_yaml(item, indent + 2));
                    }
                    _ => {
                        out.push_str(&format!("{pad}- {}", value_to_yaml(item, indent + 2)));
                    }
                }
            }
            out
        }
        Value::Object(map) => {
            if map.is_empty() {
                return "{}\n".to_string();
            }
            let mut out = String::new();
            for (k, val) in map {
                match val {
                    Value::Object(m) if !m.is_empty() => {
                        out.push_str(&format!("{pad}{k}:\n{}", value_to_yaml(val, indent + 2)));
                    }
                    Value::Array(a) if !a.is_empty() => {
                        out.push_str(&format!("{pad}{k}:\n{}", value_to_yaml(val, indent + 2)));
                    }
                    _ => {
                        out.push_str(&format!("{pad}{k}: {}", value_to_yaml(val, indent + 2)));
                    }
                }
            }
            out
        }
    }
}

/// Read a secret safely from explicit value (warns on stderr), env var, file,
/// or stdin (when `stdin == true`).
pub fn resolve_secret_input(
    label: &str,
    inline: Option<&str>,
    env_var: Option<&str>,
    file: Option<&std::path::Path>,
    use_stdin: bool,
) -> Result<Option<String>, CliError> {
    if use_stdin {
        use std::io::Read;
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| CliError::general(format!("Failed to read {label} from stdin: {e}")))?;
        let trimmed = buf.trim_end_matches(&['\r', '\n'][..]).to_string();
        return Ok(Some(trimmed));
    }
    if let Some(path) = file {
        let raw = std::fs::read_to_string(path).map_err(|e| {
            CliError::general(format!("Failed to read {label} from {}: {e}", path.display()))
        })?;
        return Ok(Some(raw.trim_end_matches(&['\r', '\n'][..]).to_string()));
    }
    if let Some(var) = env_var {
        let val = std::env::var(var).map_err(|_| {
            CliError::invalid_args(format!("Environment variable `{var}` is not set for {label}"))
        })?;
        return Ok(Some(val));
    }
    if let Some(val) = inline {
        eprintln!("Warning: passing {label} directly on the command line may expose it in shell history or process lists. Prefer --*-env, --*-file, or --stdin.");
        return Ok(Some(val.to_string()));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secrets_recursively() {
        let mut v = json!({
            "language": "en",
            "webdav_sync_password": "super-secret-password",
            "nested": {
                "api_key": "sk-1234567890abcdef",
                "short": "abc"
            },
            "report_token": "tok"
        });
        redact_secrets_in_value(&mut v);
        assert_eq!(v["language"], "en");
        assert_eq!(v["webdav_sync_password"], "sup****ord");
        assert_eq!(v["nested"]["api_key"], "sk-****def");
        assert_eq!(v["nested"]["short"], "abc");
        assert_eq!(v["report_token"], "****");
    }

    #[test]
    fn masks_emails() {
        assert_eq!(mask_email("alice@example.com"), "al***@example.com");
        assert_eq!(mask_email("a@b.co"), "a***@b.co");
    }

    #[test]
    fn yaml_renders_nested_objects() {
        let v = json!({"ok": true, "items": ["a", "b"]});
        let y = value_to_yaml(&v, 0);
        assert!(y.contains("ok: true"));
        assert!(y.contains("- a"));
        assert!(y.contains("- b"));
    }
}
