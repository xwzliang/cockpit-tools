use clap::Subcommand;
use cockpit_core::modules::{
    codex_auto_resume, codex_local_access, codex_pelican, codex_session_manager, codex_task_queue,
    codex_wakeup,
};
use serde_json::json;

use crate::output::{CliContext, CliError};

#[derive(Subcommand)]
pub enum LocalAccessCmd {
    /// Show Codex local-access gateway state, keys, accounts, and stats
    State,
    /// Restart the local-access sidecar binary
    Restart,
    /// Rotate the default local-access API key
    RotateKey,
    /// Rotate a named API key
    RotateNamedKey { key_id: String },
    /// Delete a named API key
    DeleteKey { key_id: String },
    /// Clear accumulated request statistics
    ClearStats,
    /// Reprice historical request logs against current model pricings
    Reprice,
    /// Change gateway mode (`balanced`, `direct`, etc.)
    SetMode { mode: String },
    /// Enable or disable debug logs
    SetDebugLogs { enabled: bool },
    /// Remove an account ID from the local-access pool
    RemoveAccount { account_id: String },
}

#[derive(Subcommand)]
pub enum QueueCmd {
    /// Show Codex task queue state and configuration
    Status,
    /// List queued tasks
    #[command(alias = "ls")]
    List,
    /// Retry a failed queued task
    Retry { task_id: String },
    /// Delete a queued task
    #[command(alias = "rm")]
    Delete { task_id: String },
    /// Clear all completed tasks
    ClearCompleted,
    /// Execute one queue dispatcher step immediately
    Step,
}

#[derive(Subcommand)]
pub enum AutoResumeCmd {
    /// Detect interrupted Codex tasks (local + SSH)
    Detect,
    /// Show resumed task history records
    History,
    /// Clear resumed task history records
    ClearHistory,
    /// Exclude or include a task ID from auto-resume
    Exclude {
        task_id: String,
        #[arg(long)]
        remove: bool,
    },
    /// Show current and earliest Codex quota reset timestamps
    Resets,
}

