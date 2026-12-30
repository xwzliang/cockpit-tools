pub mod cli_host;
pub mod commands;
pub mod config_registry;
pub mod output;

use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::{generate, Shell};
use cockpit_core::modules::{cursor_account, github_copilot_account};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use tabled::{Table, Tabled};

use crate::commands::{config::ConfigCmd, logs::LogsCmd, system::SystemCmd};
use crate::output::{CliContext, CliError, ExitCode, OutputFormat};

#[derive(Parser)]
#[command(
    name = "cockpit",
    author,
    version,
    about = "Cockpit Tools CLI — full-parity headless interface for Cockpit Tools",
    long_about = None
)]
pub struct Cli {
    /// Select production (`prod`) or development (`dev`) profile
    #[arg(long, global = true, env = "COCKPIT_TOOLS_PROFILE")]
    pub profile: Option<String>,

    /// Override the shared data directory (default: ~/.antigravity_cockpit)
    #[arg(long, global = true, env = "COCKPIT_TOOLS_DATA_DIR")]
    pub data_dir: Option<PathBuf>,

    /// Output format
    #[arg(short = 'o', long, global = true, value_enum, env = "COCKPIT_FORMAT", default_value_t = OutputFormat::Table)]
    pub format: OutputFormat,

    /// Shorthand for --format json
    #[arg(long, global = true)]
    pub json: bool,

    /// Disable ANSI color output (also honors non-empty NO_COLOR)
    #[arg(long, global = true)]
    pub no_color: bool,

    /// Never prompt for interactive input (also honors non-empty COCKPIT_NO_INPUT)
    #[arg(long, global = true)]
    pub no_input: bool,

    /// Skip confirmation prompts for destructive operations
    #[arg(short = 'y', long, global = true)]
    pub yes: bool,

    /// Print planned mutations without modifying disk or processes
    #[arg(long, global = true)]
    pub dry_run: bool,

    /// Mask emails and account identifiers (privacy mode; also honors COCKPIT_PRIVACY)
    #[arg(long, alias = "privacy", global = true)]
    pub mask: bool,

    /// Print unmasked secrets (tokens, API keys, WebDAV passwords, report token)
    #[arg(long, global = true)]
    pub reveal_secrets: bool,

    /// Override network/IPC timeout in seconds
    #[arg(long, global = true)]
    pub timeout: Option<u64>,

    /// Override daemon IPC socket / named pipe path
    #[arg(long, global = true, env = "COCKPIT_DAEMON_SOCK")]
    pub daemon_sock: Option<PathBuf>,

    /// Bypass daemon/GUI IPC forwarding and access stores directly via StoreFileLock
    #[arg(long, global = true)]
    pub no_daemon: bool,

    /// Increase diagnostic verbosity on stderr (-v, -vv)
    #[arg(short = 'v', long, global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,

    /// Suppress non-error output
    #[arg(short = 'q', long, global = true)]
    pub quiet: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Inspect and update all 186 UserConfig fields and auxiliary settings stores
    Config {
        #[command(subcommand)]
        action: ConfigCmd,
    },
    /// Inspect, tail, follow, or open managed log files
    Logs {
        #[command(subcommand)]
        action: LogsCmd,
    },
    /// System paths, diagnostics, doctor, corrupted files, and auto-restores
    System {
        #[command(subcommand)]
        action: SystemCmd,
    },
    /// Offline searchable CLI manual (all 8 ManualPage sections)
    Manual {
        section: Option<String>,
        #[arg(long)]
        search: Option<String>,
    },
    /// Generate shell completion scripts
    Completions {
        #[arg(value_enum)]
        shell: Shell,
    },
    /// Emit JSON Schema for configuration or output envelopes
    Schema {
        #[arg(long, default_value = "config", value_parser = ["config", "envelope"])]
        target: String,
    },
    /// Legacy alias: list accounts for a platform
    List { platform: String },
    /// Legacy alias: switch accounts for a specific platform
    Switch { platform: String, account: String },
    /// Legacy alias: show current quota for a platform
    Quota { platform: String },
}

#[derive(Tabled)]
struct AccountDisplay {
    #[tabled(rename = "ID")]
    id: String,
    #[tabled(rename = "Email")]
    email: String,
    #[tabled(rename = "Plan")]
    plan: String,
    #[tabled(rename = "Tags")]
    tags: String,
}

pub async fn run_with_exit_code() -> i32 {
    let cli = Cli::parse();

    if let Some(profile) = &cli.profile {
        std::env::set_var("COCKPIT_TOOLS_PROFILE", profile);
    }
    if let Some(data_dir) = &cli.data_dir {
        std::env::set_var("COCKPIT_TOOLS_DATA_DIR", data_dir);
    }

    let format = if cli.json {
        OutputFormat::Json
    } else {
        cli.format
    };

    let env_truthy = |name: &str| {
        std::env::var(name)
            .ok()
            .is_some_and(|v| {
                let l = v.trim().to_ascii_lowercase();
                !l.is_empty() && l != "0" && l != "false" && l != "no" && l != "off"
            })
    };
    let no_color = cli.no_color || std::env::var("NO_COLOR").ok().is_some_and(|v| !v.is_empty());
    let no_input = cli.no_input || env_truthy("COCKPIT_NO_INPUT");
    let mask = cli.mask || env_truthy("COCKPIT_PRIVACY");
    let no_daemon = cli.no_daemon || env_truthy("COCKPIT_NO_DAEMON");

    if no_color {
        colored::control::set_override(false);
    }

    let ctx = CliContext {
        format,
        no_color,
        no_input,
        yes: cli.yes,
        dry_run: cli.dry_run,
        mask,
        reveal_secrets: cli.reveal_secrets,
        no_daemon,
        daemon_sock: cli.daemon_sock,
        timeout_secs: cli.timeout,
        verbose: cli.verbose,
        quiet: cli.quiet,
        data_dir: cli.data_dir,
        profile: cli.profile,
    };

    cockpit_core::host_runtime::init_host_runtime(Arc::new(cli_host::CliHostRuntime::new(
        ctx.effective_format() == OutputFormat::Jsonl,
        !ctx.is_interactive(),
        ctx.verbose,
    )));

    let (cmd_name, result) = dispatch(&ctx, cli.command).await;
    match result {
        Ok(()) => ExitCode::Success.as_i32(),
        Err(err) => {
            ctx.emit_error(cmd_name, &err);
            err.exit_code.as_i32()
        }
    }
}

