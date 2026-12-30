use cockpit_core::ipc;
use cockpit_core::modules::{auto_restore_countdown, codex_local_access, config};
use serde::Serialize;
use serde_json::json;
use tabled::{Table, Tabled};

use crate::commands::account::{current_account_id, list_platform_accounts};
use crate::output::{mask_email, CliContext, CliError};
use crate::platform::{InstancePlatformId, PlatformId};

#[derive(Debug, Serialize)]
struct PlatformStatus {
    platform: &'static str,
    account_count: usize,
    current_account_id: Option<String>,
    current_email: Option<String>,
}

#[derive(Tabled)]
struct StatusRow {
    #[tabled(rename = "Platform")]
    platform: &'static str,
    #[tabled(rename = "Accounts")]
    accounts: usize,
    #[tabled(rename = "Current")]
    current: String,
}

pub fn run(ctx: &CliContext, compact: bool) -> Result<(), CliError> {
    let data_dir = ctx.resolve_data_dir()?;
    let mut statuses = Vec::new();
    let mut rows = Vec::new();
    let mut total_accounts = 0usize;

    for pid in PlatformId::ALL {
        let accounts = list_platform_accounts(*pid).unwrap_or_default();
        let cur_id = current_account_id(*pid);
        let cur_email = cur_id
            .as_deref()
            .and_then(|id| accounts.iter().find(|a| a.id == id))
            .map(|a| {
                if ctx.mask {
                    mask_email(&a.email)
                } else {
                    a.email.clone()
                }
            });
        total_accounts += accounts.len();
        rows.push(StatusRow {
            platform: pid.as_str(),
            accounts: accounts.len(),
            current: cur_email
                .clone()
                .or_else(|| cur_id.clone())
                .unwrap_or_else(|| "-".to_string()),
        });
        statuses.push(PlatformStatus {
            platform: pid.as_str(),
            account_count: accounts.len(),
            current_account_id: cur_id,
            current_email: cur_email,
        });
    }

    let cfg = config::load_user_config().unwrap_or_default();
    let transport =
        ipc::resolve_transport_target(&data_dir, ctx.no_daemon, ctx.daemon_sock.as_deref());
    let pending_restores = auto_restore_countdown::get_pending_auto_restores();
    let sidecar_present = codex_local_access::sidecar_binary_path().is_ok();
    let instance_count: usize = InstancePlatformId::ALL
        .iter()
        .map(|p| {
            crate::commands::instance::load_store(*p)
                .map(|s| s.instances.len())
                .unwrap_or(0)
        })
        .sum();

    if ctx.is_machine_output() {
        return ctx.emit_ok(
            "status",
            &json!({
                "total_accounts": total_accounts,
                "total_instances": instance_count,
                "transport": format!("{transport:?}"),
                "ws_enabled": cfg.ws_enabled,
                "ws_port": cfg.ws_port,
                "report_enabled": cfg.report_enabled,
                "report_port": cfg.report_port,
                "sidecar_present": sidecar_present,
                "pending_auto_restores": pending_restores,
                "platforms": statuses,
            }),
        );
    }

    println!(
        "Cockpit Status — {} accounts across 18 platforms, {} instances (transport: {:?})",
        total_accounts, instance_count, transport
    );
    if !compact {
        println!("{}", Table::new(rows));
    }
    if !pending_restores.is_empty() {
        println!("Pending auto-restores: {}", pending_restores.len());
    }
    Ok(())
}
