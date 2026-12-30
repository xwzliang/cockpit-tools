//! Automated parity gate ensuring `cockpit-cli` stays in lockstep with
//! `src-tauri/src/lib.rs`, `UserConfig`, `tray_layout.rs`, and zero-Tauri
//! `cockpit-core`.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn extract_generate_handler_entries() -> Vec<String> {
    let lib_src = fs::read_to_string(repo_root().join("src-tauri/src/lib.rs"))
        .expect("read src-tauri/src/lib.rs");
    let start = lib_src
        .find("generate_handler![")
        .expect("generate_handler![ not found");
    let rest = &lib_src[start + "generate_handler![".len()..];
    let end = rest.find(']').expect("closing ] for generate_handler!");
    rest[..end]
        .lines()
        .map(|l| l.trim().trim_end_matches(',').trim())
        .filter(|l| !l.is_empty() && !l.starts_with("//"))
        .map(ToString::to_string)
        .collect()
}

fn extract_user_config_fields() -> BTreeSet<String> {
    let cfg_src = fs::read_to_string(repo_root().join("crates/cockpit-core/src/modules/config.rs"))
        .expect("read config.rs");
    let start = cfg_src
        .find("pub struct UserConfig {")
        .expect("UserConfig struct not found");
    let rest = &cfg_src[start + "pub struct UserConfig {".len()..];
    let end = rest.find("\n}").expect("end of UserConfig struct");
    let mut fields = BTreeSet::new();
    for line in rest[..end].lines() {
        let trimmed = line.trim();
        if let Some(after_pub) = trimmed.strip_prefix("pub ") {
            if let Some((name, _)) = after_pub.split_once(':') {
                let name = name.trim();
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    fields.insert(name.to_string());
                }
            }
        }
    }
    fields
}

/// Every handler group in `src-tauri/src/lib.rs` must be explicitly mapped to
/// a CLI surface here (no silently unmapped command groups).
fn is_mapped_group(group: &str) -> bool {
    matches!(
        group,
        "account"
            | "announcement"
            | "antigravity_legacy_instance"
            | "claude"
            | "claude_instance"
            | "codebuddy"
            | "codebuddy_cn"
            | "codebuddy_cn_instance"
            | "codebuddy_instance"
            | "codebuddy_session"
            | "codex"
            | "codex_instance"
            | "codex_pelican"
            | "cursor"
            | "cursor_instance"
            | "data_transfer"
            | "github_copilot"
            | "github_copilot_instance"
            | "grok"
            | "grok_instance"
            | "group"
            | "import"
            | "instance"
            | "kiro"
            | "kiro_instance"
            | "logs"
            | "oauth"
            | "provider_current"
            | "qoder"
            | "qoder_instance"
            | "remote_config"
            | "ssh_server"
            | "system"
            | "trae"
            | "trae_instance"
            | "update"
            | "wakeup"
            | "windsurf"
            | "windsurf_instance"
            | "workbuddy"
            | "workbuddy_ai"
            | "workbuddy_instance"
            | "zcode"
            | "zcode_instance"
            | "zed"
    )
}

/// Non-`commands::` entries explicitly classified as CLI-mapped or GUI-only.
fn is_classified_direct_entry(entry: &str) -> bool {
    matches!(
        entry,
        // Mapped to `cockpit status` / `cockpit system`
        "get_pending_auto_restores"
            // Explicit GUI-only WebView / renderer endpoints
            | "modules::codex_pelican_preview::codex_pelican_preview"
            | "modules::codex_pelican_preview::codex_pelican_browser"
            | "modules::renderer_recovery::renderer_probe_ack"
            | "modules::workbuddy_webview::is_workbuddy_webview_supported"
            | "modules::workbuddy_webview::open_workbuddy_webview"
            | "modules::workbuddy_webview::close_workbuddy_webview"
            | "modules::workbuddy_webview::list_workbuddy_webview_sessions"
    )
}

#[test]
fn tauri_generate_handler_groups_and_direct_entries_are_fully_classified() {
    let entries = extract_generate_handler_entries();
    assert!(
        entries.len() >= 760,
        "expected ~770 registered commands, found {}",
        entries.len()
    );

    let mut unmapped = Vec::new();
    for entry in &entries {
        if let Some(rest) = entry.strip_prefix("commands::") {
            let group = rest.split("::").next().unwrap_or("");
            if !is_mapped_group(group) {
                unmapped.push(entry.clone());
            }
        } else if !is_classified_direct_entry(entry) {
            unmapped.push(entry.clone());
        }
    }
    assert!(
        unmapped.is_empty(),
        "Found unmapped/unclassified Tauri commands: {unmapped:?}"
    );
}

#[test]
fn user_config_registry_covers_every_struct_field_exactly() {
    let struct_fields = extract_user_config_fields();
    assert!(
        struct_fields.len() >= 186,
        "expected >=186 UserConfig fields, found {}",
        struct_fields.len()
    );
    let registry_fields: BTreeSet<String> = cockpit_cli::config_registry::USER_CONFIG_SPECS
        .iter()
        .map(|f| f.field.to_string())
        .collect();

    let missing: Vec<_> = struct_fields.difference(&registry_fields).cloned().collect();
    let extra: Vec<_> = registry_fields.difference(&struct_fields).cloned().collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "UserConfig mismatch! missing={missing:?}, extra={extra:?}"
    );
}

#[test]
fn platform_and_instance_registries_have_exact_counts() {
    assert_eq!(cockpit_cli::platform::PlatformId::ALL.len(), 19);
    assert_eq!(cockpit_cli::platform::InstancePlatformId::ALL.len(), 15);
}

#[test]
fn cockpit_core_cargo_toml_remains_tauri_free() {
    let cargo_toml = fs::read_to_string(repo_root().join("crates/cockpit-core/Cargo.toml"))
        .expect("read cockpit-core/Cargo.toml");
    let non_comment_lines: Vec<&str> = cargo_toml
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect();
    let offending: Vec<&str> = non_comment_lines
        .into_iter()
        .filter(|l| l.to_ascii_lowercase().contains("tauri"))
        .collect();
    assert!(
        offending.is_empty(),
        "crates/cockpit-core/Cargo.toml must not depend on Tauri: {offending:?}"
    );
}
