use clap::Subcommand;
use cockpit_core::modules::{
    account as ag_account, claude_account, codebuddy_account, codebuddy_cn_account, codex_account,
    cursor_account, github_copilot_account, grok_account, kiro_account, provider_current_state,
    qoder_account, trae_account, windsurf_account, workbuddy_account, zcode_account, zed_account,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::str::FromStr;
use tabled::{Table, Tabled};

use crate::output::{mask_email, CliContext, CliError};
use crate::platform::PlatformId;

#[derive(Subcommand)]
pub enum AccountCmd {
    /// List accounts for a platform (supports all 18 platforms/variants)
    #[command(alias = "ls")]
    List {
        platform: String,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        search: Option<String>,
    },
    /// Show the current active account for a platform
    Current { platform: String },
    /// Show full details for a single account
    Show { platform: String, selector: String },
    /// Switch active account for a platform
    Switch { platform: String, selector: String },
    /// Delete one or more accounts
    #[command(alias = "rm")]
    Delete {
        platform: String,
        selectors: Vec<String>,
    },
    /// Refresh token/quota for a single account or all accounts
    Refresh {
        platform: String,
        selector: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        current: bool,
    },
    /// Import accounts from a JSON file or stdin (`-`)
    ImportJson { platform: String, file: String },
    /// Export accounts JSON to stdout or a file
    Export {
        platform: String,
        #[arg(long)]
        out: Option<PathBuf>,
        selectors: Vec<String>,
    },
    /// View or modify tags on an account
    Tags {
        platform: String,
        selector: String,
        #[arg(long)]
        set: Option<String>,
        #[arg(long)]
        add: Option<String>,
        #[arg(long)]
        remove: Option<String>,
    },
    /// Print the on-disk accounts index file path
    IndexPath { platform: String },
    /// Import account(s) from the local IDE/CLI installation
    ImportLocal { platform: String },
    /// Start OAuth / device-code login flow (waits for completion unless --no-wait)
    Login {
        platform: String,
        /// Return verification URL/code without waiting for completion
        #[arg(long)]
        no_wait: bool,
        /// Open verification URL in default system browser automatically
        #[arg(long)]
        open: bool,
    },
    /// Cancel a pending OAuth login flow
    LoginCancel {
        platform: String,
        #[arg(long)]
        login_id: Option<String>,
    },
    /// Submit a pasted OAuth callback URL for a pending login flow
    LoginCallback {
        platform: String,
        login_id: String,
        callback_url: String,
    },
    /// Query or claim daily check-in (Trae variants, CodeBuddy CN)
    Checkin {
        platform: String,
        selector: String,
        #[arg(long)]
        claim: bool,
        #[arg(long)]
        device_id: Option<String>,
    },
    /// Sync accounts between CodeBuddy CN and WorkBuddy
    Sync {
        /// Source platform (`codebuddy-cn` or `workbuddy`)
        from: String,
        /// Target platform (`workbuddy` or `codebuddy-cn`)
        to: String,
    },
    /// Merge local WorkBuddy sessions from explicit source UID(s) into a target UID
    MergeWorkbuddySessions {
        /// Source account UIDs (comma-separated or multiple args)
        #[arg(required = true)]
        source_uids: Vec<String>,
        /// Target account UID
        #[arg(long)]
        target: String,
        /// Optional WorkBuddy runtime/config directory override
        #[arg(long)]
        runtime_dir: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct NormalizedAccount {
    pub id: String,
    pub email: String,
    pub name: String,
    pub plan: String,
    pub tags: Vec<String>,
    pub raw: Value,
}

#[derive(Tabled)]
struct AccountRow {
    #[tabled(rename = "#")]
    idx: usize,
    #[tabled(rename = "Active")]
    active: &'static str,
    #[tabled(rename = "ID")]
    id: String,
    #[tabled(rename = "Email/User")]
    email: String,
    #[tabled(rename = "Plan")]
    plan: String,
    #[tabled(rename = "Tags")]
    tags: String,
}

fn str_field(v: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return s.to_string();
            }
        }
    }
    String::new()
}

