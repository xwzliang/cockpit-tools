//! A backend-owned grace period and durable user veto for local automatic switches.
use serde::{Deserialize, Serialize};
use std::sync::{LazyLock, Mutex};

const COUNTDOWN_SECONDS: i64 = 30;
static STATE: LazyLock<Mutex<Option<SwitchState>>> = LazyLock::new(|| Mutex::new(None));
static CANCELLED: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SwitchAccount {
    pub id: String,
    pub email: String,
    pub last_used: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PendingSwitch {
    pub id: String,
    pub account: SwitchAccount,
    pub target_id: String,
    pub target_email: String,
    pub reason: String,
    pub deadline: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SwitchState {
    #[serde(default)]
    pub pending: Option<PendingSwitch>,
    pub held_account: Option<SwitchAccount>,
}

impl SwitchState {
    fn persisted(&self) -> Result<String, String> {
        // Pending deadlines are only for this process; IPC still exposes them.
        serde_json::to_string(&Self {
            pending: None,
            held_account: self.held_account.clone(),
        })
        .map_err(|e| e.to_string())
    }

    fn reconcile(&mut self, current: Option<&SwitchAccount>) {
        // Refreshing/importing credentials can change last_used during verification.
        // A user's hold lasts until a different account is selected, not a token refresh.
        if self.held_account.as_ref().map(|a| &a.id) != current.map(|a| &a.id) {
            self.held_account = None;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|p| Some(&p.account) != current)
        {
            self.pending = None;
        }
    }

    fn authorize(&mut self, proposal: PendingSwitch, execute: bool, now: i64) -> bool {
        self.reconcile(Some(&proposal.account));
        if self.held_account.is_some() {
            return false;
        }
        let matches = self.pending.as_ref().is_some_and(|p| {
            p.account == proposal.account
                && p.target_id == proposal.target_id
                && p.reason == proposal.reason
        });
        if !matches {
            self.pending = Some(proposal);
            return false;
        }
        if execute && self.pending.as_ref().is_some_and(|p| now >= p.deadline) {
            self.pending = None;
            return true;
        }
        false
    }

    fn cancel(&mut self, id: &str) -> Result<(), String> {
        let pending = self
            .pending
            .as_ref()
            .filter(|p| p.id == id)
            .ok_or("This account switch is no longer pending")?;
        self.held_account = Some(pending.account.clone());
        self.pending = None;
        Ok(())
    }
}

fn with_state<T>(action: impl FnOnce(&mut SwitchState) -> Result<T, String>) -> Result<T, String> {
    let mut guard = STATE.lock().map_err(|e| e.to_string())?;
    let path = super::account::get_data_dir()?.join("antigravity_auto_switch_hold.json");
    if guard.is_none() {
        *guard = Some(match std::fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str(&raw).map_err(|e| e.to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => SwitchState::default(),
            Err(e) => return Err(e.to_string()),
        });
    }
    let state = guard.as_mut().unwrap();
    let previous_hold = state.held_account.clone();
    let result = action(state)?;
    if previous_hold != state.held_account {
        // Keep the in-memory veto even if persistence fails; report the failure to the UI.
        super::atomic_write::write_string_atomic(&path, &state.persisted()?)
            .map_err(|e| e.to_string())?;
    }
    Ok(result)
}

fn identity(account: &crate::models::Account) -> SwitchAccount {
    SwitchAccount {
        id: account.id.clone(),
        email: account.email.clone(),
        last_used: account.last_used,
    }
}

pub fn status() -> Result<SwitchState, String> {
    let snapshot = with_state(|state| Ok(state.clone()))?;
    if snapshot.pending.is_none() && snapshot.held_account.is_none() {
        return Ok(snapshot);
    }
    let current = super::account::get_current_account()?
        .as_ref()
        .map(identity);
    with_state(|state| {
        state.reconcile(current.as_ref());
        Ok(state.clone())
    })
}

pub fn account_selected(account: &crate::models::Account) -> Result<(), String> {
    with_state(|state| {
        state.reconcile(Some(&identity(account)));
        Ok(())
    })
}

pub fn cancel(id: &str) -> Result<SwitchState, String> {
    let result = with_state(|state| {
        state.cancel(id)?;
        Ok(state.clone())
    });
    CANCELLED.notify_one();
    result
}

pub fn resume(account_id: &str) -> Result<SwitchState, String> {
    with_state(|state| {
        if state
            .held_account
            .as_ref()
            .is_some_and(|a| a.id == account_id)
        {
            state.held_account = None;
        }
        Ok(state.clone())
    })
}

pub fn authorize(
    current: &crate::models::Account,
    target: &crate::models::Account,
    reason: &str,
    execute: bool,
) -> Result<bool, String> {
    let now = chrono::Utc::now().timestamp();
    with_state(|state| {
        Ok(state.authorize(
            PendingSwitch {
                id: uuid::Uuid::new_v4().to_string(),
                account: identity(current),
                target_id: target.id.clone(),
                target_email: target.email.clone(),
                reason: reason.into(),
                deadline: now + COUNTDOWN_SECONDS,
            },
            execute,
            now,
        ))
    })
}

pub async fn wait_for_countdown() -> Result<bool, String> {
    let Some(pending) = status()?.pending else {
        return Ok(false);
    };
    wait_for_decision(pending.deadline, &CANCELLED, || {
        Ok(status()?.pending.is_some_and(|p| p.id == pending.id))
    })
    .await
}

async fn wait_for_decision(
    deadline: i64,
    cancelled: &tokio::sync::Notify,
    mut still_pending: impl FnMut() -> Result<bool, String>,
) -> Result<bool, String> {
    loop {
        if !still_pending()? {
            return Ok(false);
        }
        let delay = (deadline - chrono::Utc::now().timestamp()).max(0) as u64;
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_secs(delay)) => {},
            _ = cancelled.notified() => {},
        }
        if !still_pending()? {
            return Ok(false);
        }
        if chrono::Utc::now().timestamp() >= deadline {
            return Ok(true);
        }
    }
}

