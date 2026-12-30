// The desktop may use a private stdio app-server. Route through its normal
// chat composer only when its process actually holds this thread's writer.
use super::*;
use std::ffi::{c_char, c_void, CString};
use std::process::Command;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn cockpit_resume_codex_desktop(
        pid: i32,
        thread: *const c_char,
        prompt: *const c_char,
        previous_draft: *const c_char,
        context: *const c_void,
        still_eligible: extern "C" fn(*const c_void) -> bool,
    ) -> i32;
}

fn desktop_owner(lock: &Path) -> Option<i32> {
    let output = Command::new("/usr/sbin/lsof").args(["-nP", "-t"]).arg(lock).output().ok()?;
    for line in std::str::from_utf8(&output.stdout).ok()?.lines() {
        let mut pid = line.parse::<i32>().ok()?;
        for _ in 0..10 {
            if pid <= 1 { break; }
            let output = Command::new("/bin/ps")
                .args(["-p", &pid.to_string(), "-o", "ppid=,comm="]).output().ok()?;
            let row = std::str::from_utf8(&output.stdout).ok()?.trim();
            let (parent, executable) = row.split_once(char::is_whitespace)?;
            if ["ChatGPT", "Codex"].iter().any(|name|
                executable.trim().ends_with(&format!("/{name}.app/Contents/MacOS/{name}"))) {
                return Some(pid);
            }
            pid = parent.parse().ok()?;
        }
    }
    None
}

struct DesktopAttempt {
    history: rusqlite::Connection,
    task: InterruptedCodexTask,
    failed_turn: String,
    countdown_token: Option<u64>,
}

fn latest_turn(db: &rusqlite::Connection, thread: &str) -> rusqlite::Result<(String, String)> {
    db.query_row("SELECT turn_id, status FROM thread_turns WHERE thread_id = ?1
                  ORDER BY rollout_ordinal DESC LIMIT 1", [thread],
                 |row| Ok((row.get(0)?, row.get(1)?)))
}

extern "C" fn still_eligible(context: *const c_void) -> bool {
    // Swift invokes this synchronously on the same worker thread.
    let attempt = unsafe { &*context.cast::<DesktopAttempt>() };
    if let Some(token) = attempt.countdown_token {
        if !auto_restore_allowed(&attempt.task)
            || crate::modules::auto_restore_countdown::token("codex", &attempt.task.id) != Some(token) {
            return false;
        }
    }
    matches!(latest_turn(&attempt.history, &attempt.task.thread_id), Ok((turn, status))
        if turn == attempt.failed_turn && matches!(status.as_str(), "failed" | "interrupted"))
}

fn next_turn(attempt: &DesktopAttempt) -> Option<String> {
    attempt.history.query_row(
        "SELECT turn_id FROM thread_turns WHERE thread_id = ?1 AND rollout_ordinal > (
            SELECT rollout_ordinal FROM thread_turns WHERE thread_id = ?1 AND turn_id = ?2)
         ORDER BY rollout_ordinal LIMIT 1",
        rusqlite::params![attempt.task.thread_id, attempt.failed_turn], |row| row.get(0)
    ).ok()
}

fn recorded_prompt(db: &rusqlite::Connection, thread: &str, turn: &str, prompt: &str) -> bool {
    let stored: Option<String> = db.query_row(
        "SELECT json_extract(item_json, '$.content[0].text') FROM thread_items
         WHERE thread_id = ?1 AND turn_id = ?2 AND item_type = 'userMessage'
         ORDER BY rollout_ordinal LIMIT 1",
        [thread, turn], |row| row.get(0)
    ).ok();
    stored.is_some_and(|text| text == prompt || text.strip_suffix('\n') == Some(prompt))
}

fn codex_home() -> Option<std::path::PathBuf> {
    std::env::var_os("CODEX_HOME").map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|path| path.join(".codex")))
}

fn confirmation(thread: &str, turn: &str) -> String {
    format!("Resumed through the Codex desktop app: {thread}, turn={turn}")
}

