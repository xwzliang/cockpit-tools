use clap::Subcommand;
use cockpit_core::models::ssh_server::SshServer;
use cockpit_core::modules::ssh_server;
use serde_json::json;
use tabled::{Table, Tabled};

use crate::output::{CliContext, CliError};

#[derive(Subcommand)]
pub enum SshCmd {
    /// List configured SSH servers
    #[command(alias = "ls")]
    List,
    /// List host aliases from ~/.ssh/config
    ConfigHosts,
    /// Select active SSH server for a platform
    Select {
        server_id: Option<String>,
        #[arg(long)]
        platform: Option<String>,
    },
    /// Test SSH connection to a configured server
    Test { server_id: String },
    /// Upsert an SSH server definition from a JSON file or stdin (`-`)
    UpsertJson { file: String },
    /// Delete a configured SSH server
    #[command(alias = "rm")]
    Delete { server_id: String },
    /// Sync current Codex account to a specific server
    SyncCodex { server_id: String },
    /// Sync current Antigravity account to a specific server
    SyncAntigravity { server_id: String },
    /// Sync current WorkBuddy account to a specific server
    SyncWorkbuddy { server_id: String },
    /// Sync current (or specified) WorkBuddy AI account to a specific server
    SyncWorkbuddyAi {
        server_id: String,
        #[arg(long)]
        account_id: Option<String>,
    },
    /// Refresh synced Codex credentials on all servers
    RefreshCodex,
    /// Refresh synced Antigravity credentials (optional lead seconds)
    RefreshAntigravity {
        #[arg(long, default_value_t = 300)]
        lead_seconds: i64,
    },
    /// Refresh synced WorkBuddy credentials on all servers
    RefreshWorkbuddy,
}

#[derive(Tabled)]
struct ServerRow {
    #[tabled(rename = "ID")]
    id: String,
    #[tabled(rename = "Name")]
    name: String,
    #[tabled(rename = "Host")]
    host: String,
    #[tabled(rename = "User")]
    user: String,
    #[tabled(rename = "Port")]
    port: u16,
}

