//! Optional host callback bridge used to invert the small set of calls from
//! core modules back into desktop-level command orchestration (e.g. legacy
//! Antigravity desktop switching, Codex instance gateway watchdog updates, and
//! DeepSeek balance snapshots).
//!
//! Pure CLI/daemon hosts can register their own implementation or leave the
//! default no-op implementation installed.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekBalanceInfo {
    pub is_available: bool,
    pub currency: Option<String>,
    pub total_balance: Option<f64>,
    pub granted_balance: Option<f64>,
    pub topped_up_balance: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AntigravityVersionInfo {
    pub product_name: String,
    pub version: String,
    pub app_path: String,
    pub source: String,
}

/// Narrow inversion-of-control trait for the handful of core-to-command calls
/// that existed before `cockpit-core` extraction.
pub trait CoreHooks: Send + Sync {
    /// Notify the Codex mixed-model gateway watchdog after saving instance store.
    fn on_codex_instance_store_saved(&self, _store_json: serde_json::Value) {}

    /// Resolve installed Antigravity version info for a target (`"antigravity"` or `"antigravity_ide"`).
    fn resolve_antigravity_version(&self, _target: Option<&str>) -> Option<AntigravityVersionInfo> {
        None
    }

    /// Return cached Antigravity version info without running disk probes.
    fn cached_antigravity_version(&self, _target: Option<&str>) -> Option<AntigravityVersionInfo> {
        None
    }

    /// Detect the locally installed Grok CLI client version.
    fn detect_grok_client_version(&self) -> BoxFuture<'_, Option<String>> {
        Box::pin(async { None })
    }

    /// Switch a legacy standalone Antigravity account.
    fn switch_account_legacy_antigravity(
        &self,
        _account_id: String,
    ) -> BoxFuture<'_, Result<serde_json::Value, String>> {
        Box::pin(async {
            Err("legacy Antigravity switch hook is not registered".to_string())
        })
    }

    /// Sync the selected SSH server after an Antigravity account switch.
    fn sync_selected_ssh_after_antigravity_switch(
        &self,
        _account_json: serde_json::Value,
    ) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    /// Switch a Codex account through full command orchestration.
    fn switch_codex_account(
        &self,
        _account_id: String,
        _reason: Option<String>,
    ) -> BoxFuture<'_, Result<serde_json::Value, String>> {
        Box::pin(async {
            Err("codex account switch hook is not registered".to_string())
        })
    }

    /// Refresh a batch of Codex account quotas.
    fn refresh_codex_quotas_batch(
        &self,
        _account_ids: Vec<String>,
    ) -> BoxFuture<'_, Result<usize, String>> {
        Box::pin(async { Ok(0) })
    }

    /// Refresh metadata/quotas for freshly imported Codex accounts.
    fn refresh_imported_codex_accounts(
        &self,
        _accounts_json: Vec<serde_json::Value>,
    ) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    /// Reactivate the currently active Codex account if an import updated it.
    fn reactivate_imported_codex_current(
        &self,
        _accounts_json: Vec<serde_json::Value>,
    ) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    /// Compute the DeepSeek balance endpoint URL for a provider base URL.
    fn deepseek_balance_url(&self, _base_url: &str) -> Option<String> {
        None
    }

    /// Query a DeepSeek account balance snapshot.
    fn query_deepseek_balance(
        &self,
        _base_url: &str,
        _api_key: &str,
    ) -> BoxFuture<'_, Result<DeepSeekBalanceInfo, String>> {
        Box::pin(async {
            Err("DeepSeek balance hook is not registered".to_string())
        })
    }
}

#[derive(Debug, Default)]
pub struct NoopCoreHooks;

impl CoreHooks for NoopCoreHooks {}

static CORE_HOOKS: OnceLock<Arc<dyn CoreHooks>> = OnceLock::new();

pub fn init_core_hooks(hooks: Arc<dyn CoreHooks>) -> bool {
    CORE_HOOKS.set(hooks).is_ok()
}

pub fn core_hooks() -> Arc<dyn CoreHooks> {
    CORE_HOOKS
        .get()
        .cloned()
        .unwrap_or_else(|| Arc::new(NoopCoreHooks))
}

#[cfg(target_os = "macos")]
pub type AntigravityDesktopResumeFn = unsafe extern "C" fn(
    thread: *const std::ffi::c_char,
    title: *const std::ffi::c_char,
    message: *const std::ffi::c_char,
    prefer_retry: bool,
    context: *const std::ffi::c_void,
    eligible: extern "C" fn(*const std::ffi::c_void) -> bool,
) -> i32;

#[cfg(target_os = "macos")]
pub type CodexDesktopResumeFn = unsafe extern "C" fn(
    pid: i32,
    thread: *const std::ffi::c_char,
    prompt: *const std::ffi::c_char,
    previous_draft: *const std::ffi::c_char,
    context: *const std::ffi::c_void,
    still_eligible: extern "C" fn(*const std::ffi::c_void) -> bool,
) -> i32;

#[cfg(target_os = "macos")]
static ANTIGRAVITY_DESKTOP_RESUME_FN: OnceLock<AntigravityDesktopResumeFn> = OnceLock::new();
#[cfg(target_os = "macos")]
static CODEX_DESKTOP_RESUME_FN: OnceLock<CodexDesktopResumeFn> = OnceLock::new();

#[cfg(target_os = "macos")]
pub fn register_antigravity_desktop_resume_fn(f: AntigravityDesktopResumeFn) {
    let _ = ANTIGRAVITY_DESKTOP_RESUME_FN.set(f);
}

#[cfg(target_os = "macos")]
pub fn antigravity_desktop_resume_fn() -> Option<AntigravityDesktopResumeFn> {
    ANTIGRAVITY_DESKTOP_RESUME_FN.get().copied()
}

#[cfg(target_os = "macos")]
pub fn register_codex_desktop_resume_fn(f: CodexDesktopResumeFn) {
    let _ = CODEX_DESKTOP_RESUME_FN.set(f);
}

#[cfg(target_os = "macos")]
pub fn codex_desktop_resume_fn() -> Option<CodexDesktopResumeFn> {
    CODEX_DESKTOP_RESUME_FN.get().copied()
}
