pub mod cli_host;
pub mod commands;
pub mod config_registry;
pub mod ipc_client;
pub mod output;
pub mod platform;

use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::{generate, Shell};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

use crate::commands::{
    account::AccountCmd,
    backup::BackupCmd,
    codex_suite::{AutoResumeCmd, LocalAccessCmd, PelicanCmd, QueueCmd, SessionCmd, WakeupCmd},
    config::ConfigCmd,
    daemon::DaemonCmd,
    extras::{AnnounceCmd, ImportCmd, RelayCmd, RemoteConfigCmd, UpdateCmd},
    group::GroupCmd,
    instance::InstanceCmd,
    logs::LogsCmd,
    mfa::MfaCmd,
    ssh::SshCmd,
    system::SystemCmd,
};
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
    /// Combined cross-platform status dashboard (all 18 platforms, instances, IPC)
    Status {
        /// Compact single-line summary
        #[arg(long)]
        compact: bool,
    },
    /// Unified account management across all 18 platforms
    #[command(alias = "acc")]
    Account {
        #[command(subcommand)]
        action: AccountCmd,
    },
    /// Manage multi-instance profiles across all 15 instance stores
    #[command(alias = "inst")]
    Instance {
        #[command(subcommand)]
        action: InstanceCmd,
    },
    /// Manage the headless background daemon, IPC events, and OS service unit
    Daemon {
        #[command(subcommand)]
        action: DaemonCmd,
    },
    /// Manage SSH servers and remote account sync
    Ssh {
        #[command(subcommand)]
        action: SshCmd,
    },
    /// Inspect or replace model group settings
    Group {
        #[command(subcommand)]
        action: GroupCmd,
    },
    /// Local backup storage and WebDAV remote backups
    Backup {
        #[command(subcommand)]
        action: BackupCmd,
    },
    /// Manage Codex local-access API gateway, keys, stats, and sidecar
    LocalAccess {
        #[command(subcommand)]
        action: LocalAccessCmd,
    },
    /// Manage the Codex task queue
    Queue {
        #[command(subcommand)]
        action: QueueCmd,
    },
    /// Inspect and configure Codex auto-resume
    AutoResume {
        #[command(subcommand)]
        action: AutoResumeCmd,
    },
    /// Manage Codex Pelican batches and artifacts
    Pelican {
        #[command(subcommand)]
        action: PelicanCmd,
    },
    /// Inspect Codex sessions and session trash across instances
    Session {
        #[command(subcommand)]
        action: SessionCmd,
    },
    /// Inspect wakeup status and run history (Codex & Antigravity)
    Wakeup {
        #[command(subcommand)]
        action: WakeupCmd,
    },
    /// Local 2FA / TOTP vault (RFC 6238; optional `--features qr` for image scan)
    Mfa {
        #[command(subcommand)]
        action: MfaCmd,
    },
    /// Manage API relay keys (apikey_fun_keys.json)
    Relay {
        #[command(subcommand)]
        action: RelayCmd,
    },
    /// Check updates, release history, and auto-check policy
    Update {
        #[command(subcommand)]
        action: UpdateCmd,
    },
    /// Announcements and sponsor module state
    Announce {
        #[command(subcommand)]
        action: AnnounceCmd,
    },
    /// Remote configuration state and refresh
    RemoteConfig {
        #[command(subcommand)]
        action: RemoteConfigCmd,
    },
    /// External URL import and local IDE auto-import scan
    Import {
        #[command(subcommand)]
        action: ImportCmd,
    },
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
    /// Antigravity accounts (shorthand for `account ... antigravity`)
    #[command(alias = "ag")]
    Antigravity {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Codex accounts (shorthand for `account ... codex`)
    Codex {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Claude accounts (shorthand for `account ... claude`)
    #[command(alias = "claude-manager")]
    Claude {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// GitHub Copilot accounts (shorthand for `account ... github-copilot`)
    #[command(alias = "ghcp", alias = "copilot")]
    GithubCopilot {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Windsurf accounts
    Windsurf {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Kiro accounts
    Kiro {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Cursor accounts
    Cursor {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Grok accounts
    Grok {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// CodeBuddy accounts
    #[command(alias = "cb")]
    Codebuddy {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// CodeBuddy CN accounts
    #[command(alias = "cbcn")]
    CodebuddyCn {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// WorkBuddy accounts
    #[command(alias = "wb")]
    Workbuddy {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Qoder accounts
    Qoder {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Zed accounts
    Zed {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// ZCode accounts
    Zcode {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Trae accounts
    Trae {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Trae Solo accounts
    TraeSolo {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Trae CN accounts
    TraeCn {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Trae Solo CN accounts
    TraeSoloCn {
        #[command(subcommand)]
        action: PlatformAccountAction,
    },
    /// Legacy alias: list accounts for a platform
    List { platform: String },
    /// Legacy alias: switch accounts for a specific platform
    Switch { platform: String, account: String },
    /// Legacy alias: show current quota for a platform
    Quota { platform: String },
}

#[derive(Subcommand)]
pub enum PlatformAccountAction {
    /// List accounts
    #[command(alias = "ls")]
    List {
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        search: Option<String>,
    },
    /// Show current active account
    Current,
    /// Show full details for one account
    Show { selector: String },
    /// Switch active account
    Switch { selector: String },
    /// Delete one or more accounts
    #[command(alias = "rm")]
    Delete { selectors: Vec<String> },
    /// Refresh token/quota for one or all accounts
    Refresh {
        selector: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        current: bool,
    },
    /// Import accounts from JSON file or stdin (`-`)
    ImportJson { file: String },
    /// Export accounts JSON
    Export {
        #[arg(long)]
        out: Option<PathBuf>,
        selectors: Vec<String>,
    },
    /// View or modify account tags
    Tags {
        selector: String,
        #[arg(long)]
        set: Option<String>,
        #[arg(long)]
        add: Option<String>,
        #[arg(long)]
        remove: Option<String>,
    },
    /// Print index file path
    IndexPath,
    /// Import account(s) from local IDE/CLI storage
    ImportLocal,
    /// Start OAuth / device-code login flow
    Login {
        #[arg(long)]
        no_wait: bool,
        #[arg(long)]
        open: bool,
    },
    /// Cancel a pending OAuth login flow
    LoginCancel {
        #[arg(long)]
        login_id: Option<String>,
    },
    /// Submit pasted OAuth callback URL
    LoginCallback {
        login_id: String,
        callback_url: String,
    },
    /// Query or claim daily check-in
    Checkin {
        selector: String,
        #[arg(long)]
        claim: bool,
        #[arg(long)]
        device_id: Option<String>,
    },
}

impl PlatformAccountAction {
    fn into_account_cmd(self, platform: &str) -> AccountCmd {
        let p = platform.to_string();
        match self {
            Self::List { tag, search } => AccountCmd::List {
                platform: p,
                tag,
                search,
            },
            Self::Current => AccountCmd::Current { platform: p },
            Self::Show { selector } => AccountCmd::Show {
                platform: p,
                selector,
            },
            Self::Switch { selector } => AccountCmd::Switch {
                platform: p,
                selector,
            },
            Self::Delete { selectors } => AccountCmd::Delete {
                platform: p,
                selectors,
            },
            Self::Refresh {
                selector,
                all,
                current,
            } => AccountCmd::Refresh {
                platform: p,
                selector,
                all,
                current,
            },
            Self::ImportJson { file } => AccountCmd::ImportJson { platform: p, file },
            Self::Export { out, selectors } => AccountCmd::Export {
                platform: p,
                out,
                selectors,
            },
            Self::Tags {
                selector,
                set,
                add,
                remove,
            } => AccountCmd::Tags {
                platform: p,
                selector,
                set,
                add,
                remove,
            },
            Self::IndexPath => AccountCmd::IndexPath { platform: p },
            Self::ImportLocal => AccountCmd::ImportLocal { platform: p },
            Self::Login { no_wait, open } => AccountCmd::Login {
                platform: p,
                no_wait,
                open,
            },
            Self::LoginCancel { login_id } => AccountCmd::LoginCancel {
                platform: p,
                login_id,
            },
            Self::LoginCallback {
                login_id,
                callback_url,
            } => AccountCmd::LoginCallback {
                platform: p,
                login_id,
                callback_url,
            },
            Self::Checkin {
                selector,
                claim,
                device_id,
            } => AccountCmd::Checkin {
                platform: p,
                selector,
                claim,
                device_id,
            },
        }
    }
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

    let is_daemon_run = matches!(
        cli.command,
        Some(Commands::Daemon {
            action: commands::daemon::DaemonCmd::Run { .. }
        })
    );
    if !is_daemon_run {
        cockpit_core::host_runtime::init_host_runtime(Arc::new(cli_host::CliHostRuntime::new(
            ctx.effective_format() == OutputFormat::Jsonl,
            !ctx.is_interactive(),
            ctx.verbose,
        )));
    }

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
        Some(Commands::Status { compact }) => ("status", commands::status::run(ctx, compact)),
        Some(Commands::Account { action }) => ("account", commands::account::run(ctx, action).await),
        Some(Commands::Instance { action }) => {
            ("instance", commands::instance::run(ctx, action).await)
        }
        Some(Commands::Daemon { action }) => ("daemon", commands::daemon::run(ctx, action).await),
        Some(Commands::Ssh { action }) => ("ssh", commands::ssh::run(ctx, action).await),
        Some(Commands::Group { action }) => ("group", commands::group::run(ctx, action).await),
        Some(Commands::Backup { action }) => ("backup", commands::backup::run(ctx, action).await),
        Some(Commands::LocalAccess { action }) => (
            "local-access",
            commands::codex_suite::run_local_access(ctx, action).await,
        ),
        Some(Commands::Queue { action }) => {
            ("queue", commands::codex_suite::run_queue(ctx, action).await)
        }
        Some(Commands::AutoResume { action }) => (
            "auto-resume",
            commands::codex_suite::run_auto_resume(ctx, action).await,
        ),
        Some(Commands::Pelican { action }) => (
            "pelican",
            commands::codex_suite::run_pelican(ctx, action).await,
        ),
        Some(Commands::Session { action }) => (
            "session",
            commands::codex_suite::run_session(ctx, action).await,
        ),
        Some(Commands::Wakeup { action }) => (
            "wakeup",
            commands::codex_suite::run_wakeup(ctx, action).await,
        ),
        Some(Commands::Mfa { action }) => ("mfa", commands::mfa::run(ctx, action)),
        Some(Commands::Relay { action }) => ("relay", commands::extras::run_relay(ctx, action)),
        Some(Commands::Update { action }) => ("update", commands::extras::run_update(ctx, action)),
        Some(Commands::Announce { action }) => {
            ("announce", commands::extras::run_announce(ctx, action).await)
        }
        Some(Commands::RemoteConfig { action }) => (
            "remote-config",
            commands::extras::run_remote_config(ctx, action).await,
        ),
        Some(Commands::Import { action }) => {
            ("import", commands::extras::run_import(ctx, action).await)
        }
        Some(Commands::Config { action }) => ("config", commands::config::run(ctx, action).await),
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
        Some(Commands::Antigravity { action }) => (
            "antigravity",
            commands::account::run(ctx, action.into_account_cmd("antigravity")).await,
        ),
        Some(Commands::Codex { action }) => (
            "codex",
            commands::account::run(ctx, action.into_account_cmd("codex")).await,
        ),
        Some(Commands::Claude { action }) => (
            "claude",
            commands::account::run(ctx, action.into_account_cmd("claude")).await,
        ),
        Some(Commands::GithubCopilot { action }) => (
            "github-copilot",
            commands::account::run(ctx, action.into_account_cmd("github-copilot")).await,
        ),
        Some(Commands::Windsurf { action }) => (
            "windsurf",
            commands::account::run(ctx, action.into_account_cmd("windsurf")).await,
        ),
        Some(Commands::Kiro { action }) => (
            "kiro",
            commands::account::run(ctx, action.into_account_cmd("kiro")).await,
        ),
        Some(Commands::Cursor { action }) => (
            "cursor",
            commands::account::run(ctx, action.into_account_cmd("cursor")).await,
        ),
        Some(Commands::Grok { action }) => (
            "grok",
            commands::account::run(ctx, action.into_account_cmd("grok")).await,
        ),
        Some(Commands::Codebuddy { action }) => (
            "codebuddy",
            commands::account::run(ctx, action.into_account_cmd("codebuddy")).await,
        ),
        Some(Commands::CodebuddyCn { action }) => (
            "codebuddy-cn",
            commands::account::run(ctx, action.into_account_cmd("codebuddy-cn")).await,
        ),
        Some(Commands::Workbuddy { action }) => (
            "workbuddy",
            commands::account::run(ctx, action.into_account_cmd("workbuddy")).await,
        ),
        Some(Commands::Qoder { action }) => (
            "qoder",
            commands::account::run(ctx, action.into_account_cmd("qoder")).await,
        ),
        Some(Commands::Zed { action }) => (
            "zed",
            commands::account::run(ctx, action.into_account_cmd("zed")).await,
        ),
        Some(Commands::Zcode { action }) => (
            "zcode",
            commands::account::run(ctx, action.into_account_cmd("zcode")).await,
        ),
        Some(Commands::Trae { action }) => (
            "trae",
            commands::account::run(ctx, action.into_account_cmd("trae")).await,
        ),
        Some(Commands::TraeSolo { action }) => (
            "trae-solo",
            commands::account::run(ctx, action.into_account_cmd("trae-solo")).await,
        ),
        Some(Commands::TraeCn { action }) => (
            "trae-cn",
            commands::account::run(ctx, action.into_account_cmd("trae-cn")).await,
        ),
        Some(Commands::TraeSoloCn { action }) => (
            "trae-solo-cn",
            commands::account::run(ctx, action.into_account_cmd("trae-solo-cn")).await,
        ),
        Some(Commands::List { platform }) => (
            "account.list",
            commands::account::run(
                ctx,
                AccountCmd::List {
                    platform,
                    tag: None,
                    search: None,
                },
            )
            .await,
        ),
        Some(Commands::Switch { platform, account }) => (
            "account.switch",
            commands::account::run(
                ctx,
                AccountCmd::Switch {
                    platform,
                    selector: account,
                },
            )
            .await,
        ),
        Some(Commands::Quota { platform }) => (
            "account.refresh",
            commands::account::run(
                ctx,
                AccountCmd::Refresh {
                    platform,
                    selector: None,
                    all: false,
                    current: true,
                },
            )
            .await,
        ),
        None => {
            let mut cmd = Cli::command();
            let _ = cmd.print_help();
            println!();
            ("help", Ok(()))
        }
    }
}

pub async fn run() -> anyhow::Result<()> {
    let code = run_with_exit_code().await;
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}