fn tags_field(v: &Value) -> Vec<String> {
    v.get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn normalize_value(raw: Value) -> NormalizedAccount {
    let id = str_field(&raw, &["id"]);
    let email = str_field(
        &raw,
        &["email", "github_email", "github_login", "username", "name"],
    );
    let name = str_field(&raw, &["name", "display_name", "label", "github_login"]);
    let plan = str_field(
        &raw,
        &[
            "plan_type",
            "plan",
            "copilot_plan",
            "membership_type",
            "subscription_tier",
            "tier",
        ],
    );
    let tags = tags_field(&raw);
    NormalizedAccount {
        id,
        email,
        name,
        plan,
        tags,
        raw,
    }
}

pub fn list_platform_accounts(platform: PlatformId) -> Result<Vec<NormalizedAccount>, String> {
    let vals: Vec<Value> = match platform {
        PlatformId::Antigravity => ag_account::list_accounts()?
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::Codex => codex_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::Claude => claude_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::GithubCopilot => github_copilot_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::Windsurf => windsurf_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::Kiro => kiro_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::Cursor => cursor_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::Grok => grok_account::list_accounts_checked()?
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::Codebuddy => codebuddy_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::CodebuddyCn => codebuddy_cn_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::Workbuddy => workbuddy_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::WorkbuddyAi => cockpit_core::modules::workbuddy_ai_account::list()?
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::Qoder => qoder_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::Zed => zed_account::list_accounts()
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::Zcode => zcode_account::list_accounts_checked()?
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect(),
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => {
            let target = trae_account::TraePlatformKind::parse(platform.trae_platform_key())
                .unwrap_or(trae_account::TraePlatformKind::Trae);
            trae_account::list_accounts()
                .into_iter()
                .filter(|a| trae_account::resolve_account_platform_kind(a) == target)
                .filter_map(|a| serde_json::to_value(a).ok())
                .collect()
        }
    };
    Ok(vals.into_iter().map(normalize_value).collect())
}

pub fn current_account_id(platform: PlatformId) -> Option<String> {
    match platform {
        PlatformId::Antigravity => ag_account::get_current_account_id().ok().flatten(),
        PlatformId::Codex => codex_account::get_current_account().map(|a| a.id),
        other => provider_current_state::get_current_account_id(other.provider_key())
            .ok()
            .flatten(),
    }
}

pub fn resolve_selector<'a>(
    accounts: &'a [NormalizedAccount],
    current_id: Option<&str>,
    selector: &str,
) -> Result<&'a NormalizedAccount, CliError> {
    let sel = selector.trim();
    if sel.eq_ignore_ascii_case("current") {
        let id = current_id.ok_or_else(|| CliError::not_found("No current active account set"))?;
        return accounts
            .iter()
            .find(|a| a.id == id)
            .ok_or_else(|| CliError::not_found(format!("Current account `{id}` not found in store")));
    }
    if let Some(idx_str) = sel.strip_prefix('@') {
        let idx: usize = idx_str
            .parse()
            .map_err(|_| CliError::invalid_args(format!("Invalid index selector `{sel}`")))?;
        return accounts
            .get(idx.saturating_sub(1))
            .ok_or_else(|| CliError::not_found(format!("No account at index {idx}")));
    }
    if let Some(found) = accounts.iter().find(|a| a.id == sel) {
        return Ok(found);
    }
    let lower = sel.to_ascii_lowercase();
    if let Some(found) = accounts
        .iter()
        .find(|a| a.email.to_ascii_lowercase() == lower)
    {
        return Ok(found);
    }
    if let Some(found) = accounts
        .iter()
        .find(|a| !a.name.is_empty() && a.name.to_ascii_lowercase() == lower)
    {
        return Ok(found);
    }
    let prefix_matches: Vec<&NormalizedAccount> = accounts
        .iter()
        .filter(|a| {
            a.id.to_ascii_lowercase().starts_with(&lower)
                || a.email.to_ascii_lowercase().starts_with(&lower)
        })
        .collect();
    match prefix_matches.len() {
        1 => Ok(prefix_matches[0]),
        0 => Err(CliError::not_found(format!("Account `{sel}` not found"))),
        _ => {
            let candidates: Vec<String> = prefix_matches.iter().map(|a| a.id.clone()).collect();
            Err(
                CliError::invalid_args(format!("Ambiguous account selector `{sel}`"))
                    .with_details(json!({ "candidates": candidates })),
            )
        }
    }
}

