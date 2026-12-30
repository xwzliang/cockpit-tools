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
    /// Refresh synced Codex credentials on all servers
    RefreshCodex,
    /// Refresh synced Antigravity credentials (optional lead seconds)
    RefreshAntigravity {
        #[arg(long, default_value_t = 300)]
        lead_seconds: i64,
    },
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
            let list = ssh_server::upsert_server(server).map_err(CliError::general)?;
            ctx.emit_ok("ssh.upsert_json", &list)
        }
        SshCmd::Delete { server_id } => {
            if !ctx.dry_run && !ctx.confirm(&format!("Delete SSH server `{server_id}`?"))? {
                return Ok(());
            }
            let list = ssh_server::delete_server(&server_id).map_err(CliError::general)?;
            ctx.emit_ok("ssh.delete", &list)
        }
        SshCmd::SyncCodex { server_id } => {
            let res = ssh_server::sync_current_account_to_server(Some(server_id))
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("ssh.sync_codex", &res)
        }
        SshCmd::SyncAntigravity { server_id } => {
            let res = ssh_server::sync_current_antigravity_account_to_server(Some(server_id))
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("ssh.sync_antigravity", &res)
        }
        SshCmd::RefreshCodex => {
            let res = ssh_server::refresh_synced_codex_credentials()
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("ssh.refresh_codex", &res)
        }
        SshCmd::RefreshAntigravity { lead_seconds } => {
            let res = ssh_server::refresh_synced_antigravity_credentials(lead_seconds)
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("ssh.refresh_antigravity", &res)
        }
    }
}