#[derive(Subcommand)]
pub enum PelicanCmd {
    /// Show the currently active Pelican batch
    Active,
    /// Show Pelican batch history
    History {
        #[arg(long, default_value_t = 0)]
        offset: usize,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Inspect a single Pelican batch
    Show { batch_id: String },
    /// Cancel a running batch
    Cancel { batch_id: String },
    /// Delete a batch
    #[command(alias = "rm")]
    Delete { batch_id: String },
    /// Show or update retention settings
    Retention {
        #[arg(long)]
        days: Option<u32>,
    },
    /// Clean up expired Pelican artifacts
    Cleanup,
    /// Clear all Pelican batches
    ClearAll,
}

#[derive(Subcommand)]
pub enum SessionCmd {
    /// List Codex sessions across instances
    #[command(alias = "ls")]
    List {
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        content: Option<String>,
    },
    /// Show token usage statistics for one or more session IDs
    Stats { session_ids: Vec<String> },
    /// List trashed sessions
    Trash,
    /// Empty the session trash
    EmptyTrash,
}

#[derive(Subcommand)]
pub enum WakeupCmd {
    /// Show Codex wakeup CLI status and runtime overview
    Status,
    /// Show Codex wakeup run history
    History,
    /// Clear Codex wakeup history
    ClearHistory,
    /// Show Antigravity wakeup history
    AgHistory,
}

pub async fn run_local_access(ctx: &CliContext, cmd: LocalAccessCmd) -> Result<(), CliError> {
    match cmd {
        LocalAccessCmd::State => {
            let state = codex_local_access::get_local_access_state()
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("local_access.state", &state)
        }
        LocalAccessCmd::Restart => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "local_access.restart", json!({})).await?
            {
                return ctx.emit_ok("local_access.restart", &val);
            }
            let state = codex_local_access::restart_local_access_sidecar()
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("local_access.restart", &state)
        }
        LocalAccessCmd::RotateKey => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "local_access.rotate_key", json!({})).await?
            {
                return ctx.emit_ok("local_access.rotate_key", &val);
            }
            let state = codex_local_access::rotate_local_access_api_key()
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("local_access.rotate_key", &state)
        }
        LocalAccessCmd::RotateNamedKey { key_id } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "local_access.rotate_named_key",
                json!({ "key_id": key_id }),
            )
            .await?
            {
                return ctx.emit_ok("local_access.rotate_named_key", &val);
            }
            let state = codex_local_access::rotate_local_access_named_api_key(key_id)
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("local_access.rotate_named_key", &state)
        }
        LocalAccessCmd::DeleteKey { key_id } => {
            if !ctx.dry_run && !ctx.confirm(&format!("Delete local-access API key `{key_id}`?"))? {
                return Ok(());
            }
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "local_access.delete_key",
                json!({ "key_id": key_id }),
            )
            .await?
            {
                return ctx.emit_ok("local_access.delete_key", &val);
            }
            let state = codex_local_access::delete_local_access_api_key(key_id)
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("local_access.delete_key", &state)
        }
        LocalAccessCmd::ClearStats => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "local_access.clear_stats", json!({})).await?
            {
                return ctx.emit_ok("local_access.clear_stats", &val);
            }
            let state = codex_local_access::clear_local_access_stats()
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("local_access.clear_stats", &state)
        }
        LocalAccessCmd::Reprice => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "local_access.reprice", json!({})).await?
            {
                return ctx.emit_ok("local_access.reprice", &val);
            }
            let state = codex_local_access::reprice_local_access_request_logs()
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("local_access.reprice", &state)
        }
        LocalAccessCmd::SetMode { mode } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "local_access.set_mode",
                json!({ "mode": mode }),
            )
            .await?
            {
                return ctx.emit_ok("local_access.set_mode", &val);
            }
            use cockpit_core::models::codex_local_access::CodexLocalAccessGatewayMode;
            let parsed = match mode.trim().to_ascii_lowercase().as_str() {
                "legacy" => CodexLocalAccessGatewayMode::Legacy,
                "sidecar" => CodexLocalAccessGatewayMode::Sidecar,
                other => {
                    return Err(CliError::invalid_args(format!(
                        "Invalid gateway mode `{other}` (expected `legacy` or `sidecar`)"
                    )));
                }
            };
            let state = codex_local_access::update_local_access_gateway_mode(parsed)
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("local_access.set_mode", &state)
        }
        LocalAccessCmd::SetDebugLogs { enabled } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "local_access.set_debug_logs",
                json!({ "enabled": enabled }),
            )
            .await?
            {
                return ctx.emit_ok("local_access.set_debug_logs", &val);
            }
            let state = codex_local_access::update_local_access_debug_logs(enabled)
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("local_access.set_debug_logs", &state)
        }
        LocalAccessCmd::RemoveAccount { account_id } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "local_access.remove_account",
                json!({ "account_id": account_id }),
            )
            .await?
            {
                return ctx.emit_ok("local_access.remove_account", &val);
            }
            let state = codex_local_access::remove_local_access_account(&account_id)
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("local_access.remove_account", &state)
        }
    }
}