pub fn clear_pending() -> Result<(), String> {
    with_state(|state| {
        state.pending = None;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn proposal() -> PendingSwitch {
        PendingSwitch {
            id: "request".into(),
            account: SwitchAccount {
                id: "current".into(),
                email: "current@example.com".into(),
                last_used: 10,
            },
            target_id: "replacement".into(),
            target_email: "replacement@example.com".into(),
            reason: "verification_required".into(),
            deadline: 130,
        }
    }

    #[test]
    fn countdown_waits_and_only_execution_claims_it() {
        let mut state = SwitchState::default();
        assert!(!state.authorize(proposal(), false, 100));
        assert!(!state.authorize(proposal(), true, 129));
        assert!(!state.authorize(proposal(), false, 130));
        assert!(state.authorize(proposal(), true, 130));
        assert!(state.pending.is_none());
    }

    #[test]
    fn cancel_survives_restart_and_blocks_all_reasons_for_current_login() {
        let mut state = SwitchState::default();
        state.authorize(proposal(), false, 100);
        state.cancel("request").unwrap();
        let mut restored: SwitchState = serde_json::from_str(&state.persisted().unwrap()).unwrap();
        assert!(!restored.authorize(proposal(), true, 200));
        let mut quota = proposal();
        quota.reason = "quota".into();
        assert!(!restored.authorize(quota, true, 200));
        assert!(restored.pending.is_none());
        restored.held_account = None;
        assert!(!restored.authorize(proposal(), true, 200)); // A fresh countdown is required.
        assert!(restored.pending.is_some());
    }

    #[test]
    fn stale_cancel_cannot_cancel_replacement_and_account_changes_clear_hold() {
        let mut state = SwitchState::default();
        state.authorize(proposal(), false, 100);
        assert!(state.cancel("old-request").is_err());
        state.cancel("request").unwrap();
        let mut changed = proposal();
        changed.account.last_used += 1;
        assert!(!state.authorize(changed.clone(), true, 200));
        assert!(state.held_account.is_some());
        assert!(state.pending.is_none());
        changed.account.id = "different-account".into();
        assert!(!state.authorize(changed, false, 100));
        assert!(state.held_account.is_none());
        assert!(state.pending.is_some());
        state.reconcile(None);
        assert!(state.pending.is_none());
    }

    #[test]
    fn changed_candidate_or_reason_requires_another_countdown() {
        let mut state = SwitchState::default();
        state.authorize(proposal(), false, 100);
        let mut changed = proposal();
        changed.target_id = "other".into();
        changed.deadline = 160;
        assert!(!state.authorize(changed.clone(), true, 130));
        assert!(!state.authorize(changed.clone(), true, 159));
        assert!(state.authorize(changed, true, 160));
    }

    #[test]
    fn ipc_exposes_countdown_but_restart_drops_pending() {
        let mut state = SwitchState::default();
        state.authorize(proposal(), false, 100);
        assert!(serde_json::to_value(&state).unwrap()["pending"]["deadline"].is_number());
        let restored: SwitchState = serde_json::from_str(&state.persisted().unwrap()).unwrap();
        assert!(restored.pending.is_none());
    }
    #[test]
    fn cancellation_at_deadline_wins_until_execution_claims_switch() {
        let mut state = SwitchState::default();
        state.authorize(proposal(), false, 100);
        state.cancel("request").unwrap();
        assert!(!state.authorize(proposal(), true, 130));
        state.held_account = None;
        state.authorize(proposal(), false, 100);
        assert!(state.authorize(proposal(), true, 130));
        assert!(state.cancel("request").is_err());
    }

    #[tokio::test]
    async fn cancellation_wakes_waiter_without_waiting_for_deadline() {
        let cancelled = tokio::sync::Notify::new();
        let pending = std::sync::atomic::AtomicBool::new(true);
        let wait = wait_for_decision(chrono::Utc::now().timestamp() + 30, &cancelled, || {
            Ok(pending.load(std::sync::atomic::Ordering::SeqCst))
        });
        let cancel = async {
            tokio::task::yield_now().await;
            pending.store(false, std::sync::atomic::Ordering::SeqCst);
            cancelled.notify_one();
        };
        let (result, _) = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            tokio::join!(wait, cancel)
        })
        .await
        .expect("cancellation should wake immediately");
        assert!(!result.unwrap());
    }

    #[tokio::test]
    async fn elapsed_deadline_only_allows_still_pending_switch() {
        let cancelled = tokio::sync::Notify::new();
        assert!(wait_for_decision(0, &cancelled, || Ok(true)).await.unwrap());
        assert!(!wait_for_decision(0, &cancelled, || Ok(false))
            .await
            .unwrap());
    }
}
