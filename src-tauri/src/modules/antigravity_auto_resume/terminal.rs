use super::parse_iso_datetime_to_ts;
use regex::Regex;
use rusqlite::{Connection, OpenFlags};
use std::{path::Path, sync::OnceLock};

// Only ERROR_MESSAGE steps are terminal failures. Tool failures can be
// recovered by the planner and ordinary messages may quote old errors.
const ERROR_MESSAGE: i64 = 17;

pub(super) fn quota(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    [
        "quota",
        "resource_exhausted",
        "resourceexhausted",
        "rate limit",
        "rate_limit",
        "usage limit",
        "http 429",
        "code 429",
        "too many requests",
        "capacity",
    ]
    .iter()
    .any(|s| text.contains(s))
        || text.trim_start().starts_with("429")
}

pub(super) fn reset(text: &str, at: i64) -> Option<i64> {
    static ABS: OnceLock<Regex> = OnceLock::new();
    static REL: OnceLock<Regex> = OnceLock::new();
    let abs =
        ABS.get_or_init(|| Regex::new(r#"(?i)"quotaResetTimeStamp"\s*:\s*"([^"]+)""#).unwrap());
    if let Some(ts) = abs
        .captures(text)
        .and_then(|c| parse_iso_datetime_to_ts(&c[1]))
    {
        return Some(ts);
    }
    let rel = REL.get_or_init(|| {
        Regex::new(
            r"(?i)resets in\s+(?:(\d+)d\s*)?(?:(\d+)h\s*)?(?:(\d+)m\s*)?(?:(\d+)(?:\.\d+)?s)?",
        )
        .unwrap()
    });
    let c = rel.captures(text)?;
    let mut seconds = 0i64;
    for (i, scale) in [86400, 3600, 60, 1].into_iter().enumerate() {
        if let Some(n) = c.get(i + 1) {
            seconds = seconds.checked_add(n.as_str().parse::<i64>().ok()?.checked_mul(scale)?)?;
        }
    }
    (seconds > 0).then(|| at.checked_add(seconds))?
}

// Read only the public message (step.error_message.error.message).
// Never display the raw protobuf, which also contains HTTP diagnostics.
fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&b, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(b & 127) << shift;
        if b < 128 {
            return Some(value);
        }
    }
    None
}

fn field(mut bytes: &[u8], number: u64) -> Option<&[u8]> {
    while !bytes.is_empty() {
        let tag = varint(&mut bytes)?;
        match tag & 7 {
            0 => {
                varint(&mut bytes)?;
            }
            1 => bytes = bytes.get(8..)?,
            5 => bytes = bytes.get(4..)?,
            2 => {
                let len = usize::try_from(varint(&mut bytes)?).ok()?;
                let data = bytes.get(..len)?;
                if tag >> 3 == number {
                    return Some(data);
                }
                bytes = bytes.get(len..)?;
            }
            _ => return None,
        }
    }
    None
}

pub(super) struct Step {
    pub index: i64,
    pub model: Option<String>,
    pub error: Option<(String, bool, Option<i64>)>,
}

