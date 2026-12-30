use clap::Subcommand;
use cockpit_core::models::{DefaultInstanceSettings, InstanceProfile, InstanceStore};
use cockpit_core::modules::{
    antigravity_legacy_instance, claude_instance, codebuddy_cn_instance, codebuddy_instance,
    codex_instance, cursor_instance, github_copilot_instance, grok_instance, instance,
    kiro_instance, qoder_instance, trae_instance, windsurf_instance, workbuddy_instance,
    zcode_instance,
};
use serde_json::json;
use std::str::FromStr;
use tabled::{Table, Tabled};

use crate::output::{CliContext, CliError};
use crate::platform::InstancePlatformId;

#[derive(Subcommand)]
pub enum InstanceCmd {
    /// Show default instance settings for a platform
    Defaults { platform: String },
    /// List instance profiles for a platform (all 15 instance stores)
    #[command(alias = "ls")]
    List { platform: String },
    /// Create a new instance profile
    Create {
        platform: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        dir: Option<String>,
        #[arg(long, allow_hyphen_values = true)]
        extra_args: Option<String>,
        #[arg(long)]
        bind: Option<String>,
        #[arg(long)]
        working_dir: Option<String>,
    },
    /// Update an existing instance profile
    Update {
        platform: String,
        instance: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, allow_hyphen_values = true)]
        extra_args: Option<String>,
        #[arg(long)]
        bind: Option<String>,
        #[arg(long)]
        unbind: bool,
        #[arg(long)]
        working_dir: Option<String>,
    },
    /// Delete an instance profile
    #[command(alias = "rm")]
    Delete { platform: String, instance: String },
    /// Clear cached PIDs across all instances for a platform
    ClearPids { platform: String },
}

#[derive(Tabled)]
struct InstanceRow {
    #[tabled(rename = "ID")]
    id: String,
    #[tabled(rename = "Name")]
    name: String,
    #[tabled(rename = "Bound Account")]
    bind: String,
    #[tabled(rename = "PID")]
    pid: String,
    #[tabled(rename = "User Data Dir")]
    dir: String,
}

pub fn load_store(p: InstancePlatformId) -> Result<InstanceStore, String> {
    match p {
        InstancePlatformId::Antigravity => instance::load_instance_store(),
        InstancePlatformId::AntigravityLegacy => antigravity_legacy_instance::load_instance_store(),
        InstancePlatformId::Codex => codex_instance::load_instance_store(),
        InstancePlatformId::Claude => claude_instance::load_instance_store(),
        InstancePlatformId::GithubCopilot => github_copilot_instance::load_instance_store(),
        InstancePlatformId::Windsurf => windsurf_instance::load_instance_store(),
        InstancePlatformId::Kiro => kiro_instance::load_instance_store(),
        InstancePlatformId::Cursor => cursor_instance::load_instance_store(),
        InstancePlatformId::Grok => grok_instance::load_instance_store(),
        InstancePlatformId::Codebuddy => codebuddy_instance::load_instance_store(),
        InstancePlatformId::CodebuddyCn => codebuddy_cn_instance::load_instance_store(),
        InstancePlatformId::Qoder => qoder_instance::load_instance_store(),
        InstancePlatformId::Zcode => zcode_instance::load_instance_store(),
        InstancePlatformId::Trae => trae_instance::load_instance_store(),
        InstancePlatformId::Workbuddy => workbuddy_instance::load_instance_store(),
    }
}

pub fn save_store(p: InstancePlatformId, store: &InstanceStore) -> Result<(), String> {
    match p {
        InstancePlatformId::Antigravity => instance::save_instance_store(store),
        InstancePlatformId::AntigravityLegacy => {
            antigravity_legacy_instance::save_instance_store(store)
        }
        InstancePlatformId::Codex => codex_instance::save_instance_store(store),
        InstancePlatformId::Claude => claude_instance::save_instance_store(store),
        InstancePlatformId::GithubCopilot => github_copilot_instance::save_instance_store(store),
        InstancePlatformId::Windsurf => windsurf_instance::save_instance_store(store),
        InstancePlatformId::Kiro => kiro_instance::save_instance_store(store),
        InstancePlatformId::Cursor => cursor_instance::save_instance_store(store),
        InstancePlatformId::Grok => grok_instance::save_instance_store(store),
        InstancePlatformId::Codebuddy => codebuddy_instance::save_instance_store(store),
        InstancePlatformId::CodebuddyCn => codebuddy_cn_instance::save_instance_store(store),
        InstancePlatformId::Qoder => qoder_instance::save_instance_store(store),
        InstancePlatformId::Zcode => zcode_instance::save_instance_store(store),
        InstancePlatformId::Trae => trae_instance::save_instance_store(store),
        InstancePlatformId::Workbuddy => workbuddy_instance::save_instance_store(store),
    }
}

fn defaults(p: InstancePlatformId) -> Result<DefaultInstanceSettings, String> {
    Ok(load_store(p)?.default_settings)
}

