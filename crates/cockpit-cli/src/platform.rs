use serde::Serialize;
use std::str::FromStr;

/// Canonical 18 platform IDs / variants matching `tray_layout.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlatformId {
    Antigravity,
    Codex,
    Claude,
    GithubCopilot,
    Windsurf,
    Kiro,
    Cursor,
    Grok,
    Codebuddy,
    CodebuddyCn,
    Workbuddy,
    WorkbuddyAi,
    Qoder,
    Zed,
    Zcode,
    Trae,
    TraeSolo,
    TraeCn,
    TraeSoloCn,
}

impl PlatformId {
    pub const ALL: &'static [PlatformId] = &[
        Self::Antigravity,
        Self::Codex,
        Self::Claude,
        Self::GithubCopilot,
        Self::Windsurf,
        Self::Kiro,
        Self::Cursor,
        Self::Grok,
        Self::Codebuddy,
        Self::CodebuddyCn,
        Self::Workbuddy,
        Self::WorkbuddyAi,
        Self::Qoder,
        Self::Zed,
        Self::Zcode,
        Self::Trae,
        Self::TraeSolo,
        Self::TraeCn,
        Self::TraeSoloCn,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::GithubCopilot => "github-copilot",
            Self::Windsurf => "windsurf",
            Self::Kiro => "kiro",
            Self::Cursor => "cursor",
            Self::Grok => "grok",
            Self::Codebuddy => "codebuddy",
            Self::CodebuddyCn => "codebuddy-cn",
            Self::Workbuddy => "workbuddy",
            Self::WorkbuddyAi => "workbuddy-ai",
            Self::Qoder => "qoder",
            Self::Zed => "zed",
            Self::Zcode => "zcode",
            Self::Trae => "trae",
            Self::TraeSolo => "trae-solo",
            Self::TraeCn => "trae-cn",
            Self::TraeSoloCn => "trae-solo-cn",
        }
    }

    pub fn provider_key(self) -> &'static str {
        match self {
            Self::CodebuddyCn => "codebuddy_cn",
            Self::TraeSolo => "trae_solo",
            Self::TraeCn => "trae_cn",
            Self::TraeSoloCn => "trae_solo_cn",
            other => other.as_str(),
        }
    }

    pub fn index_filename(self) -> &'static str {
        match self {
            Self::Antigravity => "accounts.json",
            Self::Codex => "codex_accounts.json",
            Self::Claude => "claude_accounts.json",
            Self::GithubCopilot => "github_copilot_accounts.json",
            Self::Windsurf => "windsurf_accounts.json",
            Self::Kiro => "kiro_accounts.json",
            Self::Cursor => "cursor_accounts.json",
            Self::Grok => "grok_accounts.json",
            Self::Codebuddy => "codebuddy_accounts.json",
            Self::CodebuddyCn => "codebuddy_cn_accounts.json",
            Self::Workbuddy => "workbuddy_accounts.json",
            Self::WorkbuddyAi => "workbuddy_ai_accounts",
            Self::Qoder => "qoder_accounts.json",
            Self::Zed => "zed_accounts.json",
            Self::Zcode => "zcode_accounts.json",
            Self::Trae | Self::TraeSolo | Self::TraeCn | Self::TraeSoloCn => "trae_accounts.json",
        }
    }

    pub fn trae_platform_key(self) -> Option<&'static str> {
        match self {
            Self::Trae => Some("trae"),
            Self::TraeSolo => Some("trae_solo"),
            Self::TraeCn => Some("trae_cn"),
            Self::TraeSoloCn => Some("trae_solo_cn"),
            _ => None,
        }
    }
}