fn open(root: &Path, cid: &str) -> Option<Connection> {
    if Path::new(cid).file_name()?.to_str()? != cid {
        return None;
    }
    let path = root.join("conversations").join(format!("{cid}.db"));
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    // Respect live WAL updates. A closed WAL-mode database without sidecars
    // can also be read on a read-only volume using SQLite's immutable mode.
    let mut uri = url::Url::from_file_path(&path).ok()?;
    if !path.with_extension("db-wal").exists() {
        uri.set_query(Some("immutable=1"));
    }
    Connection::open_with_flags(uri.as_str(), flags).ok()
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn parent_idle(root: &Path, cid: &str) -> bool {
    let Ok(db) = Connection::open_with_flags(
        root.join("conversation_summaries.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) else {
        return false;
    };
    db.query_row(
        "SELECT status = 'CASCADE_RUN_STATUS_IDLE' AND COALESCE(killed, 0) = 0
         FROM conversation_summaries WHERE conversation_id = ?1",
        [cid],
        |row| row.get(0),
    )
    .unwrap_or(false)
}

pub(super) fn advanced(root: &Path, cid: &str, after: i64) -> bool {
    latest(root, cid, 0).is_some_and(|step| step.index > after && step.error.is_none())
}

pub(super) fn recorded(root: &Path, cid: &str, after: i64, prompt: &str) -> bool {
    let Some(db) = open(root, cid) else {
        return false;
    };
    // USER_INPUT is type 14. Compare the actual prompt, excluding metadata
    // and any quoted context attached to the turn.
    db.query_row(
        "SELECT step_payload FROM steps WHERE idx>?1 AND step_type=14 ORDER BY idx LIMIT 1",
        [after],
        |row| {
            let payload = row.get_ref(0)?.as_bytes().unwrap_or_default();
            Ok(field(payload, 19).and_then(|input| field(input, 2)) == Some(prompt.as_bytes()))
        },
    )
    .unwrap_or(false)
}

pub(super) fn latest(root: &Path, cid: &str, at: i64) -> Option<Step> {
    let db = open(root, cid)?;
    db.query_row(
        "SELECT idx,step_type,step_payload FROM steps ORDER BY idx DESC LIMIT 1",
        [],
        |row| {
            let index = row.get(0)?;
            let mut model = None;
            let error = if row.get::<_, i64>(1)? == ERROR_MESSAGE {
                let payload = row.get_ref(2)?.as_bytes().unwrap_or_default();
                let message = field(payload, 24)
                    .and_then(|b| field(b, 3))
                    .and_then(|b| field(b, 1))
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Antigravity reported a terminal error");
                let details = String::from_utf8_lossy(payload);
                static MODEL: OnceLock<Regex> = OnceLock::new();
                let pattern = MODEL
                    .get_or_init(|| Regex::new(r#""model"\s*:\s*"([A-Za-z0-9._-]+)""#).unwrap());
                model = pattern.captures(&details).map(|c| c[1].to_owned());
                let deadline = reset(&details, at);
                Some((
                    message.chars().take(250).collect(),
                    quota(&details),
                    deadline,
                ))
            } else {
                None
            };
            Ok(Step {
                index,
                model,
                error,
            })
        },
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::utils::protobuf::{encode_len_delim_field as bytes, encode_string_field as string};
    use std::fs;

    #[test]
    fn auto_resume_regression_terminal_database_and_reset() {
        let home = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let root = home.join(".gemini/antigravity");
        fs::create_dir_all(root.join("conversations")).unwrap();
        let db = rusqlite::Connection::open(root.join("conversation_summaries.db")).unwrap();
        db.execute_batch("CREATE TABLE conversation_summaries (conversation_id TEXT,title TEXT,preview TEXT,status TEXT,not_fully_idle INTEGER,killed INTEGER,last_modified_time TEXT,workspace_uris TEXT)").unwrap();
        let now = Utc::now();
        let at = now.format("%Y-%m-%d %H:%M:%S%.6f%:z").to_string();
        let deadline = now + chrono::Duration::seconds(1506);
        for id in [
            "quota",
            "network",
            "busy_quota",
            "busy_network",
            "busy_transcript",
            "unknown",
            "resolved",
            "running",
            "stopped",
            "newer_transcript",
            "quoted",
        ] {
            let status = if id == "running" {
                "CASCADE_RUN_STATUS_RUNNING"
            } else {
                "CASCADE_RUN_STATUS_IDLE"
            };
            let busy = id.starts_with("busy_")
                || matches!(id, "running" | "stopped" | "resolved" | "newer_transcript");
            db.execute(
                "INSERT INTO conversation_summaries VALUES (?,?,'',?,?,?,?,NULL)",
                rusqlite::params![id, id, status, busy, id == "stopped", at],
            )
            .unwrap();
            let logs = root.join("brain").join(id).join(".system_generated/logs");
            fs::create_dir_all(&logs).unwrap();
            let index = if id == "newer_transcript" { 350 } else { 348 };
            fs::write(logs.join("transcript.jsonl"),serde_json::json!({"step_index":index,"type":"GENERIC","status":"DONE","content":"Individual quota reached"}).to_string()).unwrap();
            if id == "busy_transcript" {
                fs::write(
                    logs.join("transcript.jsonl"),
                    r#"{"type":"ERROR_MESSAGE","content":"Connection timed out"}"#,
                )
                .unwrap();
                continue;
            }
            let steps =
                rusqlite::Connection::open(root.join(format!("conversations/{id}.db"))).unwrap();
            steps.execute_batch("CREATE TABLE steps(idx INTEGER PRIMARY KEY,step_type INTEGER,step_payload BLOB,status INTEGER DEFAULT 3)").unwrap();
            // Antigravity leaves the previous tool in progress (status 2)
            // when the parent records a terminal error (type 17, status 3).
            if busy {
                steps
                    .execute_batch("INSERT INTO steps VALUES (348,132,NULL,2)")
                    .unwrap();
            }
            let message = match id {
                "quota" | "busy_quota" => "Individual quota reached. Resets in 25m5s.",
                "network" | "busy_network" => "Connection timed out",
                _ => "Unrecognized provider failure",
            };
            let mut error = string(1, message);
            if matches!(id, "quota" | "busy_quota") {
                error.extend(string(
                    3,
                    &format!(
                        r#"{{"model":"gemini-4-carbon-medium","quotaResetTimeStamp":"{}"}}"#,
                        deadline.to_rfc3339()
                    ),
                ));
            }
            let mut payload = vec![8, 17, 32, 3];
            payload.extend(bytes(24, &bytes(3, &error)));
            steps
                .execute(
                    "INSERT INTO steps VALUES (349,?,?,3)",
                    rusqlite::params![if id == "quoted" { 132 } else { 17 }, payload],
                )
                .unwrap();
            if id == "resolved" {
                steps
                    .execute_batch("INSERT INTO steps VALUES (350,132,NULL,3)")
                    .unwrap();
            }
        }
        assert!(super::parent_idle(&root, "busy_quota"));
        assert!(!super::parent_idle(&root, "running"));
        assert!(!super::parent_idle(&root, "stopped"));
        assert!(!super::parent_idle(&root, "missing"));
        let local = detect_in_home(&home, None, now.timestamp(), &HashSet::new());
        let output = std::process::Command::new("python3")
            .args(["-c", PYTHON_REMOTE_PROBE])
            .env("ANTIGRAVITY_HOME", home.join(".gemini"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        let stdout = String::from_utf8(output.stdout).unwrap();
        let remote: Vec<InterruptedAntigravityTask> = serde_json::from_str(
            stdout
                .split("__ANTIGRAVITY_PROBE_JSON_START__")
                .nth(1)
                .unwrap()
                .lines()
                .nth(1)
                .unwrap(),
        )
        .unwrap();
        for tasks in [local, remote] {
            assert_eq!(tasks.len(), 5, "{tasks:?}");
            let busy = tasks.iter().find(|t| t.thread_id == "busy_quota").unwrap();
            assert_eq!(busy.status, "usage_limited");
            assert_eq!(busy.model.as_deref(), Some("gemini-4-carbon-medium"));
            assert_eq!(busy.reported_reset_at, Some(deadline.timestamp()));
            assert!(waiting_for_reset(busy, deadline.timestamp() - 1));
            assert!(!waiting_for_reset(busy, deadline.timestamp()));
            assert!(busy.background_agent_id.is_none());
            for id in ["network", "busy_network", "unknown"] {
                assert!(tasks
                    .iter()
                    .any(|t| t.thread_id == id && t.status == "blocked"));
            }
            let task = tasks.iter().find(|t| t.thread_id == "quota").unwrap();
            assert_eq!(task.status, "usage_limited");
            assert_eq!(
                task.error_message.as_deref(),
                Some("Individual quota reached. Resets in 25m5s.")
            );
            assert_eq!(task.reported_reset_at, Some(deadline.timestamp()));
            assert!(waiting_for_reset(task, deadline.timestamp() - 1));
            assert!(!waiting_for_reset(task, deadline.timestamp()));
            assert_eq!(
                super::reset(task.error_message.as_ref().unwrap(), now.timestamp()),
                Some(now.timestamp() + 1505)
            );
        }
        let steps = rusqlite::Connection::open(root.join("conversations/quota.db")).unwrap();
        assert!(!super::advanced(&root, "quota", 349));
        assert!(!super::advanced(&root, "quota", 348));
        assert!(super::advanced(&root, "resolved", 349));
        assert!(!super::recorded(&root, "quota", 349, "Continue"));
        steps
            .execute(
                "INSERT INTO steps VALUES (350,14,?,3)",
                [bytes(19, &string(2, "Continue"))],
            )
            .unwrap();
        assert!(super::recorded(&root, "quota", 349, "Continue"));
        assert!(!super::recorded(&root, "quota", 349, "Cont"));
        assert!(!super::recorded(&root, "quota", 350, "Continue"));
        assert!(
            !detect_in_home(&home, None, now.timestamp(), &HashSet::new())
                .iter()
                .any(|t| t.thread_id == "quota")
        );
        drop(steps);
        drop(db);
        fs::remove_dir_all(home).unwrap();
    }
}
