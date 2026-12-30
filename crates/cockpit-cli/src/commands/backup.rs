use clap::Subcommand;
use cockpit_core::modules::{backup_storage, config, webdav_sync};
use serde_json::json;
use std::path::PathBuf;

use crate::output::{CliContext, CliError};

#[derive(Subcommand)]
pub enum BackupCmd {
    /// Show active backup root directory
    Root,
    /// Show disk usage summary across managed backups
    Usage,
    /// Clean up old behavior backups per retention policy
    Cleanup,
    /// Prune behavior backups for a specific source and scope
    Prune { source: String, scope: String },
    /// Preview migrating the backup root directory
    PreviewMove { new_dir: PathBuf },
    /// WebDAV remote backup operations
    Webdav {
        #[command(subcommand)]
        action: WebdavCmd,
    },
}

#[derive(Subcommand)]
pub enum WebdavCmd {
    /// Test connection to configured WebDAV server
    Test,
    /// List remote backup files
    #[command(alias = "ls")]
    List,
    /// Download a remote backup file (stdout or --out)
    Read {
        file_name: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Delete a remote backup file
    #[command(alias = "rm")]
    Delete { file_name: String },
}

pub async fn run(ctx: &CliContext, cmd: BackupCmd) -> Result<(), CliError> {
    match cmd {
        BackupCmd::Root => {
            let root = backup_storage::get_backup_root_dir().map_err(CliError::general)?;
            ctx.emit_ok("backup.root", &json!({ "root": root }))
        }
        BackupCmd::Usage => {
            let usage = backup_storage::get_backup_usage().map_err(CliError::general)?;
            ctx.emit_ok("backup.usage", &usage)
        }
        BackupCmd::Cleanup => {
            if ctx.dry_run {
                return ctx.emit_ok("backup.cleanup", &json!({ "dry_run": true }));
            }
            if let Some(val) =
                crate::ipc_client::maybe_forward(ctx, "backup.cleanup", json!({})).await?
            {
                return ctx.emit_ok("backup.cleanup", &val);
            }
            let res = backup_storage::cleanup_behavior_backups().map_err(CliError::general)?;
            ctx.emit_ok("backup.cleanup", &res)
        }
        BackupCmd::Prune { source, scope } => {
            if ctx.dry_run {
                return ctx.emit_ok(
                    "backup.prune",
                    &json!({ "dry_run": true, "source": source, "scope": scope }),
                );
            }
            if let Some(val) = crate::ipc_client::maybe_forward(
                ctx,
                "backup.prune",
                json!({ "source": source, "scope": scope }),
            )
            .await?
            {
                return ctx.emit_ok("backup.prune", &val);
            }
            let res =
                backup_storage::prune_behavior_backups(&source, &scope).map_err(CliError::general)?;
            ctx.emit_ok("backup.prune", &res)
        }
        BackupCmd::PreviewMove { new_dir } => {
            let preview = backup_storage::preview_backup_root_dir_change(&new_dir.to_string_lossy())
                .map_err(CliError::general)?;
            ctx.emit_ok("backup.preview_move", &preview)
        }
        BackupCmd::Webdav { action } => run_webdav(ctx, action).await,
    }
}

async fn run_webdav(ctx: &CliContext, action: WebdavCmd) -> Result<(), CliError> {
    let cfg = config::get_user_config();
    let conn = webdav_sync::connection_from_config(&cfg).map_err(CliError::precondition)?;
    match action {
        WebdavCmd::Test => {
            let res = webdav_sync::test_connection(&conn)
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("backup.webdav.test", &json!({ "ok": true, "result": res }))
        }
        WebdavCmd::List => {
            let list = webdav_sync::list_remote_backups(&conn)
                .await
                .map_err(CliError::network)?;
            ctx.emit_ok("backup.webdav.list", &list)
        }
        WebdavCmd::Read { file_name, out } => {
            let content = webdav_sync::read_remote_backup(&conn, &file_name)
                .await
                .map_err(CliError::network)?;
            if let Some(path) = out {
                cockpit_core::modules::atomic_write::write_string_atomic(&path, &content)
                    .map_err(CliError::general)?;
                return ctx.emit_ok(
                    "backup.webdav.read",
                    &json!({ "file_name": file_name, "path": path, "bytes": content.len() }),
                );
            }
            if ctx.is_machine_output() {
                return ctx.emit_ok(
                    "backup.webdav.read",
                    &json!({ "file_name": file_name, "content": content }),
                );
            }
            println!("{content}");
            Ok(())
        }
        WebdavCmd::Delete { file_name } => {
            if !ctx.dry_run
                && !ctx.confirm(&format!("Delete remote WebDAV backup `{file_name}`?"))?
            {
                return Ok(());
            }
            if !ctx.dry_run {
                webdav_sync::delete_remote_backup(&conn, &file_name)
                    .await
                    .map_err(CliError::network)?;
            }
            ctx.emit_ok(
                "backup.webdav.delete",
                &json!({ "file_name": file_name, "deleted": !ctx.dry_run }),
            )
        }
    }
}