pub async fn run_queue(ctx: &CliContext, cmd: QueueCmd) -> Result<(), CliError> {
    match cmd {
        QueueCmd::Status => {
            let state = codex_task_queue::get_queue_state().map_err(CliError::general)?;
            ctx.emit_ok("queue.status", &state)
        }
        QueueCmd::List => {
            let tasks = codex_task_queue::load_tasks();
            ctx.emit_ok("queue.list", &tasks)
        }
        QueueCmd::Retry { task_id } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "queue.retry",
                json!({ "task_id": task_id }),
            )
            .await?
            {
                return ctx.emit_ok("queue.retry", &val);
            }
            codex_task_queue::retry_task(&task_id).map_err(CliError::general)?;
            ctx.emit_ok("queue.retry", &json!({ "task_id": task_id, "retried": true }))
        }
        QueueCmd::Delete { task_id } => {
            if !ctx.dry_run && !ctx.confirm(&format!("Delete queued task `{task_id}`?"))? {
                return Ok(());
            }
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "queue.delete",
                json!({ "task_id": task_id }),
            )
            .await?
            {
                return ctx.emit_ok("queue.delete", &val);
            }
            codex_task_queue::delete_task(&task_id).map_err(CliError::general)?;
            ctx.emit_ok("queue.delete", &json!({ "task_id": task_id, "deleted": true }))
        }
        QueueCmd::ClearCompleted => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "queue.clear_completed", json!({})).await?
            {
                return ctx.emit_ok("queue.clear_completed", &val);
            }
            codex_task_queue::clear_completed_tasks().map_err(CliError::general)?;
            ctx.emit_ok("queue.clear_completed", &json!({ "cleared": true }))
        }
        QueueCmd::Step => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "queue.step", json!({})).await?
            {
                return ctx.emit_ok("queue.step", &val);
            }
            codex_task_queue::run_queue_dispatcher_step()
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("queue.step", &json!({ "stepped": true }))
        }
    }
}

pub async fn run_auto_resume(ctx: &CliContext, cmd: AutoResumeCmd) -> Result<(), CliError> {
    match cmd {
        AutoResumeCmd::Detect => {
            let tasks = codex_auto_resume::detect_all_interrupted_tasks().await;
            ctx.emit_ok("auto_resume.detect", &tasks)
        }
        AutoResumeCmd::History => {
            let records = codex_auto_resume::load_resumed_task_records();
            ctx.emit_ok("auto_resume.history", &records)
        }
        AutoResumeCmd::ClearHistory => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "auto_resume.clear_history", json!({}))
                    .await?
            {
                return ctx.emit_ok("auto_resume.clear_history", &val);
            }
            codex_auto_resume::clear_resumed_task_records().map_err(CliError::general)?;
            ctx.emit_ok("auto_resume.clear_history", &json!({ "cleared": true }))
        }
        AutoResumeCmd::Exclude { task_id, remove } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "auto_resume.exclude",
                json!({ "task_id": task_id, "excluded": !remove }),
            )
            .await?
            {
                return ctx.emit_ok("auto_resume.exclude", &val);
            }
            codex_auto_resume::set_task_excluded(&task_id, !remove).map_err(CliError::general)?;
            ctx.emit_ok(
                "auto_resume.exclude",
                &json!({ "task_id": task_id, "excluded": !remove }),
            )
        }
        AutoResumeCmd::Resets => {
            let current = codex_auto_resume::get_current_codex_quota_resets_at();
            let earliest = codex_auto_resume::get_earliest_codex_quota_resets_at();
            ctx.emit_ok(
                "auto_resume.resets",
                &json!({
                    "current": { "primary": current.0, "secondary": current.1, "exhausted": current.2 },
                    "earliest": { "primary": earliest.0, "secondary": earliest.1, "exhausted": earliest.2, "account_id": earliest.3 },
                }),
            )
        }
    }
}