impl FromStr for PlatformId {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let key = raw.trim().to_ascii_lowercase().replace('_', "-");
        match key.as_str() {
            "antigravity" | "ag" => Ok(Self::Antigravity),
            "codex" => Ok(Self::Codex),
            "claude" | "claude-manager" | "claude-cli" => Ok(Self::Claude),
            "github-copilot" | "copilot" | "ghcp" => Ok(Self::GithubCopilot),
            "windsurf" | "devin" => Ok(Self::Windsurf),
            "kiro" => Ok(Self::Kiro),
            "cursor" => Ok(Self::Cursor),
            "grok" => Ok(Self::Grok),
            "codebuddy" | "cb" => Ok(Self::Codebuddy),
            "codebuddy-cn" | "cbcn" => Ok(Self::CodebuddyCn),
            "workbuddy" | "wb" => Ok(Self::Workbuddy),
            "workbuddy-ai" | "workbuddy_ai" | "wb-ai" => Ok(Self::WorkbuddyAi),
            "qoder" => Ok(Self::Qoder),
            "zed" => Ok(Self::Zed),
            "zcode" => Ok(Self::Zcode),
            "trae" => Ok(Self::Trae),
            "trae-solo" => Ok(Self::TraeSolo),
            "trae-cn" => Ok(Self::TraeCn),
            "trae-solo-cn" => Ok(Self::TraeSoloCn),
            other => Err(format!(
                "Unknown platform `{other}`. Valid platforms: {}",
                Self::ALL
                    .iter()
                    .map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}

/// All 15 instance-capable platform stores (14 standard + `antigravity-legacy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstancePlatformId {
    Antigravity,
    AntigravityLegacy,
    Codex,
    Claude,
    GithubCopilot,
    Windsurf,
    Kiro,
    Cursor,
    Grok,
    Codebuddy,
    CodebuddyCn,
    Qoder,
    Zcode,
    Trae,
    Workbuddy,
}

impl InstancePlatformId {
    pub const ALL: &'static [InstancePlatformId] = &[
        Self::Antigravity,
        Self::AntigravityLegacy,
        Self::Codex,
        Self::Claude,
        Self::GithubCopilot,
        Self::Windsurf,
        Self::Kiro,
        Self::Cursor,
        Self::Grok,
        Self::Codebuddy,
        Self::CodebuddyCn,
        Self::Qoder,
        Self::Zcode,
        Self::Trae,
        Self::Workbuddy,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::AntigravityLegacy => "antigravity-legacy",
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::GithubCopilot => "github-copilot",
            Self::Windsurf => "windsurf",
            Self::Kiro => "kiro",
            Self::Cursor => "cursor",
            Self::Grok => "grok",
            Self::Codebuddy => "codebuddy",
            Self::CodebuddyCn => "codebuddy-cn",
            Self::Qoder => "qoder",
            Self::Zcode => "zcode",
            Self::Trae => "trae",
            Self::Workbuddy => "workbuddy",
        }
    }
}

impl FromStr for InstancePlatformId {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let key = raw.trim().to_ascii_lowercase().replace('_', "-");
        match key.as_str() {
            "antigravity" | "ag" => Ok(Self::Antigravity),
            "antigravity-legacy" | "ag-legacy" => Ok(Self::AntigravityLegacy),
            "codex" => Ok(Self::Codex),
            "claude" | "claude-manager" => Ok(Self::Claude),
            "github-copilot" | "copilot" | "ghcp" => Ok(Self::GithubCopilot),
            "windsurf" | "devin" => Ok(Self::Windsurf),
            "kiro" => Ok(Self::Kiro),
            "cursor" => Ok(Self::Cursor),
            "grok" => Ok(Self::Grok),
            "codebuddy" | "cb" => Ok(Self::Codebuddy),
            "codebuddy-cn" | "cbcn" => Ok(Self::CodebuddyCn),
            "qoder" => Ok(Self::Qoder),
            "zcode" => Ok(Self::Zcode),
            "trae" | "trae-solo" | "trae-cn" | "trae-solo-cn" => Ok(Self::Trae),
            "workbuddy" | "wb" => Ok(Self::Workbuddy),
            other => Err(format!(
                "Unknown instance platform `{other}`. Valid instance platforms: {}",
                Self::ALL
                    .iter()
                    .map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_18_platforms_and_aliases() {
        assert_eq!(PlatformId::ALL.len(), 19);
        assert_eq!(PlatformId::from_str("wb-ai").unwrap(), PlatformId::WorkbuddyAi);
        for p in PlatformId::ALL {
            assert_eq!(PlatformId::from_str(p.as_str()).unwrap(), *p);
        }
        assert_eq!(PlatformId::from_str("ag").unwrap(), PlatformId::Antigravity);
        assert_eq!(PlatformId::from_str("ghcp").unwrap(), PlatformId::GithubCopilot);
        assert_eq!(PlatformId::from_str("cbcn").unwrap(), PlatformId::CodebuddyCn);
        assert_eq!(PlatformId::from_str("wb").unwrap(), PlatformId::Workbuddy);
        assert_eq!(PlatformId::from_str("claude_manager").unwrap(), PlatformId::Claude);
        assert_eq!(PlatformId::from_str("trae_solo_cn").unwrap(), PlatformId::TraeSoloCn);
    }

    #[test]
    fn parses_all_15_instance_platforms() {
        assert_eq!(InstancePlatformId::ALL.len(), 15);
        for p in InstancePlatformId::ALL {
            assert_eq!(InstancePlatformId::from_str(p.as_str()).unwrap(), *p);
        }
        assert_eq!(
            InstancePlatformId::from_str("ag-legacy").unwrap(),
            InstancePlatformId::AntigravityLegacy
        );
    }
}
