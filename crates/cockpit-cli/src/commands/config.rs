use clap::Subcommand;
use cockpit_core::modules::{config as core_config, tray_layout, ui_preferences, user_memory};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use tabled::{Table, Tabled};

use crate::config_registry::{self, ConfigKind};
use crate::output::{mask_secret, CliContext, CliError};

#[derive(Subcommand)]
pub enum ConfigCmd {
    /// List all settings (186 UserConfig fields)
    List {
        #[arg(long)]
        section: Option<String>,
        #[arg(long)]
        modified: bool,
    },
    /// Get a single setting by dot-key or snake_case field name
    Get { key: String },
    /// Set a single setting (typed validation + cross-process StoreFileLock)
    Set {
        key: String,
        value: Option<String>,
        #[arg(long)]
        stdin: bool,
        #[arg(long)]
        value_env: Option<String>,
    },
    /// Clear an optional setting (sets null/empty) or reset a scalar setting
    Unset { key: String },
    /// Reset a single key or all settings to defaults
    Reset {
        key: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// Show only settings that differ from defaults
    Diff,
    /// Open config.json in $EDITOR and validate on exit
    Edit,
    /// Validate config.json against UserConfig schema
    Validate,
    /// Emit JSON Schema for UserConfig
    Schema,
    /// Manage network / WebSocket / Web Report / proxy settings
    Network {
        #[command(subcommand)]
        action: NetworkCmd,
    },
    /// Manage anonymous diagnostics settings
    Diagnostics {
        #[command(subcommand)]
        action: DiagnosticsCmd,
    },
    /// Inspect or update periodic refresh intervals across all 18 platforms
    Refresh {
        #[command(subcommand)]
        action: RefreshCmd,
    },
    /// Inspect or update tray_layout.json
    TrayLayout {
        #[command(subcommand)]
        action: TrayLayoutCmd,
    },
    /// Inspect or update ui_preferences.json
    UiPrefs {
        #[command(subcommand)]
        action: UiPrefsCmd,
    },
    /// Inspect or update user_memory.json flags and custom sort lists
    Memory {
        #[command(subcommand)]
        action: MemoryCmd,
    },
    /// List available terminals detected on this machine
    Terminals,
    /// Inspect or configure application binary paths and scan roots
    Paths {
        #[command(subcommand)]
        action: PathsCmd,
    },
    /// Show installed Antigravity version info
    AntigravityVersion,
    /// Show or note OS login auto-launch state
    AutoLaunch {
        #[arg(value_parser = ["status", "on", "off"])]
        state: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum NetworkCmd {
    Get,
    Set {
        #[arg(long)]
        ws_enabled: Option<bool>,
        #[arg(long)]
        ws_port: Option<u16>,
        #[arg(long)]
        report_enabled: Option<bool>,
        #[arg(long)]
        report_port: Option<u16>,
        #[arg(long)]
        report_token_env: Option<String>,
        #[arg(long)]
        proxy_enabled: Option<bool>,
        #[arg(long)]
        proxy_url: Option<String>,
        #[arg(long)]
        no_proxy: Option<String>,
        #[arg(long)]
        external_enabled: Option<bool>,
    },
}

#[derive(Subcommand)]
pub enum DiagnosticsCmd {
    Get,
    Set {
        #[arg(long)]
        enabled: Option<bool>,
        #[arg(long)]
        debug: Option<bool>,
    },
}

#[derive(Subcommand)]
pub enum RefreshCmd {
    Get,
    Set { platform: String, minutes: i32 },
}

#[derive(Subcommand)]
pub enum TrayLayoutCmd {
    Get,
    Set {
        #[arg(long)]
        file: PathBuf,
    },
}

#[derive(Subcommand)]
pub enum UiPrefsCmd {
    Get { key: Option<String> },
    Set { key: String, value: String },
    Unset { key: String },
}

#[derive(Subcommand)]
pub enum MemoryCmd {
    List,
    Dismiss { flag: String },
    SetList { key: String, items: String },
}

#[derive(Subcommand)]
pub enum PathsCmd {
    List,
    Set { platform: String, path: String },
    SetScanRoots { platform: String, roots: String },
}

#[derive(Tabled)]
struct ConfigRow {
    #[tabled(rename = "Key")]
    key: String,
    #[tabled(rename = "Value")]
    value: String,
    #[tabled(rename = "Section")]
    section: String,
}

fn format_display_value(val: &Value, secret: bool, reveal: bool) -> String {
    if secret && !reveal {
        if let Value::String(s) = val {
            return mask_secret(s);
        }
    }
    match val {
        Value::Null => "<null>".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub async fn run(ctx: &CliContext, cmd: ConfigCmd) -> Result<(), CliError> {
    match cmd {
        ConfigCmd::List { section, modified } => {
            let cfg = config_registry::load_config()?;
            let def = core_config::UserConfig::default();
            let mut rows = Vec::new();
            let mut json_map = serde_json::Map::new();
            for spec in config_registry::USER_CONFIG_SPECS {
                if let Some(sec) = &section {
                    if !spec.section.eq_ignore_ascii_case(sec) {
                        continue;
                    }
                }
                let val = config_registry::get_field(&cfg, spec)?;
                let def_val = config_registry::get_field(&def, spec)?;
                if modified && val == def_val {
                    continue;
                }
                json_map.insert(spec.key.to_string(), val.clone());
                rows.push(ConfigRow {
                    key: spec.key.to_string(),
                    value: format_display_value(&val, spec.secret, ctx.reveal_secrets),
                    section: spec.section.to_string(),
                });
            }
            if ctx.is_machine_output() {
                return ctx.emit_ok("config.list", &Value::Object(json_map));
            }
            if rows.is_empty() {
                println!("No matching configuration entries.");
            } else {
                println!("{}", Table::new(rows));
            }
            Ok(())
        }
        ConfigCmd::Get { key } => {
            let spec = config_registry::lookup(&key).ok_or_else(|| {
                CliError::not_found(format!("Unknown config key `{key}`"))
                    .with_hint("Run `cockpit config list` to view all 186 valid keys.")
            })?;
            let cfg = config_registry::load_config()?;
            let val = config_registry::get_field(&cfg, spec)?;
            if ctx.is_machine_output() {
                return ctx.emit_ok(
                    "config.get",
                    &json!({
                        "key": spec.key,
                        "field": spec.field,
                        "section": spec.section,
                        "value": if spec.secret && !ctx.reveal_secrets {
                            json!(format_display_value(&val, true, false))
                        } else {
                            val
                        },
                    }),
                );
            }
            println!("{}", format_display_value(&val, spec.secret, ctx.reveal_secrets));
            Ok(())
        }
        ConfigCmd::Set {
            key,
            value,
            stdin,
            value_env,
        } => {
            let spec = config_registry::lookup(&key).ok_or_else(|| {
                CliError::not_found(format!("Unknown config key `{key}`"))
                    .with_hint("Run `cockpit config list` to view all 186 valid keys.")
            })?;
            let raw = crate::output::resolve_secret_input(
                spec.key,
                value.as_deref(),
                value_env.as_deref(),
                None,
                stdin,
            )?
            .ok_or_else(|| {
                CliError::invalid_args(format!("Missing value for `{}`", spec.key))
                    .with_hint("Pass a value, --stdin, or --value-env <ENV>.")
            })?;
            let parsed = config_registry::parse_value(spec, &raw).map_err(CliError::invalid_args)?;
            if ctx.dry_run {
                return ctx.emit_ok(
                    "config.set",
                    &json!({
                        "dry_run": true,
                        "key": spec.key,
                        "field": spec.field,
                        "value": if spec.secret && !ctx.reveal_secrets {
                            json!(format_display_value(&parsed, true, false))
                        } else {
                            parsed
                        },
                    }),
                );
            }
            if crate::ipc_client::maybe_forward(
                ctx,
                "config.set",
                json!({ "field": spec.field, "value": parsed }),
            )
            .await?
            .is_none()
            {
                config_registry::set_field(spec, parsed.clone())?;
            }
            ctx.emit_ok(
                "config.set",
                &json!({
                    "key": spec.key,
                    "field": spec.field,
                    "value": if spec.secret && !ctx.reveal_secrets {
                        json!(format_display_value(&parsed, true, false))
                    } else {
                        parsed
                    },
                }),
            )
        }
        ConfigCmd::Unset { key } => {
            let spec = config_registry::lookup(&key)
                .ok_or_else(|| CliError::not_found(format!("Unknown config key `{key}`")))?;
            let cleared = match spec.kind {
                ConfigKind::OptString | ConfigKind::OptI32 => Value::Null,
                ConfigKind::String => Value::String(String::new()),
                ConfigKind::StringList => json!([]),
                _ => config_registry::default_value(spec)?,
            };
            if ctx.dry_run {
                return ctx.emit_ok(
                    "config.unset",
                    &json!({ "dry_run": true, "key": spec.key, "value": cleared }),
                );
            }
            if crate::ipc_client::maybe_forward(
                ctx,
                "config.set",
                json!({ "field": spec.field, "value": cleared }),
            )
            .await?
            .is_none()
            {
                config_registry::set_field(spec, cleared.clone())?;
            }
            ctx.emit_ok("config.unset", &json!({ "key": spec.key, "value": cleared }))
        }
        ConfigCmd::Reset { key, all } => {
            if all {
                if !ctx.dry_run && !ctx.confirm("Reset ALL 186 UserConfig fields to defaults?")? {
                    return Ok(());
                }
                if !ctx.dry_run {
                    if crate::ipc_client::maybe_forward(
                        ctx,
                        "config.reset",
                        json!({ "all": true }),
                    )
                    .await?
                    .is_none()
                    {
                        config_registry::reset_all()?;
                    }
                }
                return ctx.emit_ok(
                    "config.reset",
                    &json!({ "all": true, "dry_run": ctx.dry_run }),
                );
            }
            let Some(key) = key else {
                return Err(CliError::invalid_args("Specify a key or pass --all."));
            };
            let spec = config_registry::lookup(&key)
                .ok_or_else(|| CliError::not_found(format!("Unknown config key `{key}`")))?;
            let def = config_registry::default_value(spec)?;
            if !ctx.dry_run {
                if crate::ipc_client::maybe_forward(
                    ctx,
                    "config.reset",
                    json!({ "field": spec.field }),
                )
                .await?
                .is_none()
                {
                    config_registry::reset_field(spec)?;
                }
            }
            ctx.emit_ok(
                "config.reset",
                &json!({ "key": spec.key, "value": def, "dry_run": ctx.dry_run }),
            )
        }
        ConfigCmd::Diff => {
            Box::pin(run(
                ctx,
                ConfigCmd::List {
                    section: None,
                    modified: true,
                },
            ))
            .await
        }
        ConfigCmd::Edit => {
            let path = core_config::get_user_config_path().map_err(CliError::general)?;
            let editor = std::env::var("VISUAL")
                .or_else(|_| std::env::var("EDITOR"))
                .unwrap_or_else(|_| "vi".to_string());
            let status = std::process::Command::new(&editor)
                .arg(&path)
                .status()
                .map_err(|e| CliError::dependency(format!("Failed to launch `{editor}`: {e}")))?;
            if !status.success() {
                return Err(CliError::general(format!("Editor exited with {status}")));
            }
            let raw = std::fs::read_to_string(&path).map_err(|e| CliError::general(e.to_string()))?;
            serde_json::from_str::<core_config::UserConfig>(&raw)
                .map_err(|e| CliError::precondition(format!("Edited config.json is invalid: {e}")))?;
            ctx.emit_ok("config.edit", &json!({ "path": path, "valid": true }))
        }
        ConfigCmd::Validate => {
            let path = core_config::get_user_config_path().map_err(CliError::general)?;
            if !path.exists() {
                return ctx.emit_ok(
                    "config.validate",
                    &json!({ "path": path, "exists": false, "valid": true, "note": "Using defaults" }),
                );
            }
            let raw = std::fs::read_to_string(&path).map_err(|e| CliError::general(e.to_string()))?;
            serde_json::from_str::<core_config::UserConfig>(&raw).map_err(|e| {
                CliError::precondition(format!("Invalid JSON/schema in {}: {e}", path.display()))
            })?;
            ctx.emit_ok(
                "config.validate",
                &json!({ "path": path, "exists": true, "valid": true }),
            )
        }
        ConfigCmd::Schema => {
            let schema = config_registry::json_schema();
            println!("{}", serde_json::to_string_pretty(&schema).unwrap());
            Ok(())
        }
        ConfigCmd::Network { action } => match action {
            NetworkCmd::Get => {
                let cfg = config_registry::load_config()?;
                ctx.emit_ok(
                    "config.network.get",
                    &json!({
                        "ws_enabled": cfg.ws_enabled,
                        "ws_port": cfg.ws_port,
                        "report_enabled": cfg.report_enabled,
                        "report_port": cfg.report_port,
                        "report_token": cfg.report_token,
                        "global_proxy_enabled": cfg.global_proxy_enabled,
                        "global_proxy_url": cfg.global_proxy_url,
                        "global_proxy_no_proxy": cfg.global_proxy_no_proxy,
                        "external_network_enabled": cfg.external_network_enabled,
                    }),
                )
            }
            NetworkCmd::Set {
                ws_enabled,
                ws_port,
                report_enabled,
                report_port,
                report_token_env,
                proxy_enabled,
                proxy_url,
                no_proxy,
                external_enabled,
            } => {
                let report_token = match report_token_env {
                    Some(var) => Some(std::env::var(&var).map_err(|_| {
                        CliError::invalid_args(format!("Env var `{var}` not set"))
                    })?),
                    None => None,
                };
                let updated = core_config::patch_user_config(|c| {
                    if let Some(v) = ws_enabled { c.ws_enabled = v; }
                    if let Some(v) = ws_port { c.ws_port = v; }
                    if let Some(v) = report_enabled { c.report_enabled = v; }
                    if let Some(v) = report_port { c.report_port = v; }
                    if let Some(v) = report_token { c.report_token = v; }
                    if let Some(v) = proxy_enabled { c.global_proxy_enabled = v; }
                    if let Some(v) = proxy_url { c.global_proxy_url = v; }
                    if let Some(v) = no_proxy { c.global_proxy_no_proxy = v; }
                    if let Some(v) = external_enabled { c.external_network_enabled = v; }
                    Ok(())
                })?;
                ctx.emit_ok(
                    "config.network.set",
                    &json!({
                        "ws_enabled": updated.ws_enabled,
                        "ws_port": updated.ws_port,
                        "report_enabled": updated.report_enabled,
                        "report_port": updated.report_port,
                        "global_proxy_enabled": updated.global_proxy_enabled,
                        "global_proxy_url": updated.global_proxy_url,
                        "external_network_enabled": updated.external_network_enabled,
                    }),
                )
            }
        },
        ConfigCmd::Diagnostics { action } => match action {
            DiagnosticsCmd::Get => {
                let cfg = config_registry::load_config()?;
                ctx.emit_ok(
                    "config.diagnostics.get",
                    &json!({
                        "error_reporting_enabled": cfg.diagnostics_error_reporting_enabled,
                        "error_reporting_debug": cfg.diagnostics_error_reporting_debug,
                    }),
                )
            }
            DiagnosticsCmd::Set { enabled, debug } => {
                let updated = core_config::patch_user_config(|c| {
                    if let Some(v) = enabled { c.diagnostics_error_reporting_enabled = v; }
                    if let Some(v) = debug { c.diagnostics_error_reporting_debug = v; }
                    Ok(())
                })?;
                ctx.emit_ok(
                    "config.diagnostics.set",
                    &json!({
                        "error_reporting_enabled": updated.diagnostics_error_reporting_enabled,
                        "error_reporting_debug": updated.diagnostics_error_reporting_debug,
                    }),
                )
            }
        },
        ConfigCmd::Refresh { action } => match action {
            RefreshCmd::Get => {
                Box::pin(run(
                    ctx,
                    ConfigCmd::List {
                        section: Some("refresh".to_string()),
                        modified: false,
                    },
                ))
                .await
            }
            RefreshCmd::Set { platform, minutes } => {
                let norm = platform.trim().to_ascii_lowercase().replace('-', "_");
                let key = format!("refresh.{norm}");
                Box::pin(run(
                    ctx,
                    ConfigCmd::Set {
                        key,
                        value: Some(minutes.to_string()),
                        stdin: false,
                        value_env: None,
                    },
                ))
                .await
            }
        },
        ConfigCmd::TrayLayout { action } => match action {
            TrayLayoutCmd::Get => ctx.emit_ok("config.tray_layout.get", &tray_layout::load_tray_layout()),
            TrayLayoutCmd::Set { file } => {
                let raw = std::fs::read_to_string(&file).map_err(|e| CliError::general(e.to_string()))?;
                let parsed: tray_layout::TrayLayoutConfig =
                    serde_json::from_str(&raw).map_err(|e| CliError::invalid_args(e.to_string()))?;
                let saved = tray_layout::save_tray_layout(
                    parsed.sort_mode,
                    parsed.ordered_platform_ids,
                    parsed.tray_platform_ids,
                    Some(parsed.ordered_entry_ids),
                    Some(parsed.platform_groups),
                )?;
                ctx.emit_ok("config.tray_layout.set", &saved)
            }
        },
        ConfigCmd::UiPrefs { action } => match action {
            UiPrefsCmd::Get { key } => {
                let prefs = ui_preferences::load_ui_preferences()?;
                if let Some(k) = key {
                    let v = prefs.values.get(&k).cloned();
                    return ctx.emit_ok("config.ui_prefs.get", &json!({ "key": k, "value": v }));
                }
                ctx.emit_ok("config.ui_prefs.get", &prefs)
            }
            UiPrefsCmd::Set { key, value } => {
                let mut map = BTreeMap::new();
                map.insert(key, value);
                let saved = ui_preferences::save_ui_preferences(map)?;
                ctx.emit_ok("config.ui_prefs.set", &saved)
            }
            UiPrefsCmd::Unset { key } => {
                let mut map = BTreeMap::new();
                map.insert(key, String::new());
                let saved = ui_preferences::save_ui_preferences(map)?;
                ctx.emit_ok("config.ui_prefs.unset", &saved)
            }
        },
        ConfigCmd::Memory { action } => match action {
            MemoryCmd::List => ctx.emit_ok("config.memory.list", &user_memory::load_user_memory()?),
            MemoryCmd::Dismiss { flag } => {
                let saved = user_memory::mark_user_memory_dismissed(&flag)?;
                ctx.emit_ok("config.memory.dismiss", &saved)
            }
            MemoryCmd::SetList { key, items } => {
                let list: Vec<String> = items
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .collect();
                let saved = user_memory::save_user_memory_list(&key, list)?;
                ctx.emit_ok("config.memory.set_list", &saved)
            }
        },
        ConfigCmd::Terminals => {
            let candidates = ["Terminal", "iTerm", "Warp", "WezTerm", "Alacritty", "kitty", "ghostty", "wt", "pwsh", "gnome-terminal", "konsole"];
            let found: Vec<&str> = candidates
                .into_iter()
                .filter(|name| {
                    #[cfg(target_os = "macos")]
                    {
                        std::path::Path::new(&format!("/Applications/{name}.app")).exists()
                            || std::path::Path::new(&format!("/System/Applications/Utilities/{name}.app")).exists()
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        std::process::Command::new("which")
                            .arg(name)
                            .output()
                            .is_ok_and(|o| o.status.success())
                    }
                })
                .collect();
            ctx.emit_ok("config.terminals", &found)
        }
        ConfigCmd::Paths { action } => match action {
            PathsCmd::List => {
                Box::pin(run(
                    ctx,
                    ConfigCmd::List {
                        section: Some("paths".to_string()),
                        modified: false,
                    },
                ))
                .await
            }
            PathsCmd::Set { platform, path } => {
                let norm = platform.trim().to_ascii_lowercase().replace('-', "_");
                Box::pin(run(
                    ctx,
                    ConfigCmd::Set {
                        key: format!("paths.{norm}"),
                        value: Some(path),
                        stdin: false,
                        value_env: None,
                    },
                ))
                .await
            }
            PathsCmd::SetScanRoots { platform, roots } => {
                let norm = platform.trim().to_ascii_lowercase().replace('-', "_");
                Box::pin(run(
                    ctx,
                    ConfigCmd::Set {
                        key: format!("paths.{norm}.scan_roots"),
                        value: Some(roots),
                        stdin: false,
                        value_env: None,
                    },
                ))
                .await
            }
        },
        ConfigCmd::AntigravityVersion => {
            let info = cockpit_core::core_hooks::core_hooks()
                .resolve_antigravity_version(Some("antigravity"));
            ctx.emit_ok("config.antigravity_version", &info)
        }
        ConfigCmd::AutoLaunch { state } => {
            let cfg = config_registry::load_config()?;
            match state.as_deref().unwrap_or("status") {
                "on" => {
                    core_config::patch_user_config(|c| {
                        c.app_auto_launch_enabled = true;
                        Ok(())
                    })?;
                    ctx.emit_ok("config.auto_launch", &json!({ "enabled": true }))
                }
                "off" => {
                    core_config::patch_user_config(|c| {
                        c.app_auto_launch_enabled = false;
                        Ok(())
                    })?;
                    ctx.emit_ok("config.auto_launch", &json!({ "enabled": false }))
                }
                _ => ctx.emit_ok(
                    "config.auto_launch",
                    &json!({ "enabled": cfg.app_auto_launch_enabled }),
                ),
            }
        }
    }
}
