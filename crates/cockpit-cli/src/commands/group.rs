use clap::Subcommand;
use cockpit_core::modules::group_settings::{self, GroupSettings};
use serde_json::json;

use crate::output::{CliContext, CliError};

#[derive(Subcommand)]
pub enum GroupCmd {
    /// Show full group settings JSON (model groups, names, order, display prefs)
    Show,
    /// Replace group settings from a JSON file or stdin (`-`)
    SetJson { file: String },
    /// Print the on-disk group_settings.json file path
    Path,
}

pub fn run(ctx: &CliContext, cmd: GroupCmd) -> Result<(), CliError> {
    match cmd {
        GroupCmd::Show => {
            let settings = group_settings::load_group_settings();
            ctx.emit_ok("group.show", &settings)
        }
        GroupCmd::SetJson { file } => {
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
            let settings: GroupSettings =
                serde_json::from_str(&raw).map_err(|e| CliError::invalid_args(e.to_string()))?;
            if ctx.dry_run {
                return ctx.emit_ok("group.set_json", &json!({ "dry_run": true, "settings": settings }));
            }
            group_settings::update_group_settings(settings.clone()).map_err(CliError::general)?;
            ctx.emit_ok("group.set_json", &settings)
        }
        GroupCmd::Path => {
            let path = ctx.resolve_data_dir()?.join("group_settings.json");
            ctx.emit_ok("group.path", &json!({ "path": path }))
        }
    }
}
