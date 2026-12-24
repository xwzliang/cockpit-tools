//! Reuse the user's existing desktop acknowledgment across account switches.
use serde_json::{Map, Value};
use std::path::Path;

const EMAIL_KEYS: &[(&str, &str)] = &[
    (
        "agy.onboarding.lastLoginUsername",
        "agy.onboarding.lastLoginIsGcpTos",
    ),
    (
        "jetski.onboarding.lastLoginUsername",
        "jetski.onboarding.lastLoginIsGcpTos",
    ),
];

fn reuse_acknowledgment(storage: &mut Map<String, Value>, email: &str) -> bool {
    // Preserve the terms type and every privacy preference. Only reuse an actual
    // acknowledgment; a fresh profile must still show its initial notice.
    if email.is_empty() {
        return false;
    }
    let mut updated = false;
    for &(email_key, terms_key) in EMAIL_KEYS {
        let accepted = matches!(storage.get(email_key), Some(Value::String(previous)) if !previous.is_empty())
            && matches!(storage.get(terms_key), Some(Value::String(terms)) if matches!(terms.as_str(), "true" | "false"));
        if accepted && storage.get(email_key).and_then(Value::as_str) != Some(email) {
            storage.insert(email_key.into(), Value::String(email.into()));
            updated = true;
        }
    }
    updated
}

/// Call after Antigravity exits, before replacing the account and relaunching.
pub fn prepare(profile: &Path, email: &str) -> Result<(), String> {
    let path = profile.join("app_storage.json");
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(format!("拒绝修改符号链接 app_storage.json: {}", path.display()));
        }
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.to_string()),
    }
    let mut storage: Map<String, Value> = serde_json::from_str(
        &std::fs::read_to_string(&path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if reuse_acknowledgment(&mut storage, email) {
        super::atomic_write::write_string_atomic(&path,
            &serde_json::to_string_pretty(&storage).map_err(|e| e.to_string())?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const EMAIL: &str = "jetski.onboarding.lastLoginUsername";
    const TERMS: &str = "jetski.onboarding.lastLoginIsGcpTos";
    const AGY_EMAIL: &str = "agy.onboarding.lastLoginUsername";
    const AGY_TERMS: &str = "agy.onboarding.lastLoginIsGcpTos";

    #[test]
    fn acknowledgment_reused_for_new_accounts_preserves_terms_and_privacy() {
        let mut storage = Map::new();
        storage.insert(EMAIL.into(), Value::String("a@example.test".into()));
        storage.insert(TERMS.into(), Value::String("false".into()));
        storage.insert("telemetryEnabled".into(), Value::Bool(false));
        storage.insert("unrelated".into(), serde_json::json!({"layout": [1, 2]}));
        let original = storage.clone();
        assert!(reuse_acknowledgment(&mut storage, "new@example.test"));
        assert_eq!(storage[EMAIL], "new@example.test");
        for (key, value) in original {
            if key != EMAIL { assert_eq!(storage[&key], value); }
        }
        assert!(reuse_acknowledgment(&mut storage, "another@example.test"));
        assert_eq!(storage[TERMS], "false");
    }

    #[test]
    fn acknowledgment_reused_for_agy_onboarding_keys() {
        let mut storage = Map::new();
        storage.insert(AGY_EMAIL.into(), Value::String("old@example.test".into()));
        storage.insert(AGY_TERMS.into(), Value::String("false".into()));
        storage.insert("telemetryEnabled".into(), Value::Bool(false));
        assert!(reuse_acknowledgment(&mut storage, "new@example.test"));
        assert_eq!(storage[AGY_EMAIL], "new@example.test");
        assert_eq!(storage[AGY_TERMS], "false");
        assert_eq!(storage["telemetryEnabled"], Value::Bool(false));
        assert!(!storage.contains_key(EMAIL));
        // Calling again with the same email is a no-op.
        assert!(!reuse_acknowledgment(&mut storage, "new@example.test"));
    }

    #[test]
    fn acknowledgment_does_not_invent_initial_acceptance() {
        let mut storage = Map::new();
        assert!(!reuse_acknowledgment(&mut storage, "a@example.test"));
        storage.insert(EMAIL.into(), Value::String("a@example.test".into()));
        assert!(!reuse_acknowledgment(&mut storage, "b@example.test"));
        storage.insert(TERMS.into(), Value::String("invalid".into()));
        assert!(!reuse_acknowledgment(&mut storage, "b@example.test"));
        assert_eq!(storage[EMAIL], "a@example.test");
    }
}
