use crate::output::{CliContext, CliError};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ManualSection {
    pub id: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub commands: &'static [&'static str],
}

pub const MANUAL_SECTIONS: &[ManualSection] = &[
    ManualSection {
        id: "quick-start",
        title: "Quick Start",
        summary: "Install/locate the CLI, verify health with `cockpit system doctor`, list accounts across all 18 platforms, and start `cockpit daemon` for background refresh/wakeup/backup tasks.",
        commands: &[
            "cockpit system doctor",
            "cockpit status",
            "cockpit config list",
            "cockpit daemon start",
        ],
    },
    ManualSection {
        id: "dashboard",
        title: "Dashboard & Status",
        summary: "View active accounts, quota health, running instances, daemon status, WebSocket/report ports, SSH targets, and pending auto-restore countdowns across all platforms.",
        commands: &[
            "cockpit status",
            "cockpit status --json",
            "cockpit status --compact",
        ],
    },
    ManualSection {
        id: "antigravity",
        title: "Antigravity IDE",
        summary: "Manage Antigravity accounts, OAuth login, quotas, seamless/legacy switching, switch history, auto-switch countdowns, interrupted task auto-resume, wakeup verification, and legacy instances.",
        commands: &[
            "cockpit account list antigravity",
            "cockpit account switch antigravity <account>",
            "cockpit antigravity switch-history list",
            "cockpit antigravity auto-resume list",
        ],
    },
    ManualSection {
        id: "providers",
        title: "Providers & Platforms",
        summary: "Manage all 18 supported platforms/variants: antigravity, codex, claude, github-copilot, windsurf, kiro, cursor, grok, codebuddy, codebuddy-cn, workbuddy, qoder, zed, zcode, trae, trae-solo, trae-cn, and trae-solo-cn.",
        commands: &[
            "cockpit account list codex",
            "cockpit account switch claude <account>",
            "cockpit account refresh cursor --all",
            "cockpit trae --variant trae-cn list",
        ],
    },
    ManualSection {
        id: "instances",
        title: "Instances & Sessions",
        summary: "Create, update, start, stop, and delete isolated client profiles across all 15 instance-capable platforms, plus Codex session browsing, trash, token stats, export/import, and visibility repair.",
        commands: &[
            "cockpit instance list codex",
            "cockpit instance create codex --name work",
            "cockpit instance start codex work",
            "cockpit codex session list",
        ],
    },
    ManualSection {
        id: "wakeup",
        title: "Wakeup & Verification",
        summary: "Configure scheduled or cron-based wakeup tasks for Antigravity and Codex, verify runtime readiness, run batch verification, inspect history, and manage pending confirmations.",
        commands: &[
            "cockpit wakeup models",
            "cockpit wakeup task list",
            "cockpit wakeup run-enabled",
            "cockpit codex wakeup cli-status",
        ],
    },
    ManualSection {
        id: "settings",
        title: "Settings & Configuration",
        summary: "Inspect and update all 186 UserConfig fields plus UI preferences, tray layout, user memory, app paths, refresh intervals, proxy/network settings, and diagnostics using typed dot-keys.",
        commands: &[
            "cockpit config list",
            "cockpit config get network.ws.port",
            "cockpit config set refresh.codex 5",
            "cockpit config validate",
        ],
    },
    ManualSection {
        id: "data-and-privacy",
        title: "Data, Security & Privacy",
        summary: "Control local backups, WebDAV sync, full config/instance/MFA/relay transfer, secret redaction (--reveal-secrets vs default masked output), privacy masking (--mask), external network kill-switch, and logs.",
        commands: &[
            "cockpit backup local list",
            "cockpit backup webdav test",
            "cockpit transfer export --out backup.json",
            "cockpit logs tail -n 100",
        ],
    },
];

pub fn run(ctx: &CliContext, section: Option<&str>, search: Option<&str>) -> Result<(), CliError> {
    let query = search.map(|s| s.to_ascii_lowercase());
    let filtered: Vec<&ManualSection> = MANUAL_SECTIONS
        .iter()
        .filter(|sec| {
            if let Some(target) = section {
                if !sec.id.eq_ignore_ascii_case(target) {
                    return false;
                }
            }
            if let Some(q) = &query {
                sec.id.to_ascii_lowercase().contains(q)
                    || sec.title.to_ascii_lowercase().contains(q)
                    || sec.summary.to_ascii_lowercase().contains(q)
                    || sec
                        .commands
                        .iter()
                        .any(|c| c.to_ascii_lowercase().contains(q))
            } else {
                true
            }
        })
        .collect();

    if filtered.is_empty() {
        return Err(CliError::not_found("No matching manual section found")
            .with_hint("Run `cockpit manual` to list all 8 sections."));
    }

    if ctx.is_machine_output() {
        return ctx.emit_ok("manual", &filtered);
    }

    for sec in filtered {
        println!("# {} ({})", sec.title, sec.id);
        println!("{}\n", sec.summary);
        for cmd in sec.commands {
            println!("  $ {cmd}");
        }
        println!();
    }
    Ok(())
}