async fn refresh_one(platform: PlatformId, account_id: &str) -> Result<Value, String> {
    match platform {
        PlatformId::Antigravity => {
            let mut acc = ag_account::load_account(account_id)?;
            let quota = ag_account::fetch_quota_with_fresh_token(&mut acc, true)
                .await
                .map_err(|e| e.to_string())?;
            serde_json::to_value(quota).map_err(|e| e.to_string())
        }
        PlatformId::Codex => {
            let acc = codex_account::refresh_account_profile(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Claude => {
            let acc = claude_account::refresh_account_quota(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::GithubCopilot => {
            let acc = github_copilot_account::refresh_account_token(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Windsurf => {
            let acc = windsurf_account::refresh_account_token(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Kiro => {
            let acc = kiro_account::refresh_account_token(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Cursor => {
            let acc = cursor_account::refresh_account_async(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Grok => {
            let acc = grok_account::refresh_account(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Codebuddy => {
            let acc = codebuddy_account::refresh_account_token(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::CodebuddyCn => {
            let acc = codebuddy_cn_account::refresh_account_token(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Workbuddy => {
            let acc = workbuddy_account::refresh_account_token(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::WorkbuddyAi => {
            let _guard = cockpit_core::modules::workbuddy_ai_account::RefreshGuard::acquire(account_id)?;
            let previous = cockpit_core::modules::workbuddy_ai_account::load(account_id)?;
            let session = previous
                .auth_raw
                .as_ref()
                .ok_or("WORKBUDDY_AI_MISSING_SESSION")?;
            let renewed = cockpit_core::modules::workbuddy_ai_oauth::renew_auth(session).await?;
            let saved = cockpit_core::modules::workbuddy_ai_account::store_refreshed_session(&previous, renewed)?;
            let usage = cockpit_core::modules::workbuddy_ai_oauth::credit_usage(
                saved.auth_raw.as_ref().ok_or("WORKBUDDY_AI_MISSING_SESSION")?,
            )
            .await;
            let updated = cockpit_core::modules::workbuddy_ai_account::update_quota(
                &saved.id,
                &saved.access_token,
                usage,
            )?;
            serde_json::to_value(updated).map_err(|e| e.to_string())
        }
        PlatformId::Qoder => Err("Qoder single-account refresh uses token refresh API via GUI/Phase 4".to_string()),
        PlatformId::Zed => {
            let acc = zed_account::refresh_account(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Zcode => {
            let acc = zcode_account::refresh_account_quota(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => {
            let acc = trae_account::refresh_account_async(account_id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
    }
}

async fn refresh_all(platform: PlatformId) -> Result<Value, String> {
    let count: usize = match platform {
        PlatformId::Antigravity => {
            ag_account::refresh_all_quotas_logic(ag_account::QuotaRefreshTrigger::ManualBatch)
                .await?
                .success
        }
        PlatformId::Codex => {
            let ids: Vec<String> = codex_account::list_accounts().into_iter().map(|a| a.id).collect();
            let mut ok = 0usize;
            for id in ids {
                if codex_account::refresh_account_profile(&id).await.is_ok() {
                    ok += 1;
                }
            }
            ok
        }
        PlatformId::Claude => claude_account::refresh_all_quotas()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        PlatformId::GithubCopilot => github_copilot_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        PlatformId::Windsurf => windsurf_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        PlatformId::Kiro => kiro_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        PlatformId::Cursor => cursor_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        PlatformId::Grok => grok_account::refresh_all_accounts()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        PlatformId::Codebuddy => codebuddy_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        PlatformId::CodebuddyCn => codebuddy_cn_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        PlatformId::Workbuddy => workbuddy_account::refresh_all_tokens()
            .await?
            .into_iter()
            .filter(|(_, r)| r.is_ok())
            .count(),
        PlatformId::WorkbuddyAi => {
            let accounts = cockpit_core::modules::workbuddy_ai_account::list()?;
            let mut ok = 0usize;
            for acc in accounts {
                if refresh_one(PlatformId::WorkbuddyAi, &acc.id).await.is_ok() {
                    ok += 1;
                }
            }
            ok
        }
        PlatformId::Qoder => cockpit_core::modules::qoder_oauth::refresh_all_accounts_from_openapi()
            .await?
            .max(0) as usize,
        PlatformId::Zed => zed_account::refresh_all_accounts().await?.len(),
        PlatformId::Zcode => zcode_account::refresh_all_accounts().await?.max(0) as usize,
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => {
            let kind = trae_account::TraePlatformKind::parse(platform.trae_platform_key())
                .unwrap_or(trae_account::TraePlatformKind::Trae);
            trae_account::refresh_tokens_for_platform(kind)
                .await?
                .into_iter()
                .filter(|(_, r)| r.is_ok())
                .count()
        }
    };
    Ok(json!({ "platform": platform.as_str(), "refreshed": count }))
}

fn delete_ids(platform: PlatformId, ids: &[String]) -> Result<(), String> {
    match platform {
        PlatformId::Antigravity => ag_account::delete_accounts(ids),
        PlatformId::Codex => {
            for id in ids {
                codex_account::delete_account_file(id)?;
            }
            Ok(())
        }
        PlatformId::Claude => claude_account::remove_accounts(ids),
        PlatformId::GithubCopilot => github_copilot_account::remove_accounts(ids),
        PlatformId::Windsurf => windsurf_account::remove_accounts(ids),
        PlatformId::Kiro => kiro_account::remove_accounts(ids),
        PlatformId::Cursor => cursor_account::remove_accounts(ids),
        PlatformId::Grok => grok_account::remove_accounts(ids),
        PlatformId::Codebuddy => codebuddy_account::remove_accounts(ids),
        PlatformId::CodebuddyCn => codebuddy_cn_account::remove_accounts(ids),
        PlatformId::Workbuddy => workbuddy_account::remove_accounts(ids),
        PlatformId::WorkbuddyAi => cockpit_core::modules::workbuddy_ai_account::delete(ids.to_vec()),
        PlatformId::Qoder => qoder_account::remove_accounts(ids),
        PlatformId::Zed => zed_account::remove_accounts(ids),
        PlatformId::Zcode => zcode_account::remove_accounts(ids),
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => trae_account::remove_accounts(ids),
    }
}

fn set_tags(platform: PlatformId, id: &str, tags: Vec<String>) -> Result<(), String> {
    match platform {
        PlatformId::Antigravity => ag_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::Codex => codex_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::Claude => claude_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::GithubCopilot => github_copilot_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::Windsurf => windsurf_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::Kiro => kiro_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::Cursor => cursor_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::Grok => grok_account::update_tags(id, tags).map(|_| ()),
        PlatformId::Codebuddy => codebuddy_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::CodebuddyCn => codebuddy_cn_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::Workbuddy => workbuddy_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::WorkbuddyAi => {
            cockpit_core::modules::workbuddy_ai_account::update_tags(id, tags).map(|_| ())
        }
        PlatformId::Qoder => qoder_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::Zed => zed_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::Zcode => zcode_account::update_account_tags(id, tags).map(|_| ()),
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => trae_account::update_account_tags(id, tags).map(|_| ()),
    }
}

fn export_json(platform: PlatformId, ids: &[String]) -> Result<String, String> {
    match platform {
        PlatformId::Antigravity => {
            let accounts = ag_account::list_accounts()?;
            let selected: Vec<_> = if ids.is_empty() {
                accounts
            } else {
                accounts.into_iter().filter(|a| ids.contains(&a.id)).collect()
            };
            serde_json::to_string_pretty(&selected).map_err(|e| e.to_string())
        }
        PlatformId::Codex => codex_account::export_accounts(ids),
        PlatformId::Claude => claude_account::export_accounts(ids),
        PlatformId::GithubCopilot => github_copilot_account::export_accounts(ids),
        PlatformId::Windsurf => windsurf_account::export_accounts(ids),
        PlatformId::Kiro => kiro_account::export_accounts(ids),
        PlatformId::Cursor => cursor_account::export_accounts(ids),
        PlatformId::Grok => grok_account::export_accounts(ids),
        PlatformId::Codebuddy => codebuddy_account::export_accounts(ids),
        PlatformId::CodebuddyCn => codebuddy_cn_account::export_accounts(ids),
        PlatformId::Workbuddy => workbuddy_account::export_accounts(ids),
        PlatformId::WorkbuddyAi => cockpit_core::modules::workbuddy_ai_account::export_accounts(ids),
        PlatformId::Qoder => qoder_account::export_accounts(ids),
        PlatformId::Zed => zed_account::export_accounts(ids),
        PlatformId::Zcode => zcode_account::export_accounts(ids),
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => trae_account::export_accounts(ids),
    }
}

async fn import_json(platform: PlatformId, content: &str) -> Result<Value, String> {
    let count = match platform {
        PlatformId::Antigravity => {
            let items: Vec<cockpit_core::models::Account> =
                serde_json::from_str(content).map_err(|e| e.to_string())?;
            let n = items.len();
            for acc in items {
                ag_account::save_account(&acc)?;
            }
            n
        }
        PlatformId::Codex => codex_account::import_from_json(content).await?.len(),
        PlatformId::Claude => claude_account::import_from_json(content)?.len(),
        PlatformId::GithubCopilot => github_copilot_account::import_from_json(content)?.len(),
        PlatformId::Windsurf => windsurf_account::import_from_json(content)?.len(),
        PlatformId::Kiro => kiro_account::import_from_json(content)?.len(),
        PlatformId::Cursor => cursor_account::import_from_json(content)?.len(),
        PlatformId::Grok => grok_account::import_from_json(content)?.len(),
        PlatformId::Codebuddy => codebuddy_account::import_from_json(content)?.len(),
        PlatformId::CodebuddyCn => codebuddy_cn_account::import_from_json(content)?.len(),
        PlatformId::Workbuddy => workbuddy_account::import_from_json(content)?.len(),
        PlatformId::WorkbuddyAi => cockpit_core::modules::workbuddy_ai_account::import_json(content)?.len(),
        PlatformId::Qoder => qoder_account::import_from_json(content)?.len(),
        PlatformId::Zed => zed_account::import_from_json(content)?.len(),
        PlatformId::Zcode => zcode_account::import_from_json(content)?.len(),
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => trae_account::import_from_json(content)?.len(),
    };
    Ok(json!({ "platform": platform.as_str(), "imported": count }))
}

async fn switch_account(platform: PlatformId, id: &str) -> Result<Value, String> {
    match platform {
        PlatformId::Antigravity => {
            let acc = ag_account::switch_account_internal(id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Codex => {
            let acc = codex_account::switch_account_managed(id).await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Claude => {
            claude_account::inject_to_claude(id)?;
            provider_current_state::set_current_account_id(platform.provider_key(), Some(id))?;
            Ok(json!({ "platform": "claude", "switched_to": id }))
        }
        PlatformId::Cursor => {
            cursor_account::inject_to_cursor(id)?;
            provider_current_state::set_current_account_id(platform.provider_key(), Some(id))?;
            Ok(json!({ "platform": "cursor", "switched_to": id }))
        }
        PlatformId::Grok => {
            grok_account::inject_to_default(id)?;
            provider_current_state::set_current_account_id(platform.provider_key(), Some(id))?;
            Ok(json!({ "platform": "grok", "switched_to": id }))
        }
        PlatformId::Qoder => {
            qoder_account::inject_to_qoder(id)?;
            provider_current_state::set_current_account_id(platform.provider_key(), Some(id))?;
            Ok(json!({ "platform": "qoder", "switched_to": id }))
        }
        PlatformId::Zed => {
            zed_account::inject_account(id)?;
            zed_account::set_current_account_id(Some(id))?;
            Ok(json!({ "platform": "zed", "switched_to": id }))
        }
        PlatformId::Zcode => {
            zcode_account::inject_to_default(id)?;
            provider_current_state::set_current_account_id(platform.provider_key(), Some(id))?;
            Ok(json!({ "platform": "zcode", "switched_to": id }))
        }
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => {
            let pk = platform.trae_platform_key().unwrap_or("trae");
            let kind = trae_account::TraePlatformKind::parse(Some(pk))?;
            trae_account::inject_to_trae_for_platform(kind, id)?;
            provider_current_state::set_current_account_id(pk, Some(id))?;
            Ok(json!({ "platform": pk, "switched_to": id }))
        }
        PlatformId::GithubCopilot
        | PlatformId::Windsurf
        | PlatformId::Kiro
        | PlatformId::Codebuddy
        | PlatformId::CodebuddyCn
        | PlatformId::Workbuddy => {
            // Update active account marker; VS Code injection is orchestrated cleanly when editor path is configured.
            provider_current_state::set_current_account_id(platform.provider_key(), Some(id))?;
            Ok(json!({
                "platform": platform.as_str(),
                "switched_to": id,
                "note": "Active account pointer updated in provider_current_accounts.json"
            }))
        }
        PlatformId::WorkbuddyAi => {
            cockpit_core::modules::workbuddy_ai_account::switch(id)?;
            Ok(json!({
                "platform": platform.as_str(),
                "switched_to": id,
            }))
        }
    }
}

pub async fn run(ctx: &CliContext, cmd: AccountCmd) -> Result<(), CliError> {
    match cmd {
        AccountCmd::List {
            platform,
            tag,
            search,
        } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let mut accounts = list_platform_accounts(pid).map_err(CliError::general)?;
            let cur = current_account_id(pid);
            if let Some(t) = &tag {
                let tl = t.to_ascii_lowercase();
                accounts.retain(|a| a.tags.iter().any(|x| x.to_ascii_lowercase() == tl));
            }
            if let Some(q) = &search {
                let ql = q.to_ascii_lowercase();
                accounts.retain(|a| {
                    a.id.to_ascii_lowercase().contains(&ql)
                        || a.email.to_ascii_lowercase().contains(&ql)
                        || a.name.to_ascii_lowercase().contains(&ql)
                });
            }
            if ctx.is_machine_output() {
                let raw: Vec<Value> = accounts
                    .into_iter()
                    .map(|mut a| {
                        if let Value::Object(ref mut m) = a.raw {
                            m.insert("is_current".to_string(), json!(cur.as_deref() == Some(&a.id)));
                        }
                        a.raw
                    })
                    .collect();
                return ctx.emit_ok("account.list", &raw);
            }
            if accounts.is_empty() {
                println!("No accounts found for {}.", pid.as_str());
                return Ok(());
            }
            let rows: Vec<AccountRow> = accounts
                .iter()
                .enumerate()
                .map(|(i, a)| AccountRow {
                    idx: i + 1,
                    active: if cur.as_deref() == Some(&a.id) { "*" } else { "" },
                    id: a.id.clone(),
                    email: if ctx.mask {
                        mask_email(&a.email)
                    } else {
                        a.email.clone()
                    },
                    plan: a.plan.clone(),
                    tags: a.tags.join(", "),
                })
                .collect();
            println!("{}", Table::new(rows));
            Ok(())
        }
        AccountCmd::Current { platform } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let cur = current_account_id(pid);
            let accounts = list_platform_accounts(pid).map_err(CliError::general)?;
            let detail = cur
                .as_deref()
                .and_then(|id| accounts.iter().find(|a| a.id == id))
                .map(|a| a.raw.clone());
            ctx.emit_ok(
                "account.current",
                &json!({
                    "platform": pid.as_str(),
                    "account_id": cur,
                    "account": detail,
                }),
            )
        }
        AccountCmd::Show { platform, selector } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let accounts = list_platform_accounts(pid).map_err(CliError::general)?;
            let cur = current_account_id(pid);
            let acc = resolve_selector(&accounts, cur.as_deref(), &selector)?;
            ctx.emit_ok("account.show", &acc.raw)
        }
        AccountCmd::Switch { platform, selector } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let accounts = list_platform_accounts(pid).map_err(CliError::general)?;
            let cur = current_account_id(pid);
            let acc = resolve_selector(&accounts, cur.as_deref(), &selector)?;
            if ctx.dry_run {
                return ctx.emit_ok(
                    "account.switch",
                    &json!({ "dry_run": true, "platform": pid.as_str(), "account_id": acc.id }),
                );
            }
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "account.switch",
                json!({ "platform": pid.as_str(), "account_id": acc.id }),
            )
            .await?
            {
                return ctx.emit_ok("account.switch", &val);
            }
            let res = switch_account(pid, &acc.id).await.map_err(CliError::general)?;
            ctx.emit_ok("account.switch", &res)
        }
        AccountCmd::Delete {
            platform,
            selectors,
        } => {
            if selectors.is_empty() {
                return Err(CliError::invalid_args("Provide at least one account selector."));
            }
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let accounts = list_platform_accounts(pid).map_err(CliError::general)?;
            let cur = current_account_id(pid);
            let mut ids = Vec::new();
            for sel in &selectors {
                let acc = resolve_selector(&accounts, cur.as_deref(), sel)?;
                ids.push(acc.id.clone());
            }
            if !ctx.dry_run
                && !ctx.confirm(&format!(
                    "Delete {} {} account(s)?",
                    ids.len(),
                    pid.as_str()
                ))?
            {
                return Ok(());
            }
            if !ctx.dry_run {
                if let Some(val) = crate::ipc_client::maybe_forward(
                    ctx,
                    "account.delete",
                    json!({ "platform": pid.as_str(), "ids": ids }),
                )
                .await?
                {
                    return ctx.emit_ok("account.delete", &val);
                }
                delete_ids(pid, &ids).map_err(CliError::general)?;
            }
            ctx.emit_ok(
                "account.delete",
                &json!({ "platform": pid.as_str(), "deleted": ids, "dry_run": ctx.dry_run }),
            )
        }
        AccountCmd::Refresh {
            platform,
            selector,
            all,
            current,
        } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            if all || (selector.is_none() && !current) {
                if let Some(val) = crate::ipc_client::maybe_forward(
                    ctx,
                    "account.refresh",
                    json!({ "platform": pid.as_str() }),
                )
                .await?
                {
                    return ctx.emit_ok("account.refresh", &val);
                }
                let res = refresh_all(pid).await.map_err(CliError::network)?;
                return ctx.emit_ok("account.refresh", &res);
            }
            let accounts = list_platform_accounts(pid).map_err(CliError::general)?;
            let cur = current_account_id(pid);
            let sel = if current {
                "current"
            } else {
                selector.as_deref().unwrap_or("current")
            };
            let acc = resolve_selector(&accounts, cur.as_deref(), sel)?;
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "account.refresh",
                json!({ "platform": pid.as_str(), "account_id": acc.id }),
            )
            .await?
            {
                return ctx.emit_ok("account.refresh", &val);
            }
            let res = refresh_one(pid, &acc.id).await.map_err(CliError::network)?;
            ctx.emit_ok("account.refresh", &res)
        }
        AccountCmd::ImportJson { platform, file } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let raw = if file == "-" {
                use std::io::Read;
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .map_err(|e| CliError::general(e.to_string()))?;
                buf
            } else {
                std::fs::read_to_string(&file).map_err(|e| CliError::general(e.to_string()))?
            };
            if ctx.dry_run {
                return ctx.emit_ok(
                    "account.import_json",
                    &json!({ "dry_run": true, "platform": pid.as_str(), "bytes": raw.len() }),
                );
            }
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "account.import_json",
                json!({ "platform": pid.as_str(), "content": raw }),
            )
            .await?
            {
                return ctx.emit_ok("account.import_json", &val);
            }
            let res = import_json(pid, &raw).await.map_err(CliError::general)?;
            ctx.emit_ok("account.import_json", &res)
        }
        AccountCmd::Export {
            platform,
            out,
            selectors,
        } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let accounts = list_platform_accounts(pid).map_err(CliError::general)?;
            let cur = current_account_id(pid);
            let mut ids = Vec::new();
            for sel in &selectors {
                ids.push(resolve_selector(&accounts, cur.as_deref(), sel)?.id.clone());
            }
            let raw = export_json(pid, &ids).map_err(CliError::general)?;
            if let Some(path) = out {
                cockpit_core::modules::atomic_write::write_string_atomic(&path, &raw)
                    .map_err(CliError::general)?;
                return ctx.emit_ok(
                    "account.export",
                    &json!({ "platform": pid.as_str(), "path": path, "bytes": raw.len() }),
                );
            }
            if ctx.is_machine_output() {
                let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::String(raw));
                return ctx.emit_ok("account.export", &parsed);
            }
            println!("{raw}");
            Ok(())
        }
        AccountCmd::Tags {
            platform,
            selector,
            set,
            add,
            remove,
        } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let accounts = list_platform_accounts(pid).map_err(CliError::general)?;
            let cur = current_account_id(pid);
            let acc = resolve_selector(&accounts, cur.as_deref(), &selector)?;
            let mut tags = acc.tags.clone();
            if let Some(ref s) = set {
                tags = s
                    .split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(ToString::to_string)
                    .collect();
            }
            if let Some(ref a) = add {
                for t in a.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    if !tags.iter().any(|x| x == t) {
                        tags.push(t.to_string());
                    }
                }
            }
            if let Some(ref r) = remove {
                let rm: Vec<&str> = r.split(',').map(str::trim).filter(|t| !t.is_empty()).collect();
                tags.retain(|x| !rm.contains(&x.as_str()));
            }
            if set.is_some() || add.is_some() || remove.is_some() {
                if !ctx.dry_run {
                    if let Some(val) = crate::ipc_client::maybe_forward(
                        ctx,
                        "account.tags",
                        json!({ "platform": pid.as_str(), "account_id": acc.id, "tags": tags }),
                    )
                    .await?
                    {
                        return ctx.emit_ok("account.tags", &val);
                    }
                    set_tags(pid, &acc.id, tags.clone()).map_err(CliError::general)?;
                }
            }
            ctx.emit_ok(
                "account.tags",
                &json!({ "platform": pid.as_str(), "account_id": acc.id, "tags": tags }),
            )
        }
        AccountCmd::IndexPath { platform } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let path = ctx.resolve_data_dir()?.join(pid.index_filename());
            if ctx.is_machine_output() {
                return ctx.emit_ok("account.index_path", &json!({ "platform": pid.as_str(), "path": path }));
            }
            println!("{}", path.display());
            Ok(())
        }
        AccountCmd::ImportLocal { platform } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            if ctx.dry_run {
                return ctx.emit_ok(
                    "account.import_local",
                    &json!({ "dry_run": true, "platform": pid.as_str() }),
                );
            }
            let res = import_local(pid).await.map_err(CliError::general)?;
            ctx.emit_ok("account.import_local", &res)
        }
        AccountCmd::Login {
            platform,
            no_wait,
            open,
        } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let started = oauth_start(pid).await.map_err(CliError::network)?;
            let login_id = started
                .get("loginId")
                .or_else(|| started.get("login_id"))
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let verify_url = started
                .get("verificationUriComplete")
                .or_else(|| started.get("verification_uri_complete"))
                .or_else(|| started.get("authUrl"))
                .or_else(|| started.get("auth_url"))
                .or_else(|| started.get("verificationUri"))
                .or_else(|| started.get("verification_uri"))
                .and_then(Value::as_str)
                .map(ToString::to_string);
            if open {
                if let Some(ref url) = verify_url {
                    let _ = crate::cli_host::open_with_os(url);
                }
            }
            if no_wait {
                return ctx.emit_ok("account.login.start", &started);
            }
            if !ctx.is_machine_output() {
                eprintln!("Started {} login.", pid.as_str());
                if let Some(ref url) = verify_url {
                    eprintln!("Open URL: {url}");
                }
                if let Some(code) = started
                    .get("userCode")
                    .or_else(|| started.get("user_code"))
                    .and_then(Value::as_str)
                {
                    eprintln!("User code: {code}");
                }
                if let Some(ref id) = login_id {
                    eprintln!("Login ID: {id}");
                }
            }
            let lid = login_id.ok_or_else(|| {
                CliError::general("OAuth start response did not include a login ID")
            })?;
            let done = oauth_complete(pid, &lid).await.map_err(CliError::network)?;
            ctx.emit_ok("account.login.complete", &done)
        }
        AccountCmd::LoginCancel { platform, login_id } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            oauth_cancel(pid, login_id.as_deref()).map_err(CliError::general)?;
            ctx.emit_ok(
                "account.login.cancel",
                &json!({ "platform": pid.as_str(), "login_id": login_id }),
            )
        }
        AccountCmd::LoginCallback {
            platform,
            login_id,
            callback_url,
        } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            oauth_submit_callback(pid, &login_id, &callback_url).map_err(CliError::general)?;
            ctx.emit_ok(
                "account.login.callback",
                &json!({ "platform": pid.as_str(), "login_id": login_id, "submitted": true }),
            )
        }
        AccountCmd::Checkin {
            platform,
            selector,
            claim,
            device_id,
        } => {
            let pid = PlatformId::from_str(&platform).map_err(CliError::invalid_args)?;
            let accounts = list_platform_accounts(pid).map_err(CliError::general)?;
            let cur = current_account_id(pid);
            let acc = resolve_selector(&accounts, cur.as_deref(), &selector)?;
            let res = run_checkin(pid, &acc.id, claim, device_id.as_deref())
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("account.checkin", &res)
        }
        AccountCmd::Sync { from, to } => {
            let src = PlatformId::from_str(&from).map_err(CliError::invalid_args)?;
            let dst = PlatformId::from_str(&to).map_err(CliError::invalid_args)?;
            if ctx.dry_run {
                return ctx.emit_ok(
                    "account.sync",
                    &json!({ "dry_run": true, "from": src.as_str(), "to": dst.as_str() }),
                );
            }
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "account.sync",
                json!({ "from": src.as_str(), "to": dst.as_str() }),
            )
            .await?
            {
                return ctx.emit_ok("account.sync", &val);
            }
            let synced = match (src, dst) {
                (PlatformId::CodebuddyCn, PlatformId::Workbuddy) => {
                    codebuddy_cn_account::sync_accounts_to_workbuddy()
                        .map_err(CliError::general)?
                }
                (PlatformId::Workbuddy, PlatformId::CodebuddyCn) => {
                    workbuddy_account::sync_accounts_to_codebuddy_cn()
                        .map_err(CliError::general)?
                }
                _ => {
                    return Err(CliError::invalid_args(
                        "Supported sync directions: `codebuddy-cn workbuddy` or `workbuddy codebuddy-cn`",
                    ));
                }
            };
            ctx.emit_ok(
                "account.sync",
                &json!({ "from": src.as_str(), "to": dst.as_str(), "synced": synced }),
            )
        }
        AccountCmd::MergeWorkbuddySessions {
            source_uids,
            target,
            runtime_dir,
        } => {
            let expanded_sources: Vec<String> = source_uids
                .iter()
                .flat_map(|s| s.split(','))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect();
            let dir = match runtime_dir {
                Some(path) => std::path::PathBuf::from(path),
                None => cockpit_core::modules::workbuddy_instance::get_default_workbuddy_config_dir()
                    .map_err(CliError::general)?,
            };
            if ctx.dry_run {
                return ctx.emit_ok(
                    "account.merge_workbuddy_sessions",
                    &json!({
                        "dry_run": true,
                        "runtime_dir": dir.display().to_string(),
                        "source_uids": expanded_sources,
                        "target": target,
                    }),
                );
            }
            let refs: Vec<&str> = expanded_sources.iter().map(String::as_str).collect();
            let report = cockpit_core::modules::workbuddy_session_transfer::merge_sessions_into_target(
                &dir,
                &refs,
                &target,
            )
            .map_err(CliError::general)?;
            ctx.emit_ok(
                "account.merge_workbuddy_sessions",
                &json!({
                    "runtime_dir": dir.display().to_string(),
                    "target": target,
                    "source_uids": expanded_sources,
                    "added_conversations": report.added_conversations,
                    "replaced_conversations": report.replaced_conversations,
                    "scanned_workspaces": report.scanned_workspaces,
                    "updated_session_rows": report.updated_session_rows,
                }),
            )
        }
    }
}

async fn import_local(platform: PlatformId) -> Result<Value, String> {
    match platform {
        PlatformId::Antigravity => {
            let acc = cockpit_core::modules::import::import_from_local_logic().await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Codex => {
            let acc = codex_account::import_from_local()?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Cursor => {
            let acc = cursor_account::import_from_local()?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::GithubCopilot => {
            let acc = github_copilot_account::import_from_local().await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Grok => {
            let accs = grok_account::import_from_local()?;
            serde_json::to_value(accs).map_err(|e| e.to_string())
        }
        PlatformId::Qoder => {
            let acc = qoder_account::import_from_local()?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Zed => {
            let acc = zed_account::import_from_local().await?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        PlatformId::Zcode => {
            let accs = zcode_account::import_from_local().await?;
            serde_json::to_value(accs).map_err(|e| e.to_string())
        }
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => {
            let kind = trae_account::TraePlatformKind::parse(platform.trae_platform_key())?;
            let acc = trae_account::import_from_local_for_platform(kind)?;
            serde_json::to_value(acc).map_err(|e| e.to_string())
        }
        other => Err(format!(
            "`import-local` is not supported for `{}`; use `import-json` or `login`",
            other.as_str()
        )),
    }
}

async fn oauth_start(platform: PlatformId) -> Result<Value, String> {
    use cockpit_core::modules::{
        codebuddy_cn_oauth, codebuddy_oauth, cursor_oauth, github_copilot_oauth, grok_oauth,
        kiro_oauth, qoder_oauth, trae_oauth, windsurf_oauth, workbuddy_oauth, zed_oauth,
    };
    match platform {
        PlatformId::GithubCopilot => serde_json::to_value(github_copilot_oauth::start_login().await?),
        PlatformId::Windsurf => serde_json::to_value(windsurf_oauth::start_login().await?),
        PlatformId::Kiro => serde_json::to_value(kiro_oauth::start_login(None).await?),
        PlatformId::Cursor => serde_json::to_value(cursor_oauth::start_login()?),
        PlatformId::Grok => serde_json::to_value(grok_oauth::start_login().await?),
        PlatformId::Codebuddy => serde_json::to_value(codebuddy_oauth::start_login().await?),
        PlatformId::CodebuddyCn => serde_json::to_value(codebuddy_cn_oauth::start_login().await?),
        PlatformId::Workbuddy => serde_json::to_value(workbuddy_oauth::start_login().await?),
        PlatformId::WorkbuddyAi => {
            serde_json::to_value(cockpit_core::modules::workbuddy_ai_oauth::start().await?)
        }
        PlatformId::Qoder => serde_json::to_value(qoder_oauth::start_login().await?),
        PlatformId::Zed => serde_json::to_value(zed_oauth::start_login().await?),
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => {
            let kind = trae_account::TraePlatformKind::parse(platform.trae_platform_key())?;
            serde_json::to_value(trae_oauth::start_login(kind).await?)
        }
        other => {
            return Err(format!(
                "CLI OAuth start for `{}` uses interactive/WebView flow; use `import-json`, `import-local`, or GUI",
                other.as_str()
            ));
        }
    }
    .map_err(|e| e.to_string())
}

async fn oauth_complete(platform: PlatformId, login_id: &str) -> Result<Value, String> {
    use cockpit_core::modules::{
        codebuddy_cn_oauth, codebuddy_oauth, cursor_oauth, github_copilot_oauth, grok_oauth,
        kiro_oauth, qoder_oauth, trae_oauth, windsurf_oauth, workbuddy_oauth, zed_oauth,
    };
    match platform {
        PlatformId::GithubCopilot => {
            let payload = github_copilot_oauth::complete_login(login_id).await?;
            serde_json::to_value(github_copilot_account::upsert_account(payload)?)
        }
        PlatformId::Windsurf => {
            let payload = windsurf_oauth::complete_login(login_id).await?;
            serde_json::to_value(windsurf_account::upsert_account(payload)?)
        }
        PlatformId::Kiro => {
            let payload = kiro_oauth::complete_login(login_id).await?;
            serde_json::to_value(kiro_account::upsert_account(payload)?)
        }
        PlatformId::Cursor => {
            let payload = cursor_oauth::complete_login(login_id).await?;
            serde_json::to_value(cursor_account::upsert_account(payload)?)
        }
        PlatformId::Grok => {
            let payload = grok_oauth::complete_login(login_id).await?;
            serde_json::to_value(grok_account::upsert_oauth(payload)?)
        }
        PlatformId::Codebuddy => {
            let payload = codebuddy_oauth::complete_login(login_id).await?;
            serde_json::to_value(codebuddy_account::upsert_account(payload)?)
        }
        PlatformId::CodebuddyCn => {
            let payload = codebuddy_cn_oauth::complete_login(login_id).await?;
            serde_json::to_value(codebuddy_cn_account::upsert_account(payload)?)
        }
        PlatformId::Workbuddy => {
            let payload = workbuddy_oauth::complete_login(login_id).await?;
            serde_json::to_value(workbuddy_account::upsert_account(payload)?)
        }
        PlatformId::WorkbuddyAi => {
            let session = cockpit_core::modules::workbuddy_ai_oauth::complete(login_id).await?;
            serde_json::to_value(cockpit_core::modules::workbuddy_ai_account::store_session(session)?)
        }
        PlatformId::Qoder => serde_json::to_value(qoder_oauth::complete_login(login_id).await?),
        PlatformId::Zed => serde_json::to_value(zed_oauth::complete_login(login_id).await?),
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => {
            let kind = trae_account::TraePlatformKind::parse(platform.trae_platform_key())?;
            let payload = trae_oauth::complete_login(login_id, kind).await?;
            serde_json::to_value(trae_account::upsert_account(payload)?)
        }
        other => {
            return Err(format!(
                "CLI OAuth completion is not supported for `{}`",
                other.as_str()
            ));
        }
    }
    .map_err(|e| e.to_string())
}

fn oauth_cancel(platform: PlatformId, login_id: Option<&str>) -> Result<(), String> {
    use cockpit_core::modules::{
        codebuddy_cn_oauth, codebuddy_oauth, cursor_oauth, github_copilot_oauth, grok_oauth,
        kiro_oauth, qoder_oauth, trae_oauth, windsurf_oauth, workbuddy_oauth, zed_oauth,
    };
    match platform {
        PlatformId::GithubCopilot => github_copilot_oauth::cancel_login(login_id),
        PlatformId::Windsurf => windsurf_oauth::cancel_login(login_id),
        PlatformId::Kiro => kiro_oauth::cancel_login(login_id),
        PlatformId::Cursor => cursor_oauth::cancel_login(login_id),
        PlatformId::Grok => grok_oauth::cancel_login(login_id),
        PlatformId::Codebuddy => codebuddy_oauth::cancel_login(login_id),
        PlatformId::CodebuddyCn => codebuddy_cn_oauth::cancel_login(login_id),
        PlatformId::Workbuddy => workbuddy_oauth::cancel_login(login_id),
        PlatformId::WorkbuddyAi => cockpit_core::modules::workbuddy_ai_oauth::cancel(login_id),
        PlatformId::Qoder => qoder_oauth::cancel_login(login_id),
        PlatformId::Zed => zed_oauth::cancel_login(login_id),
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => {
            let kind = trae_account::TraePlatformKind::parse(platform.trae_platform_key())?;
            trae_oauth::cancel_login(login_id, kind)
        }
        other => Err(format!(
            "CLI OAuth cancel is not supported for `{}`",
            other.as_str()
        )),
    }
}

fn oauth_submit_callback(
    platform: PlatformId,
    login_id: &str,
    callback_url: &str,
) -> Result<(), String> {
    use cockpit_core::modules::{
        codex_oauth, kiro_oauth, trae_oauth, windsurf_oauth, zed_oauth,
    };
    match platform {
        PlatformId::Codex => codex_oauth::submit_callback_url(login_id, callback_url),
        PlatformId::Windsurf => windsurf_oauth::submit_callback_url(login_id, callback_url),
        PlatformId::Kiro => kiro_oauth::submit_callback_url(login_id, callback_url),
        PlatformId::Zed => zed_oauth::submit_callback_url(login_id, callback_url),
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => {
            let kind = trae_account::TraePlatformKind::parse(platform.trae_platform_key())?;
            trae_oauth::submit_callback_url(login_id, callback_url, kind)
        }
        other => Err(format!(
            "Manual callback submission is not supported for `{}`",
            other.as_str()
        )),
    }
}

async fn run_checkin(
    platform: PlatformId,
    account_id: &str,
    claim: bool,
    device_id: Option<&str>,
) -> Result<Value, String> {
    match platform {
        PlatformId::Trae
        | PlatformId::TraeSolo
        | PlatformId::TraeCn
        | PlatformId::TraeSoloCn => {
            let did = device_id.unwrap_or("cockpit-cli");
            let res = if claim {
                trae_account::claim_trae_checkin(account_id, did).await?
            } else {
                trae_account::get_trae_checkin_status(account_id, did).await?
            };
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        PlatformId::CodebuddyCn => {
            let acc = codebuddy_cn_account::load_account(account_id)
                .ok_or_else(|| format!("Account `{account_id}` not found"))?;
            if claim {
                let res = cockpit_core::modules::codebuddy_cn_oauth::perform_checkin(
                    &acc.access_token,
                    acc.uid.as_deref(),
                    acc.enterprise_id.as_deref(),
                    acc.domain.as_deref(),
                )
                .await?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            } else {
                let res = cockpit_core::modules::codebuddy_cn_oauth::get_checkin_status(
                    &acc.access_token,
                    acc.uid.as_deref(),
                    acc.enterprise_id.as_deref(),
                    acc.domain.as_deref(),
                )
                .await?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            }
        }
        PlatformId::Workbuddy => {
            let acc = workbuddy_account::load_account(account_id)
                .ok_or_else(|| format!("Account `{account_id}` not found"))?;
            if claim {
                let res = cockpit_core::modules::codebuddy_cn_oauth::perform_checkin(
                    &acc.access_token,
                    acc.uid.as_deref(),
                    acc.enterprise_id.as_deref(),
                    acc.domain.as_deref(),
                )
                .await?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            } else {
                let res = cockpit_core::modules::codebuddy_cn_oauth::get_checkin_status(
                    &acc.access_token,
                    acc.uid.as_deref(),
                    acc.enterprise_id.as_deref(),
                    acc.domain.as_deref(),
                )
                .await?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            }
        }
        PlatformId::WorkbuddyAi => {
            let acc = cockpit_core::modules::workbuddy_ai_account::load(account_id)?;
            let session = acc
                .auth_raw
                .as_ref()
                .ok_or("WORKBUDDY_AI_MISSING_SESSION")?;
            if claim {
                let res = cockpit_core::modules::workbuddy_ai_oauth::perform_checkin(session).await?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            } else {
                let res = cockpit_core::modules::workbuddy_ai_oauth::get_checkin_status(session).await?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            }
        }
        other => Err(format!(
            "Check-in is not supported for `{}`",
            other.as_str()
        )),
    }
}