pub async fn run(ctx: &CliContext, cmd: InstanceCmd) -> Result<(), CliError> {
    match cmd {
        InstanceCmd::Defaults { platform } => {
            let pid = InstancePlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let def = defaults(pid).map_err(CliError::general)?;
            ctx.emit_ok("instance.defaults", &def)
        }
        InstanceCmd::List { platform } => {
            let pid = InstancePlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let store = load_store(pid).map_err(CliError::general)?;
            if ctx.is_machine_output() {
                return ctx.emit_ok("instance.list", &store.instances);
            }
            if store.instances.is_empty() {
                println!("No instances found for {}.", pid.as_str());
                return Ok(());
            }
            let rows: Vec<InstanceRow> = store
                .instances
                .iter()
                .map(|i| InstanceRow {
                    id: i.id.clone(),
                    name: i.name.clone(),
                    bind: i.bind_account_id.clone().unwrap_or_default(),
                    pid: i.last_pid.map(|p| p.to_string()).unwrap_or_default(),
                    dir: i.user_data_dir.clone(),
                })
                .collect();
            println!("{}", Table::new(rows));
            Ok(())
        }
        InstanceCmd::Create {
            platform,
            name,
            dir,
            extra_args,
            bind,
            working_dir,
        } => {
            let pid = InstancePlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let mut store = load_store(pid).map_err(CliError::general)?;
            let id = uuid::Uuid::new_v4().to_string();
            let user_data_dir = dir.unwrap_or_else(|| {
                ctx.resolve_data_dir()
                    .unwrap_or_default()
                    .join("instances")
                    .join(pid.as_str())
                    .join(&id)
                    .to_string_lossy()
                    .to_string()
            });
            let profile = InstanceProfile {
                id: id.clone(),
                name,
                user_data_dir,
                working_dir,
                extra_args: extra_args.unwrap_or_default(),
                bind_account_id: bind,
                model_routing: None,
                launch_mode: Default::default(),
                app_speed: Default::default(),
                created_at: chrono::Utc::now().timestamp_millis(),
                last_launched_at: None,
                last_pid: None,
            };
            if ctx.dry_run {
                return ctx.emit_ok(
                    "instance.create",
                    &json!({ "dry_run": true, "platform": pid.as_str(), "instance": profile }),
                );
            }
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "instance.create",
                json!({ "platform": pid.as_str(), "profile": profile }),
            )
            .await?
            {
                return ctx.emit_ok("instance.create", &val);
            }
            store.instances.push(profile.clone());
            save_store(pid, &store).map_err(CliError::general)?;
            ctx.emit_ok("instance.create", &profile)
        }
        InstanceCmd::Update {
            platform,
            instance: selector,
            name,
            extra_args,
            bind,
            unbind,
            working_dir,
        } => {
            let pid = InstancePlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let mut store = load_store(pid).map_err(CliError::general)?;
            let lower = selector.trim().to_ascii_lowercase();
            let idx = store
                .instances
                .iter()
                .position(|i| i.id == selector || i.name.to_ascii_lowercase() == lower)
                .ok_or_else(|| CliError::not_found(format!("Instance `{selector}` not found")))?;
            let inst = &mut store.instances[idx];
            if let Some(n) = name {
                inst.name = n;
            }
            if let Some(args) = extra_args {
                inst.extra_args = args;
            }
            if unbind {
                inst.bind_account_id = None;
            } else if let Some(b) = bind {
                inst.bind_account_id = Some(b);
            }
            if let Some(wd) = working_dir {
                inst.working_dir = Some(wd);
            }
            let updated = inst.clone();
            if !ctx.dry_run {
                if let Some(val) = crate::ipc_client::maybe_forward(
                    ctx,
                    "instance.update",
                    json!({
                        "platform": pid.as_str(),
                        "selector": selector,
                        "name": updated.name,
                        "extra_args": updated.extra_args,
                        "bind": updated.bind_account_id,
                        "unbind": unbind,
                        "working_dir": updated.working_dir,
                    }),
                )
                .await?
                {
                    return ctx.emit_ok("instance.update", &val);
                }
                save_store(pid, &store).map_err(CliError::general)?;
            }
            ctx.emit_ok("instance.update", &updated)
        }
        InstanceCmd::Delete {
            platform,
            instance: selector,
        } => {
            let pid = InstancePlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let mut store = load_store(pid).map_err(CliError::general)?;
            let lower = selector.trim().to_ascii_lowercase();
            let idx = store
                .instances
                .iter()
                .position(|i| i.id == selector || i.name.to_ascii_lowercase() == lower)
                .ok_or_else(|| CliError::not_found(format!("Instance `{selector}` not found")))?;
            let removed = store.instances[idx].clone();
            if !ctx.dry_run
                && !ctx.confirm(&format!(
                    "Delete instance `{}` ({})?",
                    removed.name, removed.id
                ))?
            {
                return Ok(());
            }
            if !ctx.dry_run {
                if let Some(val) = crate::ipc_client::maybe_forward(
                    ctx,
                    "instance.delete",
                    json!({ "platform": pid.as_str(), "selector": removed.id }),
                )
                .await?
                {
                    return ctx.emit_ok("instance.delete", &val);
                }
                store.instances.remove(idx);
                save_store(pid, &store).map_err(CliError::general)?;
            }
            ctx.emit_ok(
                "instance.delete",
                &json!({ "platform": pid.as_str(), "deleted": removed.id, "dry_run": ctx.dry_run }),
            )
        }
        InstanceCmd::ClearPids { platform } => {
            let pid = InstancePlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let mut store = load_store(pid).map_err(CliError::general)?;
            store.default_settings.last_pid = None;
            for inst in &mut store.instances {
                inst.last_pid = None;
            }
            if !ctx.dry_run {
                if let Some(val) = crate::ipc_client::maybe_forward(
                    ctx,
                    "instance.clear_pids",
                    json!({ "platform": pid.as_str() }),
                )
                .await?
                {
                    return ctx.emit_ok("instance.clear_pids", &val);
                }
                save_store(pid, &store).map_err(CliError::general)?;
            }
            ctx.emit_ok("instance.clear_pids", &json!({ "platform": pid.as_str() }))
        }
    }
}