pub async fn run_pelican(ctx: &CliContext, cmd: PelicanCmd) -> Result<(), CliError> {
    match cmd {
        PelicanCmd::Active => {
            let active = codex_pelican::active().map_err(CliError::general)?;
            ctx.emit_ok("pelican.active", &active)
        }
        PelicanCmd::History { offset, limit } => {
            let history = codex_pelican::history(offset, limit)
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("pelican.history", &history)
        }
        PelicanCmd::Show { batch_id } => {
            let batch = codex_pelican::get(batch_id)
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("pelican.show", &batch)
        }
        PelicanCmd::Cancel { batch_id } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "pelican.cancel",
                json!({ "batch_id": batch_id }),
            )
            .await?
            {
                return ctx.emit_ok("pelican.cancel", &val);
            }
            let batch = codex_pelican::cancel(batch_id)
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("pelican.cancel", &batch)
        }
        PelicanCmd::Delete { batch_id } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "pelican.delete",
                json!({ "batch_id": batch_id }),
            )
            .await?
            {
                return ctx.emit_ok("pelican.delete", &val);
            }
            codex_pelican::delete(batch_id.clone())
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("pelican.delete", &json!({ "deleted": batch_id }))
        }
        PelicanCmd::Retention { days } => {
            if let Some(d) = days {
                if let Some(val) = crate::ipc_client::maybe_forward(
                    ctx,
                    "pelican.update_retention",
                    json!({ "days": d }),
                )
                .await?
                {
                    return ctx.emit_ok("pelican.retention", &val);
                }
            }
            let settings = if let Some(d) = days {
                codex_pelican::update_retention_days(d)
                    .await
                    .map_err(CliError::general)?
            } else {
                codex_pelican::retention_settings()
                    .await
                    .map_err(CliError::general)?
            };
            ctx.emit_ok("pelican.retention", &settings)
        }
        PelicanCmd::Cleanup => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "pelican.cleanup", json!({})).await?
            {
                return ctx.emit_ok("pelican.cleanup", &val);
            }
            let sum = codex_pelican::cleanup_expired()
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("pelican.cleanup", &sum)
        }
        PelicanCmd::ClearAll => {
            if !ctx.dry_run && !ctx.confirm("Clear ALL Pelican batches and artifacts?")? {
                return Ok(());
            }
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "pelican.clear_all", json!({})).await?
            {
                return ctx.emit_ok("pelican.clear_all", &val);
            }
            let sum = codex_pelican::clear_all()
                .await
                .map_err(CliError::general)?;
            ctx.emit_ok("pelican.clear_all", &sum)
        }
    }
}

pub async fn run_session(ctx: &CliContext, cmd: SessionCmd) -> Result<(), CliError> {
    match cmd {
        SessionCmd::List { title, content } => {
            let sessions = codex_session_manager::list_sessions_across_instances(title, content)
                .map_err(CliError::general)?;
            ctx.emit_ok("session.list", &sessions)
        }
        SessionCmd::Stats { session_ids } => {
            let stats =
                codex_session_manager::get_session_token_stats_across_instances(session_ids)
                    .map_err(CliError::general)?;
            ctx.emit_ok("session.stats", &stats)
        }
        SessionCmd::Trash => {
            let trashed = codex_session_manager::list_trashed_sessions_across_instances()
                .map_err(CliError::general)?;
            ctx.emit_ok("session.trash", &trashed)
        }
        SessionCmd::EmptyTrash => {
            if !ctx.dry_run && !ctx.confirm("Permanently empty Codex session trash?")? {
                return Ok(());
            }
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "session.empty_trash", json!({})).await?
            {
                return ctx.emit_ok("session.empty_trash", &val);
            }
            let sum = codex_session_manager::empty_session_trash_across_instances()
                .map_err(CliError::general)?;
            ctx.emit_ok("session.empty_trash", &sum)
        }
    }
}

pub async fn run_wakeup(ctx: &CliContext, cmd: WakeupCmd) -> Result<(), CliError> {
    match cmd {
        WakeupCmd::Status => {
            let overview = codex_wakeup::load_overview().map_err(CliError::general)?;
            ctx.emit_ok("wakeup.status", &overview)
        }
        WakeupCmd::History => {
            let items = codex_wakeup::load_history().map_err(CliError::general)?;
            ctx.emit_ok("wakeup.history", &items)
        }
        WakeupCmd::ClearHistory => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "wakeup.clear_history", json!({})).await?
            {
                return ctx.emit_ok("wakeup.clear_history", &val);
            }
            codex_wakeup::clear_history().map_err(CliError::general)?;
            ctx.emit_ok("wakeup.clear_history", &json!({ "cleared": true }))
        }
        WakeupCmd::AgHistory => {
            let items = cockpit_core::modules::wakeup_history::load_history()
                .map_err(CliError::general)?;
            ctx.emit_ok("wakeup.ag_history", &items)
        }
    }
}