pub async fn run(ctx: &CliContext, cmd: SshCmd) -> Result<(), CliError> {
    match cmd {
        SshCmd::List => {
            let list = ssh_server::list_servers().map_err(CliError::general)?;
            if ctx.is_machine_output() {
                return ctx.emit_ok("ssh.list", &list);
            }
            if list.servers.is_empty() {
                println!("No SSH servers configured.");
                return Ok(());
            }
            let rows: Vec<ServerRow> = list
                .servers
                .iter()
                .map(|s| ServerRow {
                    id: s.id.clone(),
                    name: s.name.clone(),
                    host: s.host.clone(),
                    user: s.username.clone(),
                    port: s.port,
                })
                .collect();
            println!("{}", Table::new(rows));
            Ok(())
        }
        SshCmd::ConfigHosts => {
            let hosts = ssh_server::list_ssh_config_hosts().map_err(CliError::general)?;
            ctx.emit_ok("ssh.config_hosts", &hosts)
        }
        SshCmd::Select {
            server_id,
            platform,
        } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "ssh.select",
                json!({ "server_id": server_id, "platform": platform }),
            )
            .await?
            {
                return ctx.emit_ok("ssh.select", &val);
            }
            let list = ssh_server::select_server(server_id, platform).map_err(CliError::general)?;
            ctx.emit_ok("ssh.select", &list)
        }
        SshCmd::Test { server_id } => {
            let out = ssh_server::test_connection(&server_id)
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok(
                "ssh.test",
                &json!({ "server_id": server_id, "output": out }),
            )
        }
        SshCmd::UpsertJson { file } => {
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
            let server: SshServer =
                serde_json::from_str(&raw).map_err(|e| CliError::invalid_args(e.to_string()))?;
            if ctx.dry_run {
                return ctx.emit_ok("ssh.upsert_json", &json!({ "dry_run": true, "server": server }));
            }
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "ssh.upsert",
                json!({ "server": server }),
            )
            .await?
            {
                return ctx.emit_ok("ssh.upsert_json", &val);
            }
            let list = ssh_server::upsert_server(server).map_err(CliError::general)?;
            ctx.emit_ok("ssh.upsert_json", &list)
        }
        SshCmd::Delete { server_id } => {
            if !ctx.dry_run && !ctx.confirm(&format!("Delete SSH server `{server_id}`?"))? {
                return Ok(());
            }
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "ssh.delete",
                json!({ "server_id": server_id }),
            )
            .await?
            {
                return ctx.emit_ok("ssh.delete", &val);
            }
            let list = ssh_server::delete_server(&server_id).map_err(CliError::general)?;
            ctx.emit_ok("ssh.delete", &list)
        }
        SshCmd::SyncCodex { server_id } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "ssh.sync_codex",
                json!({ "server_id": server_id }),
            )
            .await?
            {
                return ctx.emit_ok("ssh.sync_codex", &val);
            }
            let res = ssh_server::sync_current_account_to_server(Some(server_id))
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("ssh.sync_codex", &res)
        }
        SshCmd::SyncAntigravity { server_id } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "ssh.sync_antigravity",
                json!({ "server_id": server_id }),
            )
            .await?
            {
                return ctx.emit_ok("ssh.sync_antigravity", &val);
            }
            let res = ssh_server::sync_current_antigravity_account_to_server(Some(server_id))
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("ssh.sync_antigravity", &res)
        }
        SshCmd::SyncWorkbuddy { server_id } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "ssh.sync_workbuddy",
                json!({ "server_id": server_id }),
            )
            .await?
            {
                return ctx.emit_ok("ssh.sync_workbuddy", &val);
            }
            let res = ssh_server::sync_current_workbuddy_account_to_server(Some(server_id))
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("ssh.sync_workbuddy", &res)
        }
        SshCmd::SyncWorkbuddyAi {
            server_id,
            account_id,
        } => {
            if account_id.is_none() {
                if let Some(val) = crate::ipc_client::maybe_forward(
                    ctx,
                    "ssh.sync_workbuddy_ai",
                    json!({ "server_id": server_id }),
                )
                .await?
                {
                    return ctx.emit_ok("ssh.sync_workbuddy_ai", &val);
                }
            }
            let res = if let Some(account_id) = account_id {
                ssh_server::sync_workbuddy_ai_account_to_server_by_id(server_id, account_id)
                    .await
                    .map_err(CliError::network)?
            } else {
                ssh_server::sync_current_workbuddy_ai_account_to_server(Some(server_id))
                    .await
                    .map_err(CliError::network)?
            };
            ctx.emit_ok("ssh.sync_workbuddy_ai", &res)
        }
        SshCmd::RefreshCodex => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "ssh.refresh_codex", json!({})).await?
            {
                return ctx.emit_ok("ssh.refresh_codex", &val);
            }
            let res = ssh_server::refresh_synced_codex_credentials()
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("ssh.refresh_codex", &res)
        }
        SshCmd::RefreshAntigravity { lead_seconds } => {
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "ssh.refresh_antigravity",
                json!({ "lead_seconds": lead_seconds }),
            )
            .await?
            {
                return ctx.emit_ok("ssh.refresh_antigravity", &val);
            }
            let res = ssh_server::refresh_synced_antigravity_credentials(lead_seconds)
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("ssh.refresh_antigravity", &res)
        }
        SshCmd::RefreshWorkbuddy => {
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "ssh.refresh_workbuddy", json!({})).await?
            {
                return ctx.emit_ok("ssh.refresh_workbuddy", &val);
            }
            let res = ssh_server::refresh_synced_workbuddy_credentials()
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("ssh.refresh_workbuddy", &res)
        }
    }
}