async fn dispatch(ctx: &CliContext, command: Option<Commands>) -> (&'static str, Result<(), CliError>) {
    match command {
        Some(Commands::Config { action }) => ("config", commands::config::run(ctx, action)),
        Some(Commands::Logs { action }) => ("logs", commands::logs::run(ctx, action)),
        Some(Commands::System { action }) => ("system", commands::system::run(ctx, action)),
        Some(Commands::Manual { section, search }) => (
            "manual",
            commands::manual::run(ctx, section.as_deref(), search.as_deref()),
        ),
        Some(Commands::Completions { shell }) => {
            let mut cmd = Cli::command();
            generate(shell, &mut cmd, "cockpit", &mut std::io::stdout());
            ("completions", Ok(()))
        }
        Some(Commands::Schema { target }) => {
            let schema = match target.as_str() {
                "envelope" => json!({
                    "$schema": "https://json-schema.org/draft/2020-12/schema",
                    "title": "Cockpit CLI Envelope",
                    "type": "object",
                    "required": ["schema_version", "ok", "command"],
                    "properties": {
                        "schema_version": { "type": "integer", "const": output::SCHEMA_VERSION },
                        "ok": { "type": "boolean" },
                        "command": { "type": "string" },
                        "data": {},
                        "warnings": { "type": "array", "items": { "type": "string" } },
                        "error": {
                            "type": "object",
                            "properties": {
                                "code": { "type": "string" },
                                "message": { "type": "string" },
                                "hint": { "type": ["string", "null"] },
                                "details": {}
                            }
                        }
                    }
                }),
                _ => config_registry::json_schema(),
            };
            println!("{}", serde_json::to_string_pretty(&schema).unwrap());
            ("schema", Ok(()))
        }
        Some(Commands::List { platform }) => ("list", legacy_list(ctx, &platform)),
        Some(Commands::Switch { platform, account }) => ("switch", legacy_switch(&platform, &account)),
        Some(Commands::Quota { platform }) => (
            "quota",
            Err(CliError::invalid_args(format!(
                "Quota subcommand is moving to `cockpit account refresh {platform}` in Phase 2"
            ))),
        ),
        None => {
            let mut cmd = Cli::command();
            let _ = cmd.print_help();
            println!();
            ("help", Ok(()))
        }
    }
}

fn legacy_list(ctx: &CliContext, platform: &str) -> Result<(), CliError> {
    match platform.to_lowercase().as_str() {
        "cursor" => {
            let accounts = cursor_account::list_accounts();
            if ctx.is_machine_output() {
                return ctx.emit_ok("account.list", &accounts);
            }
            display_accounts(
                accounts
                    .iter()
                    .map(|a| AccountDisplay {
                        id: a.id.clone(),
                        email: if ctx.mask {
                            output::mask_email(&a.email)
                        } else {
                            a.email.clone()
                        },
                        plan: a.membership_type.clone().unwrap_or_default(),
                        tags: a.tags.as_ref().map(|t| t.join(", ")).unwrap_or_default(),
                    })
                    .collect(),
            );
            Ok(())
        }
        "copilot" | "github_copilot" | "github-copilot" | "ghcp" => {
            let accounts = github_copilot_account::list_accounts();
            if ctx.is_machine_output() {
                return ctx.emit_ok("account.list", &accounts);
            }
            display_accounts(
                accounts
                    .iter()
                    .map(|a| AccountDisplay {
                        id: a.id.clone(),
                        email: a.github_email.clone().unwrap_or_default(),
                        plan: a.copilot_plan.clone().unwrap_or_default(),
                        tags: a.tags.as_ref().map(|t| t.join(", ")).unwrap_or_default(),
                    })
                    .collect(),
            );
            Ok(())
        }
        other => Err(CliError::invalid_args(format!("Unknown platform: {other}"))),
    }
}

fn legacy_switch(platform: &str, account: &str) -> Result<(), CliError> {
    match platform.to_lowercase().as_str() {
        "cursor" => cursor_account::inject_to_cursor(account)
            .map(|_| println!("Switched Cursor account to {account}"))
            .map_err(CliError::general),
        other => Err(CliError::invalid_args(format!(
            "Legacy switch does not support `{other}` yet; full 18-platform support arrives in Phase 2"
        ))),
    }
}

fn display_accounts(accounts: Vec<AccountDisplay>) {
    if accounts.is_empty() {
        println!("No accounts found.");
    } else {
        println!("{}", Table::new(accounts));
    }
}

pub async fn run() -> anyhow::Result<()> {
    let code = run_with_exit_code().await;
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}
