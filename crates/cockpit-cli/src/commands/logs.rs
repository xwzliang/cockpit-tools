use clap::Subcommand;
use cockpit_core::modules::logger;
use serde_json::json;
use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, UNIX_EPOCH};
use tabled::{Table, Tabled};

use crate::cli_host::open_with_os;
use crate::output::{CliContext, CliError};

#[derive(Subcommand)]
pub enum LogsCmd {
    /// List managed log files
    List,
    /// Show the last N lines of a log file
    Tail {
        #[arg(long)]
        file: Option<String>,
        #[arg(short = 'n', long, default_value_t = 200)]
        lines: usize,
    },
    /// Follow a log file in real time
    Follow {
        #[arg(long)]
        file: Option<String>,
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: usize,
    },
    /// Output a structured snapshot matching GUI logs_get_snapshot
    Snapshot {
        #[arg(long)]
        file: Option<String>,
        #[arg(short = 'n', long, default_value_t = 200)]
        lines: usize,
    },
    /// Open the log directory in the OS file manager
    OpenDir,
}

#[derive(Tabled)]
struct LogFileRow {
    #[tabled(rename = "File")]
    name: String,
    #[tabled(rename = "Bytes")]
    size: u64,
    #[tabled(rename = "ModifiedMs")]
    modified: String,
}

pub fn run(ctx: &CliContext, cmd: LogsCmd) -> Result<(), CliError> {
    match cmd {
        LogsCmd::List => {
            let files = logger::list_managed_log_files().map_err(CliError::general)?;
            let mut items = Vec::new();
            let mut rows = Vec::new();
            for path in files {
                let meta = std::fs::metadata(&path).map_err(|e| CliError::general(e.to_string()))?;
                let modified_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64);
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_string();
                items.push(json!({
                    "log_file_path": path,
                    "log_file_name": name,
                    "file_size": meta.len(),
                    "modified_at_ms": modified_ms,
                }));
                rows.push(LogFileRow {
                    name,
                    size: meta.len(),
                    modified: modified_ms.map(|v| v.to_string()).unwrap_or_default(),
                });
            }
            if ctx.is_machine_output() {
                return ctx.emit_ok("logs.list", &items);
            }
            println!("{}", Table::new(rows));
            Ok(())
        }
        LogsCmd::Tail { file, lines } => {
            let limit = logger::clamp_log_tail_lines(Some(lines));
            let path = logger::resolve_managed_log_file(file.as_deref()).map_err(CliError::not_found)?;
            let content = logger::read_log_tail_lines(&path, limit).map_err(CliError::general)?;
            if ctx.is_machine_output() {
                return ctx.emit_ok("logs.tail", &json!({ "path": path, "lines": limit, "content": content }));
            }
            print!("{content}");
            if !content.ends_with('\n') && !content.is_empty() {
                println!();
            }
            Ok(())
        }
        LogsCmd::Follow { file, lines } => {
            let path = logger::resolve_managed_log_file(file.as_deref()).map_err(CliError::not_found)?;
            let limit = logger::clamp_log_tail_lines(Some(lines));
            let initial = logger::read_log_tail_lines(&path, limit).map_err(CliError::general)?;
            if !initial.is_empty() {
                print!("{initial}");
                if !initial.ends_with('\n') {
                    println!();
                }
            }
            let mut offset = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let Ok(mut f) = std::fs::File::open(&path) else {
                    continue;
                };
                let len = f.metadata().map(|m| m.len()).unwrap_or(0);
                if len < offset {
                    offset = 0;
                }
                if len > offset && f.seek(SeekFrom::Start(offset)).is_ok() {
                    let mut buf = String::new();
                    if f.read_to_string(&mut buf).is_ok() && !buf.is_empty() {
                        print!("{buf}");
                        offset = len;
                    }
                }
            }
        }
        LogsCmd::Snapshot { file, lines } => {
            let limit = logger::clamp_log_tail_lines(Some(lines));
            let log_dir = logger::get_log_dir().map_err(CliError::general)?;
            let log_file =
                logger::resolve_managed_log_file(file.as_deref()).map_err(CliError::not_found)?;
            let content =
                logger::read_log_tail_lines(&log_file, limit).map_err(CliError::general)?;
            let meta =
                std::fs::metadata(&log_file).map_err(|e| CliError::general(e.to_string()))?;
            let files: Vec<_> = logger::list_managed_log_files()
                .map_err(CliError::general)?
                .into_iter()
                .map(|p| {
                    let m = std::fs::metadata(&p).ok();
                    json!({
                        "log_file_path": p,
                        "log_file_name": p.file_name().and_then(|s| s.to_str()).unwrap_or_default(),
                        "file_size": m.as_ref().map(|x| x.len()).unwrap_or(0),
                    })
                })
                .collect();
            ctx.emit_ok(
                "logs.snapshot",
                &json!({
                    "log_dir_path": log_dir,
                    "log_file_path": log_file,
                    "line_limit": limit,
                    "file_size": meta.len(),
                    "content": content,
                    "available_files": files,
                }),
            )
        }
        LogsCmd::OpenDir => {
            let log_dir = logger::get_log_dir().map_err(CliError::general)?;
            open_with_os(&log_dir.to_string_lossy()).map_err(CliError::general)?;
            ctx.emit_ok("logs.open_dir", &json!({ "opened": log_dir }))
        }
    }
}