// Older builds timed out 15 seconds after clicking Send. Project those
// attempts from the same thread's first user item once compaction finishes.
pub(super) fn reconcile_history(records: &mut [ResumedTaskRecord]) {
    let mut pending = records.iter_mut().filter(|r| r.source == "local" && !r.success &&
        r.trigger_type == "auto" && (r.message == UNCONFIRMED || r.message.starts_with(PENDING_TURN))).peekable();
    if pending.peek().is_none() { return; }
    let Some(home) = codex_home() else { return };
    let Ok(db) = rusqlite::Connection::open_with_flags(home.join("thread_history_1.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY) else { return };
    for record in pending {
        // For old records without a turn ID, only consider a turn which
        // started within that attempt's original acknowledgement window.
        let turn: Option<String> = match record.message.strip_prefix(PENDING_TURN) {
            Some(id) => Some(id.to_owned()),
            None => db.query_row(
                "SELECT turn_id FROM thread_turns WHERE thread_id = ?1
                 AND started_at BETWEEN ?2 AND ?3 ORDER BY rollout_ordinal LIMIT 1",
                rusqlite::params![record.thread_id, record.resumed_at - 16, record.resumed_at],
                |row| row.get(0)
            ).ok(),
        };
        if let Some(id) = turn {
            if recorded_prompt(&db, &record.thread_id, &id, default_recovery_prompt(record.is_goal)) {
                record.success = true;
                record.message = confirmation(&record.thread_id, &id);
            }
        }
    }
}

const PENDING_TURN: &str = "Waiting for Codex to record the recovery prompt in turn ";
const DRAFT_PENDING: &str = "Cockpit prepared the desktop recovery draft and is waiting for its Send button.";
const UNCONFIRMED: &str = "Waiting for confirmation of the recovery turn from the Codex desktop app.";

fn previous_auto_draft(attempt: &DesktopAttempt) -> Option<CString> {
    let started: i64 = attempt.history.query_row(
        "SELECT started_at FROM thread_turns WHERE thread_id = ?1 AND turn_id = ?2",
        rusqlite::params![attempt.task.thread_id, attempt.failed_turn], |row| row.get(0),
    ).ok()?;
    let since = if started > 100_000_000_000 { started / 1000 } else { started };
    let record = load_resumed_task_records().into_iter().find(|record|
        record.id == attempt.task.id && record.resumed_at >= since &&
        record.trigger_type == "auto" && !record.success && matches!(record.message.as_str(),
            UNCONFIRMED | DRAFT_PENDING | "The desktop composer did not offer to send the recovery message."))?;
    CString::new(default_recovery_prompt(record.is_goal)).ok()
}

pub(super) fn resume(task: InterruptedCodexTask, prompt: String, token: Option<u64>) -> Result<ResumeTaskResult, String> {
    let id = uuid::Uuid::parse_str(&task.thread_id).map_err(|_| "Invalid desktop thread ID")?;
    let home = codex_home().ok_or("Missing Codex home")?;
    let pid = desktop_owner(&home.join("thread-writer-locks").join(format!("{id}.lock")))
        .ok_or(RECOVERY_WRITER_BUSY)?;
    let db = rusqlite::Connection::open_with_flags(home.join("thread_history_1.sqlite"), OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| error.to_string())?;
    let (failed_turn, _) = latest_turn(&db, &task.thread_id).map_err(|error| error.to_string())?;
    let attempt = DesktopAttempt { task, history: db, failed_turn, countdown_token: token };
    let context = (&attempt as *const DesktopAttempt).cast();
    let thread = CString::new(id.to_string()).unwrap();
    let text = CString::new(prompt.as_str()).map_err(|_| "Invalid desktop recovery prompt")?;
    logger::log_info(&format!("[CodexAutoResume] Routing {id} to desktop writer (pid={pid})"));
    let prior_draft = previous_auto_draft(&attempt);
    let previous = prior_draft.as_ref().map_or(std::ptr::null(), |text| text.as_ptr());
    let outcome = unsafe {
        cockpit_resume_codex_desktop(pid, thread.as_ptr(), text.as_ptr(), previous, context, still_eligible)
    };
    match outcome {
        0 => {}
        1 => return Err(RECOVERY_WRITER_BUSY.into()),
        2 => return Err("Allow Cockpit Tools in System Settings > Privacy & Security > Accessibility to resume desktop-owned chats.".into()),
        3 => return Err("Automatic restore cancelled".into()),
        4 => return Err("Could not verify the selected desktop chat using Copy Chat Deep Link.".into()),
        5 => return Err("The desktop chat has a draft or its window changed. Cockpit preserved the draft.".into()),
        6 => return Err("The desktop editor could not accept the recovery text.".into()),
        8 => return Err(DRAFT_PENDING.into()),
        9 => return Err("Could not read the desktop chat composer via Accessibility.".into()),
        _ => return Err("The desktop did not acknowledge the Send action.".into()),
    }
    let start = Instant::now();
    let mut turn = None;
    loop {
        if turn.is_none() { turn = next_turn(&attempt); }
        if let Some(id) = &turn {
            if recorded_prompt(&attempt.history, &attempt.task.thread_id, id, &prompt) {
                return Ok(ResumeTaskResult { success: true, message: confirmation(&attempt.task.thread_id, id) });
            }
            if start.elapsed() >= Duration::from_secs(180) {
                return Err(format!("{PENDING_TURN}{id}"));
            }
        } else if start.elapsed() >= Duration::from_secs(15) {
            return Err(UNCONFIRMED.into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auto_resume_regression_desktop_requires_a_new_matching_turn() {
        let history = rusqlite::Connection::open_in_memory().unwrap();
        history.execute_batch("CREATE TABLE thread_turns(thread_id,turn_id,rollout_ordinal,status);
          CREATE TABLE thread_items(thread_id,turn_id,item_type,item_json,rollout_ordinal INTEGER DEFAULT 0);
          INSERT INTO thread_turns VALUES ('target','old',1,'failed'),('other','other-turn',3,'inProgress');
          INSERT INTO thread_items(thread_id,turn_id,item_type,item_json) VALUES ('target','old','userMessage','{\"content\":[{\"text\":\"Continue\"}]}'),
          ('other','other-turn','userMessage','{\"content\":[{\"text\":\"Continue\"}]}');").unwrap();
        let task = serde_json::from_value(serde_json::json!({"thread_id":"target","title":"test","status":"usage_limited"})).unwrap();
        let attempt = DesktopAttempt {history, task, failed_turn:"old".into(), countdown_token:None};
        let context = (&attempt as *const DesktopAttempt).cast();
        assert!(still_eligible(context));
        assert_eq!(next_turn(&attempt), None);
        attempt.history.execute_batch("INSERT INTO thread_turns VALUES ('target','new',2,'inProgress');
          INSERT INTO thread_items(thread_id,turn_id,item_type,item_json) VALUES ('target','new','userMessage','{\"content\":[{\"text\":\"Different\"}]}');").unwrap();
        assert!(!still_eligible(context));
        let turn = next_turn(&attempt).unwrap();
        assert!(!recorded_prompt(&attempt.history, "target", &turn, "Continue"));
        assert!(recorded_prompt(&attempt.history, "target", &turn, "Different"));
        attempt.history.execute("UPDATE thread_items SET item_json = ? WHERE turn_id = 'new'",
            [r#"{"content":[{"text":"Different\n"}]}"#]).unwrap();
        assert!(recorded_prompt(&attempt.history, "target", &turn, "Different"));
    }
}
