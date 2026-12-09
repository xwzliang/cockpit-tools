#[cfg(target_os = "macos")]
mod desktop;
mod terminal;
use crate::models::quota::{ModelQuota, QuotaData};
use crate::models::ssh_server::SshServer;
use crate::modules::{config, logger, ssh_server};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, Emitter};

static RESUMED_TASKS_CACHE: OnceLock<Mutex<HashMap<String, i64>>> = OnceLock::new();

fn resumed_tasks_cache() -> &'static Mutex<HashMap<String, i64>> {
    RESUMED_TASKS_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterruptedAntigravityTask {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub source: String, // "local" | "ssh"
    #[serde(default)]
    pub server_id: Option<String>,
    #[serde(default)]
    pub server_name: Option<String>,
    pub thread_id: String, // conversation_id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_agent_id: Option<String>,
    #[serde(default)]
    pub goal_id: Option<String>,
    #[serde(default)]
    pub is_goal: bool,
    pub title: String,
    #[serde(default)]
    pub objective: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    pub status: String, // "usage_limited" | "blocked"
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub resets_at: Option<i64>,
    #[serde(default)]
    pub reported_reset_at: Option<i64>,
    #[serde(default)]
    pub reset_window_minutes: Option<i64>,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub can_resume: bool,
    #[serde(default)]
    pub is_excluded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumeTaskResult {
    pub success: bool,
    pub message: String,
}

const RESUMED_TASKS_FILE: &str = "antigravity_auto_resumed_tasks.json";
const EXCLUDED_TASKS_FILE: &str = "antigravity_auto_resume_excluded_tasks.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumedTaskRecord {
    pub id: String,
    pub source: String,
    pub server_id: Option<String>,
    pub server_name: Option<String>,
    pub thread_id: String,
    pub goal_id: Option<String>,
    pub is_goal: bool,
    pub title: String,
    pub cwd: Option<String>,
    pub model: Option<String>,
    pub resumed_at: i64,
    pub trigger_type: String, // "auto" | "manual"
    pub success: bool,
    pub message: String,
}

fn resumed_tasks_file_path() -> Result<PathBuf, String> {
    Ok(crate::modules::account::get_data_dir()?.join(RESUMED_TASKS_FILE))
}

fn excluded_tasks_file_path() -> Result<PathBuf, String> {
    Ok(crate::modules::account::get_data_dir()?.join(EXCLUDED_TASKS_FILE))
}

pub fn load_excluded_task_ids() -> HashSet<String> {
    let path = match excluded_tasks_file_path() {
        Ok(p) => p,
        Err(_) => return HashSet::new(),
    };
    if !path.exists() {
        return HashSet::new();
    }
    match std::fs::read_to_string(&path) {
        Ok(content) => serde_json::from_str(&content).unwrap_or_default(),
        Err(_) => HashSet::new(),
    }
}

pub fn save_excluded_task_ids(ids: &HashSet<String>) -> Result<(), String> {
    let path = excluded_tasks_file_path()?;
    let content = serde_json::to_string_pretty(ids)
        .map_err(|e| format!("序列化排除任务失败: {}", e))?;
    crate::modules::atomic_write::write_string_atomic(&path, &content)
}

static EXCLUSION_WRITE_LOCK: Mutex<()> = Mutex::new(());

pub fn set_task_excluded(task_id: &str, excluded: bool) -> Result<(), String> {
    let _guard = EXCLUSION_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut ids = load_excluded_task_ids();
    if excluded {
        ids.insert(task_id.to_string());
    } else {
        ids.remove(task_id);
    }
    save_excluded_task_ids(&ids)?;
    // Invalidate even a rapid uncheck/recheck so it cannot reuse an old deadline.
    crate::modules::auto_restore_countdown::cancel("antigravity", task_id);
    Ok(())
}

const DISMISSED_TASKS_FILE: &str = "antigravity_auto_resume_dismissed_tasks.json";

fn dismissed_tasks_file_path() -> Result<PathBuf, String> {
    Ok(crate::modules::account::get_data_dir()?.join(DISMISSED_TASKS_FILE))
}

pub fn load_dismissed_task_ids() -> HashSet<String> {
    let path = match dismissed_tasks_file_path() {
        Ok(p) => p,
        Err(_) => return HashSet::new(),
    };
    if !path.exists() {
        return HashSet::new();
    }
    match std::fs::read_to_string(&path) {
        Ok(content) => serde_json::from_str(&content).unwrap_or_default(),
        Err(_) => HashSet::new(),
    }
}

pub fn save_dismissed_task_ids(ids: &HashSet<String>) -> Result<(), String> {
    let path = dismissed_tasks_file_path()?;
    let content = serde_json::to_string_pretty(ids)
        .map_err(|e| format!("序列化已忽略任务失败: {}", e))?;
    crate::modules::atomic_write::write_string_atomic(&path, &content)
}

pub fn delete_interrupted_task(task_id: &str) -> Result<(), String> {
    let mut ids = load_dismissed_task_ids();
    ids.insert(task_id.to_string());
    if let Some(pos) = task_id.rfind(':') {
        let raw_id = &task_id[pos + 1..];
        if !raw_id.is_empty() {
            ids.insert(raw_id.to_string());
        }
    }
    save_dismissed_task_ids(&ids)?;
    crate::modules::auto_restore_countdown::cancel("antigravity", task_id);
    Ok(())
}

pub fn load_resumed_task_records() -> Vec<ResumedTaskRecord> {
    let path = match resumed_tasks_file_path() {
        Ok(p) => p,
        Err(_) => return Vec::new(),
    };
    if !path.exists() {
        return Vec::new();
    }
    match std::fs::read_to_string(&path) {
        Ok(content) => serde_json::from_str(&content).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

pub fn record_resumed_task(record: ResumedTaskRecord) {
    let mut records = load_resumed_task_records();
    records.insert(0, record);
    if records.len() > 100 {
        records.truncate(100);
    }
    if let Ok(path) = resumed_tasks_file_path() {
        if let Ok(content) = serde_json::to_string_pretty(&records) {
            let _ = crate::modules::atomic_write::write_string_atomic(&path, &content);
        }
    }
}

pub fn clear_resumed_task_records() -> Result<(), String> {
    let path = resumed_tasks_file_path()?;
    if path.exists() {
        let _ = crate::modules::atomic_write::write_string_atomic(&path, "[]");
    }
    Ok(())
}

// Query every conversation, including untitled background agents. A parent may
// be IDLE while not_fully_idle indicates that one of its workers is still busy.
const PYTHON_RUNNING_PROBE: &str = r#"
import os, sqlite3, json
home = os.path.expanduser(os.environ.get('ANTIGRAVITY_HOME', '~/.gemini'))
running = False
for folder in ('antigravity', 'antigravity-cli', ''):
    path = os.path.join(home, folder, 'conversation_summaries.db')
    if not os.path.exists(path):
        continue
    from pathlib import Path
    with sqlite3.connect(Path(path).as_uri() + '?mode=ro', uri=True) as conn:
        running = running or conn.execute(
            "SELECT EXISTS(SELECT 1 FROM conversation_summaries WHERE COALESCE(killed, 0) = 0 AND (status = 'CASCADE_RUN_STATUS_RUNNING' OR COALESCE(not_fully_idle, 0) != 0))"
        ).fetchone()[0] != 0
print('__ANTIGRAVITY_RUNNING__' + json.dumps(bool(running)))
"#;

fn parse_running_probe(output: &str) -> Result<bool, String> {
    output.lines().find_map(|line| line.strip_prefix("__ANTIGRAVITY_RUNNING__"))
        .ok_or_else(|| "Antigravity activity probe returned no status".to_string())
        .and_then(|value| serde_json::from_str(value).map_err(|e| format!("Invalid Antigravity activity status: {e}")))
}

pub async fn has_running_tasks_before_switch() -> Result<bool, String> {
    let output = tokio::process::Command::new("python3")
        .args(["-c", PYTHON_RUNNING_PROBE])
        .output().await.map_err(|e| format!("Cannot check local Antigravity activity: {e}"))?;
    if !output.status.success() {
        return Err("Local Antigravity activity query failed; account switch deferred".to_string());
    }
    if parse_running_probe(&String::from_utf8_lossy(&output.stdout))? {
        return Ok(true);
    }
    let servers = ssh_server::list_servers()?;
    if let Some(server) = servers.servers.iter().find(|server|
        Some(&server.id) == servers.selected_antigravity_server_id.as_ref()
            && server.sync_on_antigravity_switch
    ) {
        let output = ssh_server::run_ssh(server, 15, &["python3", "-"], Some(
            ssh_server::remote_python_with_home(PYTHON_RUNNING_PROBE, "ANTIGRAVITY_HOME", &server.antigravity_home)
        )).await?;
        return parse_running_probe(&output);
    }
    Ok(false)
}

const PYTHON_REMOTE_PROBE: &str = r#"
import os, sys, glob, json, sqlite3, time, tempfile, shutil, re
from pathlib import Path

def parse_iso_time(s):
    if not s: return 0
    try:
        from datetime import datetime
        dt = datetime.fromisoformat(str(s).replace('Z', '+00:00'))
        return int(dt.timestamp())
    except:
        return 0

def message_field(data, number):
    pos = 0
    def varint():
        nonlocal pos
        value = 0
        for shift in range(0, 64, 7):
            b = data[pos]
            pos += 1
            value |= (b & 127) << shift
            if b < 128: return value
        raise ValueError()
    while pos < len(data):
        tag = varint()
        wire = tag & 7
        if wire == 0: varint()
        elif wire == 1: pos += 8
        elif wire == 5: pos += 4
        elif wire == 2:
            size = varint()
            if pos + size > len(data): break
            if tag >> 3 == number: return data[pos:pos+size]
            pos += size
        else: break
    return b''

def latest_step(root, cid, last):
    # Keep raw HTTP diagnostics on the host. Return only the public message
    # and reset metadata from a terminal ERROR_MESSAGE (protobuf type 17).
    path = Path(root, 'conversations', cid + '.db')
    if Path(cid).name != cid or not path.is_file(): return last
    try:
        mode = '?mode=ro' if Path(str(path)+'-wal').exists() else '?immutable=1'
        db = sqlite3.connect(path.resolve().as_uri()+mode, uri=True)
        try:
            row = db.execute('SELECT idx,step_type,step_payload FROM steps ORDER BY idx DESC LIMIT 1').fetchone()
        finally:
            db.close()
        if not row: return last
        idx, kind, payload = row
        previous = (last or {}).get('step_index', -1)
        if idx < previous: return last
        if kind != 17: return last if idx == previous else None
        payload = payload or b''
        try:
            message = message_field(message_field(message_field(payload, 24), 3), 1).decode()
        except (IndexError, ValueError):
            message = ''
        details = payload.decode(errors='replace')
        match = re.search(r'"quotaResetTimeStamp"\s*:\s*"([^"]+)"', details, re.I)
        model = re.search(r'"model"\s*:\s*"([A-Za-z0-9._-]+)"', details)
        return dict(type='ERROR_MESSAGE', database_error=True, failed_model=model[1] if model else None, content=message[:250] or 'Antigravity reported a terminal error',
                    quota=is_quota(details), reset=parse_iso_time(match[1]) if match else None)
    except (OSError, sqlite3.Error, TypeError):
        return last

def is_quota(text):
    return text.lstrip().startswith('429') or any(k in text.lower() for k in ['quota', 'resource_exhausted', 'resourceexhausted', 'rate limit', 'rate_limit', 'usage limit', 'http 429', 'code 429', 'too many requests', 'capacity'])

def unfinished_background_turn(steps):
    # DONE describes one step, not the whole agent turn. Tool results and
    # ephemeral snapshots still require a subsequent planner response.
    pending = False
    for step in steps:
        kind = step.get('type')
        if kind == 'USER_INPUT' or step.get('source') == 'USER':
            pending = False
        elif kind == 'PLANNER_RESPONSE':
            if step.get('tool_calls'):
                pending = True
            elif str(step.get('content') or '').strip():
                pending = False
    return pending

def restart_interrupted_background(row, parent, steps, switch_at, now):
    updated = parse_iso_time(row.get('last_modified_time'))
    if not switch_at or not (0 <= now - switch_at <= 7 * 86400):
        return False
    if not (switch_at - 120 <= updated <= switch_at + 120) or now - updated < 20:
        return False
    # Never revive an explicitly stopped agent or one still marked running.
    if row.get('killed') or row.get('not_fully_idle') or row.get('status') != 'CASCADE_RUN_STATUS_IDLE':
        return False
    if not parent or parent.get('killed') or parent.get('not_fully_idle') or parent.get('status') != 'CASCADE_RUN_STATUS_IDLE':
        return False
    # A newer parent turn may have handled the failure or finished the task.
    if parse_iso_time(parent.get('last_modified_time')) > updated:
        return False
    event_at = parse_iso_time(steps[-1].get('created_at')) if steps else 0
    if not (switch_at - 120 <= event_at <= switch_at + 120):
        return False
    return unfinished_background_turn(steps)

def check_task():
    home = os.path.expanduser(os.environ.get('ANTIGRAVITY_HOME', '~/.gemini'))
    results = []
    db_candidates = [
        os.path.join(home, 'antigravity-cli', 'conversation_summaries.db'),
        os.path.join(home, 'antigravity', 'conversation_summaries.db'),
        os.path.join(home, 'conversation_summaries.db')
    ]
    seen_ids = set()

    for db_path in db_candidates:
        if not os.path.exists(db_path):
            continue
        root_dir = os.path.dirname(db_path)
        try:
            # SQLite may need writable WAL sidecars even for a read-only query.
            # Use a private snapshot so SSH never modifies the application's DB.
            snapshot = tempfile.TemporaryDirectory(prefix='cockpit-ag-index-')
            snapshot_path = os.path.join(snapshot.name, 'index.db')
            shutil.copy2(db_path, snapshot_path)
            if os.path.exists(db_path + '-wal'):
                shutil.copy2(db_path + '-wal', snapshot_path + '-wal')
            conn = sqlite3.connect(snapshot_path)
            conn.row_factory = sqlite3.Row
            rows = [dict(r) for r in conn.execute(
                'SELECT * FROM conversation_summaries ORDER BY last_modified_time DESC')]
            by_id = {r['conversation_id']: r for r in rows}
            latest_children = {}
            for row in rows:
                parent_id = row.get('parent_conversation_id')
                if parent_id:
                    latest_children.setdefault(parent_id, row['conversation_id'])
            switch_at = int(os.environ.get('ANTIGRAVITY_SWITCH_AT', '0'))
            for r in rows:
                cid = r['conversation_id']
                title, preview = r.get('title'), r.get('preview')
                c_status, not_fully_idle, killed = r.get('status'), r.get('not_fully_idle'), r.get('killed')
                last_mod_str, ws_uris = r.get('last_modified_time'), r.get('workspace_uris')
                # Ignore old cached transcript errors from previous installations.
                if not cid or cid in seen_ids or parse_iso_time(last_mod_str) < int(time.time()) - 7 * 86400:
                    continue
                
                transcript_path = os.path.join(root_dir, 'brain', cid, '.system_generated', 'logs', 'transcript.jsonl')
                last_step = None
                steps = []
                if os.path.exists(transcript_path):
                    try:
                        with open(transcript_path, 'r', encoding='utf-8', errors='ignore') as f:
                            steps = [json.loads(l) for l in f if l.strip()]
                            if steps:
                                last_step = steps[-1]
                    except:
                        pass
                
                last_step = latest_step(root_dir, cid, last_step)
                is_interrupted = False
                error_message = None
                is_quota_limited = False

                if last_step:
                    st = last_step.get('status')
                    err = last_step.get('error') or ''
                    content = str(last_step.get('content', ''))
                    
                    if st == 'ERROR' or err or last_step.get('type') == 'ERROR_MESSAGE' or (last_step.get('type') == 'SYSTEM_MESSAGE' and is_quota(content)):
                        is_interrupted = True
                        error_message = err or content[:250]
                        combined = (str(err) + ' ' + content).lower()
                        if last_step.get('quota') or is_quota(combined):
                            is_quota_limited = True
                
                if not is_interrupted and (not_fully_idle or c_status == 'CASCADE_RUN_STATUS_RUNNING') and killed:
                    is_interrupted = True
                    error_message = 'Task was cancelled or interrupted during execution'
                
                parent_id = r.get('parent_conversation_id')
                parent = by_id.get(parent_id)
                restart_interrupted = (
                    latest_children.get(parent_id) == cid
                    and restart_interrupted_background(r, parent, steps, switch_at, int(time.time()))
                )
                if restart_interrupted:
                    error_message = 'Background agent ' + cid + ' stopped mid-turn during account restart'
                    # Resume the owning conversation so it can inspect/recover its worker.
                    cid = parent_id
                    title, preview, ws_uris = parent.get('title'), parent.get('preview'), parent.get('workspace_uris')
                # ERROR_MESSAGE can be DONE even when the API request failed.
                # While RUNNING these are retries, and killed means an explicit stop.
                error_interrupted = (
                    is_interrupted and not killed
                    and c_status == 'CASCADE_RUN_STATUS_IDLE'
                    # The parent can fail while a worker keeps the aggregate busy.
                    # Only the latest saved error can override that ambiguity.
                    and (not not_fully_idle or bool(last_step and last_step.get('database_error')))
                )
                legacy_quota = (is_quota_limited and not last_step.get('database_error')
                                and not not_fully_idle and c_status == 'CASCADE_RUN_STATUS_IDLE')
                if legacy_quota or error_interrupted or restart_interrupted:
                    if cid in seen_ids:
                        continue
                    seen_ids.add(cid)
                    
                    cwd = None
                    if ws_uris:
                        try:
                            uris = json.loads(ws_uris)
                            if isinstance(uris, list) and uris:
                                cwd = uris[0].replace('file://', '')
                        except:
                            cwd = ws_uris.replace('file://', '')

                    display_title = title if (title and title.strip()) else (preview[:50] if preview else cid)
                    
                    results.append({
                        'id': f'ssh:{cid}',
                        'source': 'ssh',
                        'thread_id': cid,
                        'background_agent_id': r['conversation_id'] if restart_interrupted else None,
                        'is_goal': False,
                        'title': display_title,
                        'objective': preview,
                        'cwd': cwd,
                        'model': None if restart_interrupted else (last_step or {}).get('failed_model'),
                        'status': 'usage_limited' if is_quota_limited and not restart_interrupted else 'blocked',
                        'error_message': error_message,
                        'resets_at': None,
                        'reported_reset_at': None if restart_interrupted else (last_step or {}).get('reset'),
                        'reset_window_minutes': None,
                        'updated_at': parse_iso_time(last_mod_str),
                        'can_resume': False
                    })
            conn.close()
            snapshot.cleanup()
        except Exception as error:
            print('Antigravity index probe failed: ' + str(error), file=sys.stderr)
            raise

    print('__ANTIGRAVITY_PROBE_JSON_START__')
    print(json.dumps(results))
    print('__ANTIGRAVITY_PROBE_JSON_END__')

if __name__ == '__main__':
    check_task()
"#;

fn parse_iso_datetime_to_ts(iso: &str) -> Option<i64> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(iso) {
        return Some(dt.timestamp());
    }
    DateTime::parse_from_str(iso, "%Y-%m-%d %H:%M:%S%.f%:z").ok().map(|dt| dt.timestamp())
}

fn waiting_for_reset(task: &InterruptedAntigravityTask, now: i64) -> bool {
    task.reported_reset_at.is_some_and(|reset| reset > now)
}

// Only narrow the check when the response identifies the exact model or
// contains both of its shared windows. Unknown models retain the account guard.
fn recovery_limits<'a>(quota: &'a QuotaData, model: Option<&str>) -> Vec<&'a ModelQuota> {
    let all = || quota.models.iter().collect();
    let Some(name) = model else { return all() };
    let (short, weekly) = if name.starts_with("gemini-") {
        (["gemini-5h", "gemini:5h"], ["gemini-weekly", "gemini:weekly"])
    } else if name.starts_with("claude-") {
        (["3p-5h", "claude:5h"], ["3p-weekly", "claude:weekly"])
    } else {
        return all();
    };
    let has = |ids: &[&str]| quota.models.iter().any(|m| ids.contains(&m.name.as_str()));
    if !has(&[name]) && !(has(&short) && has(&weekly)) {
        return all();
    }
    quota.models.iter().filter(|m| m.name == name || short.contains(&m.name.as_str())
        || weekly.contains(&m.name.as_str())).collect()
}

fn current_quota() -> Option<QuotaData> {
    crate::modules::account::get_current_account().ok().flatten()?.quota
}

fn apply_quota(task: &mut InterruptedAntigravityTask, quota: Option<&QuotaData>) {
    let now = Utc::now().timestamp();
    if waiting_for_reset(task, now) {
        task.resets_at = task.reported_reset_at;
        task.can_resume = false;
        return;
    }
    task.resets_at = quota.and_then(|q| recovery_limits(q, task.model.as_deref()).into_iter()
        .filter(|m| m.percentage <= 0)
        .filter_map(|m| parse_iso_datetime_to_ts(&m.reset_time))
        .filter(|ts| *ts > now).max());
    task.can_resume = task.resets_at.is_none() && !quota.is_some_and(|q| q.is_forbidden);
}

pub fn detect_local_tasks() -> Vec<InterruptedAntigravityTask> {
    let Some(home) = dirs::home_dir() else { return Vec::new() };

    let quota = current_quota();
    let now_ts = Utc::now().timestamp();
    let excluded_ids = load_excluded_task_ids();

    detect_in_home(&home, quota.as_ref(), now_ts, &excluded_ids)
}

fn detect_in_home(home: &std::path::Path, quota: Option<&QuotaData>,
                  now_ts: i64, excluded_ids: &HashSet<String>) -> Vec<InterruptedAntigravityTask> {
    let mut tasks = Vec::new();
    let db_paths = vec![
        home.join(".gemini").join("antigravity").join("conversation_summaries.db"),
        home.join(".gemini").join("antigravity-cli").join("conversation_summaries.db"),
    ];

    let mut seen_ids = HashSet::new();

    for db_path in db_paths {
        if !db_path.exists() {
            continue;
        }
        let root_dir = match db_path.parent() {
            Some(p) => p,
            None => continue,
        };

        let conn = match rusqlite::Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) {
            Ok(c) => c,
            Err(_) => continue,
        };

        let query = "SELECT conversation_id, title, preview, status, not_fully_idle, killed, last_modified_time, workspace_uris FROM conversation_summaries ORDER BY last_modified_time DESC LIMIT 50";
        let mut stmt = match conn.prepare(query) {
            Ok(s) => s,
            Err(_) => continue,
        };

        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        });

        let Ok(mapped) = rows else { continue };

        for item in mapped.flatten() {
            let (cid, title_opt, preview_opt, status_opt, not_fully_idle, killed, last_mod_str, ws_uris) = item;
            if cid.trim().is_empty() || seen_ids.contains(&cid) {
                continue;
            }

            let Some(updated_at) = last_mod_str.as_deref().and_then(parse_iso_datetime_to_ts) else { continue };
            if updated_at < now_ts - 7 * 86400 || status_opt.as_deref() != Some("CASCADE_RUN_STATUS_IDLE")
                || killed == Some(1) { continue; }

            let transcript_path = root_dir.join("brain").join(&cid).join(".system_generated/logs/transcript.jsonl");
            let last = std::fs::read_to_string(transcript_path).ok().and_then(|text| {
                serde_json::from_str::<serde_json::Value>(text.lines().rev().find(|s| !s.trim().is_empty())?).ok()
            });
            let index = last.as_ref().and_then(|v| v["step_index"].as_i64());
            let db_step = terminal::latest(root_dir, &cid, updated_at);
            let model = db_step.as_ref().filter(|step| index.is_none_or(|i| step.index >= i))
                .and_then(|step| step.model.clone());
            // A newer successful step supersedes any older failure in either source.
            let failure = match db_step {
                Some(step) if index.is_none_or(|i| step.index > i) => step.error,
                Some(step) if index == Some(step.index) && step.error.is_some() => step.error,
                // An idle parent can have a terminal error while an earlier tool
                // or child is running. Only trust the saved terminal step in that
                // case. A terminal verification error also makes switching necessary
                // when the transcript is available before the conversation database.
                _ if not_fully_idle.unwrap_or_default() != 0
                    && !last.as_ref().is_some_and(|step|
                        (step["type"] == "ERROR_MESSAGE" || step["status"] == "ERROR")
                        && is_verification_required(&format!("{} {}",
                            step["error"].as_str().unwrap_or_default(),
                            step["content"].as_str().unwrap_or_default()))
                    ) => None,
                _ => last.and_then(|v| {
                    let err = v["error"].as_str().unwrap_or_default();
                    let content = v["content"].as_str().unwrap_or_default();
                    let combined = format!("{err} {content}");
                    let quota = terminal::quota(&combined);
                    if v["status"] != "ERROR" && err.is_empty() && v["type"] != "ERROR_MESSAGE"
                        && !(v["type"] == "SYSTEM_MESSAGE" && quota) { return None; }
                    let message = if err.is_empty() { content } else { err };
                    let at = v["created_at"].as_str().and_then(parse_iso_datetime_to_ts).unwrap_or(updated_at);
                    Some((message.chars().take(250).collect(), quota, terminal::reset(&combined, at)))
                }),
            };
            if let Some((message, is_quota_limited, reported_reset_at)) = failure {
                seen_ids.insert(cid.clone());

                let mut cwd = None;
                if let Some(ref ws) = ws_uris {
                    if let Ok(arr) = serde_json::from_str::<Vec<String>>(ws) {
                        if let Some(first) = arr.first() {
                            cwd = Some(first.replace("file://", ""));
                        }
                    } else {
                        cwd = Some(ws.replace("file://", ""));
                    }
                }

                let title = title_opt
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| preview_opt.as_ref().filter(|p| !p.trim().is_empty()).cloned())
                    .unwrap_or_else(|| cid.clone());

                let task_id = format!("local:{}", cid);
                let is_excluded = excluded_ids.contains(&task_id);

                let mut task = InterruptedAntigravityTask {
                    id: task_id,
                    source: "local".to_string(),
                    server_id: None,
                    server_name: None,
                    thread_id: cid,
                    background_agent_id: None,
                    goal_id: None,
                    is_goal: false,
                    title,
                    objective: preview_opt,
                    cwd,
                    model,
                    status: if is_quota_limited { "usage_limited" } else { "blocked" }.to_string(),
                    error_message: Some(message),
                    reported_reset_at,
                    resets_at: None,
                    reset_window_minutes: None,
                    updated_at,
                    can_resume: false,
                    is_excluded,
                };
                apply_quota(&mut task, quota);
                tasks.push(task);
            }
        }
    }

    tasks
}

pub async fn detect_remote_tasks(server: &SshServer) -> Result<Vec<InterruptedAntigravityTask>, String> {
    let switch_at = server.last_antigravity_sync.as_ref()
        .filter(|sync| sync.verified)
        .map(|sync| sync.synced_at)
        .unwrap_or(0);
    let script = format!(
        "import os\nos.environ['ANTIGRAVITY_SWITCH_AT'] = '{}'\n{}",
        switch_at, PYTHON_REMOTE_PROBE,
    );
    let output = ssh_server::run_ssh(
        server,
        15,
        &["python3", "-"],
        Some(ssh_server::remote_python_with_home(&script, "ANTIGRAVITY_HOME", &server.antigravity_home)),
    )
    .await?;

    let start_tag = "__ANTIGRAVITY_PROBE_JSON_START__";
    let end_tag = "__ANTIGRAVITY_PROBE_JSON_END__";

    let (Some(s_idx), Some(e_idx)) = (output.find(start_tag), output.find(end_tag)) else {
        return Ok(Vec::new());
    };

    let json_str = output[s_idx + start_tag.len()..e_idx].trim();
    let mut tasks: Vec<InterruptedAntigravityTask> = serde_json::from_str(json_str)
        .map_err(|e| format!("解析 SSH 服务器【{}】Antigravity 任务返回失败: {}", server.name, e))?;

    let excluded_ids = load_excluded_task_ids();
    let quota = current_quota();

    for task in &mut tasks {
        if task.reported_reset_at.is_none() {
            task.reported_reset_at = terminal::reset(task.error_message.as_deref().unwrap_or_default(), task.updated_at);
        }
        task.id = format!("ssh:{}:{}", server.id, task.thread_id);
        task.server_id = Some(server.id.clone());
        task.server_name = Some(server.name.clone());
        task.is_excluded = excluded_ids.contains(&task.id);
        if task.status == "usage_limited" || task.status == "blocked" {
            apply_quota(task, quota.as_ref());
        }
    }

    Ok(tasks)
}

pub async fn detect_all_interrupted_tasks() -> Vec<InterruptedAntigravityTask> {
    let cfg = config::get_user_config();
    let local_tasks = detect_local_tasks();

    if !cfg.antigravity_auto_resume_sync_ssh {
        return local_tasks;
    }

    let servers = match ssh_server::list_servers() {
        Ok(list) => list.servers,
        Err(_) => return local_tasks,
    };

    let mut all_tasks = local_tasks;
    let mut handles = Vec::new();

    for server in servers {
        handles.push(tokio::spawn(async move {
            match detect_remote_tasks(&server).await {
                Ok(remote) => remote,
                Err(err) => {
                    logger::log_warn(&format!(
                        "[AntigravityAutoResume] 检测 SSH 服务器【{}】任务失败: {}",
                        server.name, err
                    ));
                    Vec::new()
                }
            }
        }));
    }

    for h in handles {
        if let Ok(res) = h.await {
            all_tasks.extend(res);
        }
    }

    let quota = current_quota();
    let excluded_ids = load_excluded_task_ids();
    let dismissed_ids = load_dismissed_task_ids();

    all_tasks.retain(|t| !dismissed_ids.contains(&t.id) && !dismissed_ids.contains(&t.thread_id));

    for task in &mut all_tasks {
        apply_quota(task, quota.as_ref());
        task.is_excluded = excluded_ids.contains(&task.id) || excluded_ids.contains(&task.thread_id);
    }

    all_tasks
}

/// 查找本地正在监听的 language_server 端口 (HTTP)
fn find_local_ls_port() -> Option<u16> {
    let output = std::process::Command::new("lsof")
        .args(&["-iTCP", "-sTCP:LISTEN", "-n", "-P"])
        .output()
        .ok()?;

    let text = String::from_utf8_lossy(&output.stdout);
    let mut candidate_ports = Vec::new();

    for line in text.lines() {
        if line.contains("language_") || line.contains("language_server") {
            // Find port, e.g. 127.0.0.1:63744
            if let Some(idx) = line.find("127.0.0.1:") {
                let rest = &line[idx + 10..];
                if let Some(port_str) = rest.split_whitespace().next() {
                    if let Ok(p) = port_str.parse::<u16>() {
                        candidate_ports.push(p);
                    }
                }
            }
        }
    }

    let agentapi_bin = dirs::home_dir()?.join(".gemini").join("antigravity").join("bin").join("agentapi");
    if !agentapi_bin.exists() {
        return candidate_ports.first().copied();
    }

    // Test ports to find the one responding with valid metadata
    for port in candidate_ports {
        let mut cmd = std::process::Command::new(&agentapi_bin);
        cmd.arg("get-conversation-metadata");
        cmd.arg("00000000-0000-0000-0000-000000000000"); // dummy or check exit
        cmd.env("ANTIGRAVITY_LS_ADDRESS", format!("localhost:{}", port));
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Ok(out) = cmd.output() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = format!("{} {}", stdout, stderr);
            let is_conn_err = combined.contains("connection error")
                || combined.contains("connection reset")
                || combined.contains("read: connection reset by peer")
                || combined.contains("error reading server preface")
                || combined.contains("Unavailable")
                || combined.contains("ANTIGRAVITY_LS_ADDRESS is not set");
            if !is_conn_err && (combined.contains("trajectory not found") || combined.contains("conversationMetadata") || combined.contains("error ID:")) {
                return Some(port);
            }
        }
    }

    None
}

async fn resume_local_task(task: &InterruptedAntigravityTask, prompt: &str, _token: Option<u64>) -> Result<ResumeTaskResult, String> {
    let thread_id = task.thread_id.as_str();
    let home = dirs::home_dir().ok_or_else(|| "无法获取用户主目录".to_string())?;
    let agentapi_bin = home.join(".gemini").join("antigravity").join("bin").join("agentapi");

    // 1. Try agentapi with discovered language_server port
    if agentapi_bin.exists() {
        if let Some(port) = find_local_ls_port() {
            logger::log_info(&format!(
                "[AntigravityAutoResume] 找到本地 language_server 端口: {}, 正在向会话 {} 发送恢复消息",
                port, thread_id
            ));
            let mut cmd = std::process::Command::new(&agentapi_bin);
            cmd.arg("send-message");
            cmd.arg(thread_id);
            cmd.arg(prompt);
            cmd.env("ANTIGRAVITY_LS_ADDRESS", format!("localhost:{}", port));
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

            if let Ok(output) = cmd.output() {
                if output.status.success() {
                    return Ok(ResumeTaskResult {
                        success: true,
                        message: format!("已成功通过 Antigravity API 向会话 {} 触发恢复执行", thread_id),
                    });
                } else {
                    let err = String::from_utf8_lossy(&output.stderr);
                    logger::log_warn(&format!("[AntigravityAutoResume] agentapi 执行失败: {}", err));
                }
            }
        }
    }

    // Desktop and CLI have separate conversation stores. Starting agy cannot
    // confirm delivery to a desktop-owned conversation.
    #[cfg(target_os = "macos")]
    {
        let root = home.join(".gemini/antigravity");
        if terminal::latest(&root, thread_id, task.updated_at).is_some_and(|step| step.error.is_some()) {
            let task = task.clone();
            let prompt = prompt.to_owned();
            return tokio::task::spawn_blocking(move || desktop::resume(root, &task, &prompt, _token))
                .await.map_err(|e| e.to_string())?;
        }
    }

    // 2. Try agy CLI if installed on local machine
    let mut agy_bin = home.join(".local").join("bin").join("agy");
    if !agy_bin.exists() {
        for candidate in ["/usr/local/bin/agy", "/opt/homebrew/bin/agy", "/usr/bin/agy"] {
            let p = PathBuf::from(candidate);
            if p.exists() {
                agy_bin = p;
                break;
            }
        }
    }

    if agy_bin.exists() {
        logger::log_info(&format!(
            "[AntigravityAutoResume] 通过本地 agy CLI 触发恢复会话: {}",
            thread_id
        ));
        let child = std::process::Command::new(&agy_bin)
            .args(&["--conversation", thread_id, "--dangerously-skip-permissions", "--print", prompt])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();

        if let Ok(_) = child {
            return Ok(ResumeTaskResult {
                success: true,
                message: format!("已在后台启动 agy CLI 会话恢复: {}", thread_id),
            });
        }
    }

    // 3. Fallback: activate / open Antigravity application window
    #[cfg(target_os = "macos")]
    {
        let url = format!("antigravity://cascade?id={}", thread_id);
        let _ = std::process::Command::new("open").arg(&url).spawn();
        let _ = std::process::Command::new("open").arg("-a").arg("Antigravity").spawn();

        return Err(format!("已唤醒 Antigravity 窗口并定位到会话，但未能通过 API 自动注入继续指令，请在会话中手动继续: {}", thread_id));
    }

    #[cfg(not(target_os = "macos"))]
    Err(format!("未找到可用的 Antigravity 恢复入口，请确保 Antigravity IDE 或 agy 运行中"))
}

const PYTHON_REMOTE_RESUME: &str = r#"
import os, sys, json, base64, shutil, subprocess, time, shlex
from pathlib import Path
args = json.loads(base64.b64decode(sys.argv[1]))
home = Path(os.environ.get('ANTIGRAVITY_HOME', str(Path.home() / '.gemini'))).expanduser()
cid, prompt = args['thread_id'], args['prompt']
def resume():
    agentapis = [home / folder / 'bin/agentapi' for folder in ('antigravity', 'antigravity-cli')]
    agentapi = next((str(p) for p in agentapis if p.is_file() and os.access(p, os.X_OK)), None)
    if agentapi:
        deadline = time.monotonic() + 90
        last_error = "desktop API is not ready"
        while time.monotonic() < deadline:
            ports = []
            csrf_by_pid = {}
            try:
                processes = subprocess.run(['ps', '-axww', '-o', 'pid=,command='], capture_output=True, text=True, errors='replace', timeout=5)
                for line in processes.stdout.splitlines():
                    if 'language_server' not in line: continue
                    try: command = shlex.split(line)
                    except ValueError: continue
                    for i, arg in enumerate(command):
                        if arg == '--csrf_token' and i + 1 < len(command):
                            csrf_by_pid[command[0]] = command[i + 1]
                        elif arg.startswith('--csrf_token='):
                            csrf_by_pid[command[0]] = arg.split('=', 1)[1]
                out = subprocess.run([shutil.which('lsof') or '/usr/sbin/lsof', '-iTCP', '-sTCP:LISTEN', '-n', '-P'], capture_output=True, text=True, errors='replace', timeout=5)
                for line in out.stdout.splitlines():
                    if 'language_' in line or 'language_server' in line:
                        for word in line.split():
                            if word.startswith('127.0.0.1:'):
                                columns = line.split()
                                ports.append((word.rsplit(':', 1)[1], csrf_by_pid.get(columns[1])))
            except Exception as error: last_error = type(error).__name__
            for port, csrf in dict.fromkeys(ports):
                if not port.isdigit(): continue
                env = dict(os.environ, ANTIGRAVITY_LS_ADDRESS='localhost:' + port)
                if csrf: env['ANTIGRAVITY_CSRF_TOKEN'] = csrf
                try:
                    probe = subprocess.run([agentapi, 'get-conversation-metadata', cid], env=env, capture_output=True, text=True, errors='replace', timeout=5)
                except subprocess.TimeoutExpired:
                    last_error = 'desktop API metadata probe timed out'
                    continue
                if probe.returncode:
                    last_error = "desktop API metadata probe failed"
                    continue
                out = subprocess.run([agentapi, 'send-message', cid, prompt], env=env, capture_output=True, text=True, timeout=10)
                if out.returncode:
                    return {'success': False, 'message': out.stderr.strip() or 'Antigravity API rejected recovery'}
                return {'success': True, 'message': 'Restored through running Antigravity API'}
            time.sleep(2)
        return {'success': False, 'message': 'Antigravity desktop API was not ready within 90 seconds: ' + last_error}
    candidates = [shutil.which('agy'), str(Path.home() / '.local/bin/agy'),
        '/opt/homebrew/bin/agy', '/usr/local/bin/agy',
        '/Applications/Antigravity.app/Contents/Resources/app/bin/agy']
    agy = next((p for p in candidates if p and os.path.isfile(p) and os.access(p, os.X_OK)), None)
    if not agy:
        return {'success': False, 'message': 'No executable agy or running Antigravity API found'}
    home.mkdir(parents=True, exist_ok=True)
    # Keep diagnostics instead of reporting success for an immediately failed process.
    log = home / ('auto_resume_' + ''.join(c for c in cid if c.isalnum() or c in '-_') + '.log')
    with log.open('a') as output:
        child = subprocess.Popen([agy, '--conversation', cid, '--dangerously-skip-permissions', '--print', prompt],
            stdin=subprocess.DEVNULL, stdout=output, stderr=output, start_new_session=True)
    time.sleep(1)
    code = child.poll()
    if code is not None and code != 0:
        return {'success': False, 'message': 'agy exited with code ' + str(code) + '; see ' + str(log)}
    return {'success': True, 'message': 'Started Antigravity recovery; log: ' + str(log)}
try:
    result = resume()
except Exception as error:
    result = {'success': False, 'message': str(error)}
print('__ANTIGRAVITY_RESUME_RESULT__' + json.dumps(result))
"#;

async fn resume_remote_task(
    server: &SshServer,
    thread_id: &str,
    prompt: &str,
) -> Result<ResumeTaskResult, String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let encoded = STANDARD.encode(serde_json::json!({"thread_id": thread_id, "prompt": prompt}).to_string());
    let script = ssh_server::remote_python_with_home(PYTHON_REMOTE_RESUME, "ANTIGRAVITY_HOME", &server.antigravity_home);
    let output = ssh_server::run_ssh(server, 120, &["python3", "-", &encoded], Some(script)).await?;
    let json = output.lines().find_map(|line| line.strip_prefix("__ANTIGRAVITY_RESUME_RESULT__"))
        .ok_or_else(|| format!("Antigravity recovery did not return a result on {}", server.name))?;
    let result: ResumeTaskResult = serde_json::from_str(json).map_err(|err| err.to_string())?;
    if result.success { Ok(result) } else { Err(result.message) }
}

const DEFAULT_RECOVERY_PROMPT: &str = "Continue where you left off and finish the task.";
const RECOVERY_QUOTA_EXHAUSTED: &str = "Antigravity recovery quota exhausted";

fn validate_fresh_recovery_quota(
    quota: &crate::models::quota::QuotaData,
    has_fetch_error: bool,
    model: Option<&str>,
) -> Result<(), String> {
    // A passed reset time is not evidence of usable quota; only the fresh
    // percentages can authorize a recovery launch.
    if quota.is_forbidden || recovery_limits(quota, model).iter().any(|m| m.percentage <= 0) {
        return Err(RECOVERY_QUOTA_EXHAUSTED.to_string());
    }
    if has_fetch_error || quota.quota_summary_stale || quota.models.is_empty() {
        return Err("Cannot confirm fresh Antigravity quota; recovery deferred".to_string());
    }
    Ok(())
}

async fn confirm_current_recovery_quota(model: Option<&str>) -> Result<(), String> {
    let mut account = crate::modules::account::get_current_account()?
        .ok_or_else(|| "No current Antigravity account; recovery deferred".to_string())?;
    if account.disabled {
        return Err("Antigravity account is disabled; switch accounts before recovery".into());
    }
    let quota = crate::modules::account::fetch_quota_with_fresh_token(&mut account, true)
        .await
        .map_err(|error| format!("Antigravity quota refresh failed; recovery deferred: {error}"))?;
    // Persist exhaustion as well as availability so automatic switching evaluates
    // the response we just fetched, rather than the old cached percentages.
    crate::modules::account::update_account_quota(&account.id, quota.clone())?;
    if crate::modules::account::get_current_account_id()?.as_deref() != Some(account.id.as_str()) {
        return Err("Antigravity account changed during quota refresh; recovery deferred".to_string());
    }
    crate::modules::websocket::broadcast_data_changed("quota_refreshed");
    validate_fresh_recovery_quota(&quota, account.quota_error.is_some(), model)
}

fn auto_restore_allowed(task: &InterruptedAntigravityTask) -> bool {
    let cfg = config::get_user_config();
    if !cfg.antigravity_auto_resume_interrupted_tasks_enabled
        || (task.source != "local" && !cfg.antigravity_auto_resume_sync_ssh) { return false; }
    let excluded = load_excluded_task_ids();
    let dismissed = load_dismissed_task_ids();
    !excluded.contains(&task.id) && !excluded.contains(&task.thread_id)
        && !dismissed.contains(&task.id) && !dismissed.contains(&task.thread_id)
}

pub async fn resume_task(
    task: &InterruptedAntigravityTask,
    custom_prompt: Option<String>,
    trigger_type: &str,
) -> Result<ResumeTaskResult, String> {
    if waiting_for_reset(task, Utc::now().timestamp()) {
        return Err("Antigravity quota has not reset yet".into());
    }
    if trigger_type != "auto" {
        crate::modules::auto_restore_countdown::cancel("antigravity", &task.id);
    }
    let countdown_token = crate::modules::auto_restore_countdown::token("antigravity", &task.id);
    confirm_current_recovery_quota(task.model.as_deref()).await?;
    if trigger_type == "auto" && (!auto_restore_allowed(task)
        || countdown_token.is_none()
        || crate::modules::auto_restore_countdown::token("antigravity", &task.id) != countdown_token) {
        return Err("Automatic restore cancelled".to_string());
    }
    let prompt = custom_prompt.unwrap_or_else(|| {
        if let Some(agent_id) = &task.background_agent_id {
            format!(
                "An account restart interrupted background agent {agent_id} mid-turn. Inspect its latest progress and current state, then resume or replace it to finish the remaining work. Preserve completed work and verify the results of prior actions before retrying them. If the task is already finished, do not repeat it."
            )
        } else {
            DEFAULT_RECOVERY_PROMPT.to_string()
        }
    });

    let res = if task.source == "local" {
        resume_local_task(task, &prompt, countdown_token.filter(|_| trigger_type == "auto")).await
    } else if task.source == "ssh" {
        let server_id = task
            .server_id
            .as_deref()
            .ok_or_else(|| "SSH 任务缺少 server_id".to_string())?;

        let servers = ssh_server::list_servers()
            .map_err(|e| format!("加载 SSH 服务器列表失败: {}", e))?
            .servers;

        let server = servers
            .iter()
            .find(|s| s.id == server_id)
            .ok_or_else(|| format!("未找到目标 SSH 服务器: {}", server_id))?;

        let current = crate::modules::account::get_current_account()?
            .ok_or_else(|| "No current Antigravity account".to_string())?;
        let bundle = ssh_server::build_antigravity_projection_bundle(&current)?;
        let synced = server.last_antigravity_sync.as_ref().map(|status|
            status.verified && status.account_id == current.id && status.bundle_hash == bundle.bundle_hash
        ).unwrap_or(false);
        if !synced {
            let sync = ssh_server::sync_current_antigravity_account_to_server(Some(server_id.to_string())).await?;
            if !sync.verified {
                return Err(sync.error.unwrap_or_else(|| "Remote Antigravity auth sync failed".to_string()));
            }
        }
        if trigger_type == "auto" && (!auto_restore_allowed(task)
            || crate::modules::auto_restore_countdown::token("antigravity", &task.id) != countdown_token) {
            return Err("Automatic restore cancelled".to_string());
        }
        resume_remote_task(server, &task.thread_id, &prompt).await
    } else {
        Err(format!("未知任务来源: {}", task.source))
    };

    let record = ResumedTaskRecord {
        id: task.id.clone(),
        source: task.source.clone(),
        server_id: task.server_id.clone(),
        server_name: task.server_name.clone(),
        thread_id: task.thread_id.clone(),
        goal_id: task.goal_id.clone(),
        is_goal: task.is_goal,
        title: task.title.clone(),
        cwd: task.cwd.clone(),
        model: task.model.clone(),
        resumed_at: Utc::now().timestamp(),
        trigger_type: trigger_type.to_string(),
        success: res.is_ok(),
        message: match &res {
            Ok(r) => r.message.clone(),
            Err(e) => e.clone(),
        },
    };

    record_resumed_task(record);
    res
}

fn is_verification_required(message: &str) -> bool {
    message.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty()).collect::<Vec<_>>().windows(2)
        .any(|words| words == ["verification", "required"])
}

fn verification_failure_belongs_to_current(
    task: &InterruptedAntigravityTask, last_used: i64, now: i64,
) -> bool {
    // Historical errors must not disable the replacement account. SSH accounts
    // can have independent policies and cannot be attributed to the local login.
    task.source == "local" && task.updated_at > last_used && task.updated_at <= now
        && task.error_message.as_deref().is_some_and(is_verification_required)
}

/// Persist the requirement so candidates and recovery both exclude this login.
pub fn detect_current_verification_requirement() -> Result<bool, String> {
    let Some(current) = crate::modules::account::get_current_account()? else { return Ok(false) };
    let now = Utc::now().timestamp();
    if !detect_local_tasks().iter().any(|task|
        verification_failure_belongs_to_current(task, current.last_used, now)
    ) { return Ok(false); }
    // Recheck the task even after marking the account: the user may have
    // completed verification and continued it before the next scheduler tick.
    if current.disabled && current.disabled_reason.as_deref() == Some("verification_required") {
        return Ok(true);
    }
    if crate::modules::account::get_current_account_id()?.as_deref() != Some(current.id.as_str()) {
        return Ok(false);
    }
    let mut account = crate::modules::account::load_account(&current.id)?;
    account.disabled = true;
    account.disabled_reason = Some("verification_required".into());
    account.disabled_at = Some(now);
    crate::modules::account::save_account(&account)?;
    crate::modules::websocket::broadcast_data_changed("verification_required");
    Ok(true)
}

pub async fn check_and_auto_resume(app: &AppHandle) {
    match detect_current_verification_requirement() {
        Ok(true) => {
            if let Err(error) = crate::modules::account::run_auto_switch_if_needed().await {
                logger::log_warn(&format!("[AntigravityAutoResume] Verification account switch failed: {error}"));
            }
            return;
        }
        Err(error) => logger::log_warn(&format!("[AntigravityAutoResume] Verification detection failed: {error}")),
        Ok(false) => {},
    }
    if resume_available_interrupted_tasks(app).await {
        // Only the periodic scheduler may initiate switching. Keeping this out
        // of the shared restore loop breaks the switch -> spawned restore ->
        // switch future cycle, rather than hiding it with a Send workaround.
        logger::log_info("[AntigravityAutoResume] Fresh quota is exhausted; switching account before recovery");
        match crate::modules::account::run_auto_switch_if_needed().await {
            Ok(Some(_)) => {},
            Ok(None) => logger::log_info("[AntigravityAutoResume] No eligible automatic switch; recovery deferred"),
            Err(error) => logger::log_warn(&format!("[AntigravityAutoResume] Account switch failed; recovery deferred: {error}")),
        }
    }
}

// Returns true when fresh quota is exhausted. This restore-only future must
// never initiate account switching: switch completion spawns this same loop.
async fn resume_available_interrupted_tasks(app: &AppHandle) -> bool {
    let cfg = config::get_user_config();
    if !cfg.antigravity_auto_resume_interrupted_tasks_enabled {
        return false;
    }

    let tasks = detect_all_interrupted_tasks().await;

    for task in tasks {
        if task.is_excluded || waiting_for_reset(&task, Utc::now().timestamp()) {
            continue;
        }

        // Do not advertise a countdown for tasks still in their retry cooldown.
        if resumed_tasks_cache().lock().unwrap_or_else(|e| e.into_inner())
            .get(&task.id).is_some_and(|last| Utc::now().timestamp() - last < 1800) {
            continue;
        }
        let Some(countdown) = crate::modules::auto_restore_countdown::wait(
            "antigravity", &task.id, &task.title, || auto_restore_allowed(&task),
        ).await else { continue; };
        // Re-detect after the minute: completed or newly active tasks must not restart.
        let still_interrupted = detect_all_interrupted_tasks().await.into_iter()
            .any(|current| current.id == task.id && current.updated_at == task.updated_at
                && !current.is_excluded && !waiting_for_reset(&current, Utc::now().timestamp()));
        if !countdown.valid() || !auto_restore_allowed(&task) || !still_interrupted { continue; }
        let now_ts = Utc::now().timestamp();
        // Deduplication check: avoid triggering repeatedly within 30 minutes
        let should_trigger = {
            let mut cache = resumed_tasks_cache().lock().unwrap_or_else(|e| e.into_inner());
            match cache.get(&task.id) {
                Some(&last_trigger) if now_ts - last_trigger < 1800 => false,
                _ => {
                    cache.insert(task.id.clone(), now_ts);
                    true
                }
            }
        };

        if !should_trigger {
            continue;
        }

        logger::log_info(&format!(
            "[AntigravityAutoResume] 检测到任务恢复条件满足，正在自动恢复任务: id={}, title={}",
            task.id, task.title
        ));

        let res = resume_task(&task, None, "auto").await;
        match res {
            Ok(result) => {
                logger::log_info(&format!(
                    "[AntigravityAutoResume] 自动恢复成功: {} - {}",
                    task.id, result.message
                ));

                let title = "Antigravity 任务已自动恢复";
                let display_title = if task.title.chars().count() > 50 {
                    format!("{}...", task.title.chars().take(47).collect::<String>())
                } else {
                    task.title.clone()
                };
                let body = format!("已自动恢复执行：{}", display_title);

                #[cfg(target_os = "macos")]
                {
                    let bundle_identifier = app.config().identifier.clone();
                    let mut notification = mac_notification_sys::Notification::new();
                    notification.title(title).message(&body);
                    let _ = mac_notification_sys::set_application(&bundle_identifier);
                    let _ = notification.send();
                }

                #[cfg(not(target_os = "macos"))]
                {
                    use tauri_plugin_notification::NotificationExt;
                    let _ = app
                        .notification()
                        .builder()
                        .title(title)
                        .body(&body)
                        .show();
                }

                let _ = app.emit("antigravity://task-auto-resumed", &task);
            }
            Err(err) => {
                if err == "Automatic restore cancelled" {
                    resumed_tasks_cache().lock().unwrap_or_else(|e| e.into_inner()).remove(&task.id);
                    continue;
                }
                if err == RECOVERY_QUOTA_EXHAUSTED {
                    // Do not consume the recovery cooldown before switching;
                    // the switch callback needs to recover this same task.
                    resumed_tasks_cache().lock().unwrap_or_else(|e| e.into_inner()).remove(&task.id);
                    return true;
                }
                logger::log_warn(&format!(
                    "[AntigravityAutoResume] 自动恢复任务失败: {} - {}",
                    task.id, err
                ));
                let mut cache = resumed_tasks_cache().lock().unwrap_or_else(|e| e.into_inner());
                cache.insert(task.id.clone(), now_ts - 1800 + 60);
            }
        }
    }
    false
}

pub async fn resume_checked_tasks_on_account_switch(app: &AppHandle) {
    // Account-switch callbacks must use the same cancellable grace period and
    // deduplication as periodic restoration, never bypass it with an immediate launch.
    if resume_available_interrupted_tasks(app).await {
        logger::log_info("[AntigravityAutoResume] Quota exhausted after account switch; waiting for the next scheduler pass");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_error_is_attributed_only_to_current_local_login() {
        let mut task: InterruptedAntigravityTask = serde_json::from_value(serde_json::json!({
            "source": "local", "thread_id": "test", "title": "test", "status": "blocked",
            "updated_at": 110, "error_message": "Error Verification Required"
        })).unwrap();
        assert!(verification_failure_belongs_to_current(&task, 100, 120));
        assert!(!verification_failure_belongs_to_current(&task, 110, 120));
        assert!(!verification_failure_belongs_to_current(&task, 115, 120));
        assert!(!verification_failure_belongs_to_current(&task, 100, 109));
        task.source = "ssh".into();
        assert!(!verification_failure_belongs_to_current(&task, 100, 120));
        assert!(is_verification_required("VERIFICATION_REQUIRED"));
        assert!(is_verification_required("Error: Verification Required."));
        assert!(!is_verification_required("verification succeeded"));
        assert!(!is_verification_required("Individual quota reached"));
    }

    #[test]
    fn auto_resume_regression_switch_waits_for_running_workers() {
        let root = std::env::temp_dir().join(format!("cockpit-ag-running-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("antigravity")).unwrap();
        let db = rusqlite::Connection::open(root.join("antigravity/conversation_summaries.db")).unwrap();
        db.execute_batch("CREATE TABLE conversation_summaries (status TEXT, not_fully_idle INTEGER, killed INTEGER)").unwrap();
        for (status, busy, killed, expected) in [
            ("CASCADE_RUN_STATUS_RUNNING", 0, 0, true),
            ("CASCADE_RUN_STATUS_IDLE", 1, 0, true),
            ("CASCADE_RUN_STATUS_IDLE", 0, 0, false),
            ("CASCADE_RUN_STATUS_RUNNING", 1, 1, false),
        ] {
            db.execute("DELETE FROM conversation_summaries", []).unwrap();
            db.execute("INSERT INTO conversation_summaries VALUES (?, ?, ?)", rusqlite::params![status, busy, killed]).unwrap();
            let output = std::process::Command::new("python3").args(["-c", PYTHON_RUNNING_PROBE])
                .env("ANTIGRAVITY_HOME", &root).output().unwrap();
            assert!(output.status.success());
            assert_eq!(parse_running_probe(&String::from_utf8_lossy(&output.stdout)).unwrap(), expected);
        }
        assert!(parse_running_probe("").is_err());
        assert!(parse_running_probe("__ANTIGRAVITY_RUNNING__invalid").is_err());
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn auto_resume_regression_fresh_quota_rejects_exhaustion_even_after_reset() {
        let mut quota = crate::models::quota::QuotaData::new();
        quota.add_model("model".to_string(), None, 0, "2020-01-01T00:00:00Z".to_string());
        assert_eq!(validate_fresh_recovery_quota(&quota, false, None).unwrap_err(), RECOVERY_QUOTA_EXHAUSTED);
        quota.models[0].percentage = 80;
        assert!(validate_fresh_recovery_quota(&quota, false, None).is_ok());
        quota.is_forbidden = true;
        assert_eq!(validate_fresh_recovery_quota(&quota, false, None).unwrap_err(), RECOVERY_QUOTA_EXHAUSTED);
    }

    #[test]
    fn auto_resume_regression_fresh_quota_requires_successful_complete_response() {
        let mut quota = crate::models::quota::QuotaData::new();
        assert!(validate_fresh_recovery_quota(&quota, false, None).is_err());
        quota.add_model("model".to_string(), None, 100, String::new());
        assert!(validate_fresh_recovery_quota(&quota, true, None).is_err());
        quota.quota_summary_stale = true;
        assert!(validate_fresh_recovery_quota(&quota, false, None).is_err());
        quota.quota_summary_stale = false;
        assert!(validate_fresh_recovery_quota(&quota, false, None).is_ok());
    }

    #[test]
    fn auto_resume_regression_fresh_quota_blocks_partially_exhausted_account() {
        let mut quota = crate::models::quota::QuotaData::new();
        quota.add_model("available".to_string(), None, 100, String::new());
        quota.add_model("exhausted".to_string(), None, 0, String::new());
        assert_eq!(validate_fresh_recovery_quota(&quota, false, None).unwrap_err(), RECOVERY_QUOTA_EXHAUSTED);
    }

    #[test]
    fn auto_resume_regression_recovery_checks_failed_model_and_shared_windows() {
        let mut quota = QuotaData::new();
        let future = (Utc::now() + chrono::Duration::hours(4)).to_rfc3339();
        quota.add_model("3p-5h".into(), None, 0, future.clone());
        quota.add_model("gemini-5h".into(), None, 100, future.clone());
        let model = Some("gemini-4-carbon-medium");
        assert!(validate_fresh_recovery_quota(&quota, false, model).is_err());
        quota.add_model("gemini:weekly".into(), None, 49, future.clone());
        assert!(validate_fresh_recovery_quota(&quota, false, model).is_ok());
        assert!(validate_fresh_recovery_quota(&quota, false, None).is_err());
        assert!(validate_fresh_recovery_quota(&quota, true, model).is_err());
        let mut task: InterruptedAntigravityTask = serde_json::from_value(serde_json::json!({
            "thread_id":"parent", "title":"test", "status":"usage_limited", "model":model
        })).unwrap();
        apply_quota(&mut task, Some(&quota));
        assert!(task.can_resume && task.resets_at.is_none());
        quota.models[2].percentage = 0;
        apply_quota(&mut task, Some(&quota));
        assert!(!task.can_resume && task.resets_at.is_some());
        assert!(validate_fresh_recovery_quota(&quota, false, model).is_err());
        quota.models[2].percentage = 49;
        quota.add_model(model.unwrap().into(), None, 0, future);
        assert!(validate_fresh_recovery_quota(&quota, false, model).is_err());
    }

    #[test]
    fn auto_resume_regression_remote_probe_ignores_stale_quota_errors() {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!("cockpit-ag-probe-{}", uuid::Uuid::new_v4()));
        let db_home = root.join("antigravity");
        std::fs::create_dir_all(&db_home).unwrap();
        let db = rusqlite::Connection::open(db_home.join("conversation_summaries.db")).unwrap();
        db.execute_batch("CREATE TABLE conversation_summaries (conversation_id TEXT,title TEXT,preview TEXT,status TEXT,not_fully_idle INTEGER,killed INTEGER,last_modified_time TEXT,workspace_uris TEXT)").unwrap();
        for (id, age) in [("stale", 20), ("current", 0), ("system", 0)] {
            let timestamp = (Utc::now() - chrono::Duration::days(age)).to_rfc3339();
            db.execute("INSERT INTO conversation_summaries VALUES (?, ?, '', 'CASCADE_RUN_STATUS_IDLE', 0, 1, ?, NULL)", rusqlite::params![id, id, timestamp]).unwrap();
            let logs = db_home.join("brain").join(id).join(".system_generated/logs");
            std::fs::create_dir_all(&logs).unwrap();
            std::fs::write(logs.join("transcript.jsonl"), if id == "system" { r#"{"status":"DONE","type":"SYSTEM_MESSAGE","content":"Subagent stopped: RESOURCE_EXHAUSTED (code 429)"}"# } else { r#"{"status":"ERROR","error":"RESOURCE_EXHAUSTED 429"}"# }).unwrap();
        }
        let mut child = std::process::Command::new("python3").arg("-").env("ANTIGRAVITY_HOME", &root)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(PYTHON_REMOTE_PROBE.as_bytes()).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let text = String::from_utf8_lossy(&output.stdout);
        let json = text.split("__ANTIGRAVITY_PROBE_JSON_START__").nth(1).unwrap().split("__ANTIGRAVITY_PROBE_JSON_END__").next().unwrap();
        let tasks: Vec<InterruptedAntigravityTask> = serde_json::from_str(json.trim()).unwrap();
        assert_eq!(tasks.len(), 2);
        assert!(tasks.iter().any(|t| t.thread_id == "current"));
        assert!(tasks.iter().any(|t| t.thread_id == "system"));
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn auto_resume_regression_terminal_errors_only_when_idle_and_unresolved() {
        let root = std::env::temp_dir().join(format!("cockpit-ag-network-{}", uuid::Uuid::new_v4()));
        let db_home = root.join("antigravity");
        std::fs::create_dir_all(&db_home).unwrap();
        let db = rusqlite::Connection::open(db_home.join("conversation_summaries.db")).unwrap();
        db.execute_batch("CREATE TABLE conversation_summaries (conversation_id TEXT,title TEXT,preview TEXT,status TEXT,not_fully_idle INTEGER,killed INTEGER,last_modified_time TEXT,workspace_uris TEXT)").unwrap();
        // Matches macbookair: the failed API step is DONE and killed remains 0.
        let error = "API error (attempt 8): request failed: Post \"https://example.test/stream\": EOF";
        for case in ["network", "running", "busy", "stopped", "resolved", "stale", "unknown_error", "content_error", "status_error", "empty_error", "verification", "verification_resolved", "verification_busy", "verification_running"] {
            let timestamp = (Utc::now() - chrono::Duration::days(if case == "stale" { 20 } else { 0 })).to_rfc3339();
            db.execute("INSERT INTO conversation_summaries VALUES (?, ?, '', ?, ?, ?, ?, NULL)",
                rusqlite::params![case, case,
                    if case == "running" || case == "verification_running" { "CASCADE_RUN_STATUS_RUNNING" } else { "CASCADE_RUN_STATUS_IDLE" },
                    i32::from(case == "busy" || case == "verification_busy"), i32::from(case == "stopped"), timestamp]).unwrap();
            let logs = db_home.join("brain").join(case).join(".system_generated/logs");
            std::fs::create_dir_all(&logs).unwrap();
            let message = match case { "verification" | "verification_resolved" | "verification_busy" | "verification_running" => "Error Verification Required", "unknown_error" => "Unrecognized provider failure", "content_error" | "status_error" | "empty_error" => "", _ => error };
            let mut steps = vec![serde_json::json!({"type": if case == "empty_error" || case == "status_error" { "GENERIC" } else { "ERROR_MESSAGE" },
                "status": if case == "status_error" { "ERROR" } else { "DONE" },
                "content": if case == "content_error" { "Unknown failure without an error field" } else { "" },
                "error":message, "created_at":timestamp}).to_string()];
            if case == "resolved" || case == "verification_resolved" {
                steps.push(serde_json::json!({"type":"PLANNER_RESPONSE", "status":"DONE", "content":"Finished"}).to_string());
            }
            std::fs::write(logs.join("transcript.jsonl"), steps.join("\n")).unwrap();
        }
        let output = std::process::Command::new("python3").args(["-c", PYTHON_REMOTE_PROBE])
            .env("ANTIGRAVITY_HOME", &root).env("ANTIGRAVITY_SWITCH_AT", "0").output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let text = String::from_utf8_lossy(&output.stdout);
        let json = text.split("__ANTIGRAVITY_PROBE_JSON_START__").nth(1).unwrap().split("__ANTIGRAVITY_PROBE_JSON_END__").next().unwrap();
        let tasks: Vec<InterruptedAntigravityTask> = serde_json::from_str(json.trim()).unwrap();
        assert_eq!(tasks.len(), 5, "{tasks:?}");
        for id in ["network", "unknown_error", "content_error", "status_error"] {
            let task = tasks.iter().find(|task| task.thread_id == id).unwrap();
            assert_eq!(task.status, "blocked");
            if id == "network" {
                assert_eq!(task.error_message.as_deref(), Some(error));
            }
        }
        assert!(tasks.iter().any(|task| task.thread_id == "verification"));
        assert!(!tasks.iter().any(|task| task.thread_id == "verification_resolved"));
        drop(db);
        let local = root.join("local");
        std::fs::create_dir_all(local.join(".gemini")).unwrap();
        std::fs::rename(&db_home, local.join(".gemini/antigravity")).unwrap();
        let local_tasks = detect_in_home(&local, None, Utc::now().timestamp(), &HashSet::new());
        assert!(local_tasks.iter().any(|task| task.thread_id == "verification"));
        assert!(local_tasks.iter().any(|task| task.thread_id == "verification_busy"));
        assert!(!local_tasks.iter().any(|task| task.thread_id == "verification_running"));
        assert!(!local_tasks.iter().any(|task| task.thread_id == "verification_resolved"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn auto_resume_regression_background_restart_requires_unfinished_latest_worker() {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!("cockpit-ag-background-{}", uuid::Uuid::new_v4()));
        let db_home = root.join("antigravity");
        std::fs::create_dir_all(&db_home).unwrap();
        let db = rusqlite::Connection::open(db_home.join("conversation_summaries.db")).unwrap();
        db.execute_batch("CREATE TABLE conversation_summaries (conversation_id TEXT,title TEXT,preview TEXT,status TEXT,not_fully_idle INTEGER,killed INTEGER,last_modified_time TEXT,workspace_uris TEXT,parent_conversation_id TEXT)").unwrap();
        let now = Utc::now().timestamp();
        let switch_at = now - 60;
        let timestamp = |ts| DateTime::from_timestamp(ts, 0).unwrap().to_rfc3339();
        for case in ["interrupted", "finished", "stopped", "running", "parent_finished", "old", "replaced", "fresh", "old_transcript"] {
            let parent = format!("parent-{case}");
            let child = format!("worker-{case}");
            let child_at = match case { "old" => now - 1000, "fresh" => now - 5, _ => switch_at + 2 };
            let parent_at = if case == "parent_finished" { child_at + 1 } else { child_at - 4 };
            db.execute("INSERT INTO conversation_summaries VALUES (?, ?, '', 'CASCADE_RUN_STATUS_IDLE', 0, 0, ?, NULL, '')",
                rusqlite::params![parent, format!("Review {case}"), timestamp(parent_at)]).unwrap();
            db.execute("INSERT INTO conversation_summaries VALUES (?, '', '', ?, 0, ?, ?, NULL, ?)",
                rusqlite::params![child, if case == "running" { "CASCADE_RUN_STATUS_RUNNING" } else { "CASCADE_RUN_STATUS_IDLE" }, i32::from(case == "stopped"), timestamp(child_at), parent]).unwrap();
            let event_at = if case == "old_transcript" { now - 1000 } else { child_at };
            let mut steps = vec![
                serde_json::json!({"type":"PLANNER_RESPONSE", "status":"DONE", "created_at":timestamp(event_at - 2), "tool_calls":[{"name":"take_snapshot"}]}),
                serde_json::json!({"type":"GENERIC", "status":"DONE", "created_at":timestamp(event_at - 1), "content":"Tool completed successfully"}),
            ];
            if case == "finished" {
                steps.push(serde_json::json!({"type":"PLANNER_RESPONSE", "status":"DONE", "created_at":timestamp(event_at), "content":"All work finished"}));
            }
            steps.push(serde_json::json!({"type":"EPHEMERAL_MESSAGE", "status":"DONE", "created_at":timestamp(event_at)}));
            let logs = db_home.join("brain").join(&child).join(".system_generated/logs");
            std::fs::create_dir_all(&logs).unwrap();
            std::fs::write(logs.join("transcript.jsonl"), steps.iter().map(|s| s.to_string()).collect::<Vec<_>>().join("\n")).unwrap();
            if case == "replaced" {
                db.execute("INSERT INTO conversation_summaries VALUES ('new-worker', '', '', 'CASCADE_RUN_STATUS_IDLE', 0, 0, ?, NULL, ?)",
                    rusqlite::params![timestamp(child_at + 1), parent]).unwrap();
            }
        }
        for verified_switch in [0, switch_at] {
            let mut child = std::process::Command::new("python3").arg("-")
                .env("ANTIGRAVITY_HOME", &root)
                .env("ANTIGRAVITY_SWITCH_AT", verified_switch.to_string())
                .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            child.stdin.take().unwrap().write_all(PYTHON_REMOTE_PROBE.as_bytes()).unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success());
            let text = String::from_utf8_lossy(&output.stdout);
            let json = text.split("__ANTIGRAVITY_PROBE_JSON_START__").nth(1).unwrap().split("__ANTIGRAVITY_PROBE_JSON_END__").next().unwrap();
            let tasks: Vec<InterruptedAntigravityTask> = serde_json::from_str(json.trim()).unwrap();
            if verified_switch == 0 {
                assert!(tasks.is_empty());
            } else {
                assert_eq!(tasks.len(), 1, "Unexpected recoveries: {tasks:?}");
                assert_eq!(tasks[0].thread_id, "parent-interrupted");
                assert_eq!(tasks[0].background_agent_id.as_deref(), Some("worker-interrupted"));
                assert_eq!(tasks[0].title, "Review interrupted");
                assert_eq!(tasks[0].status, "blocked");
            }
        }
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn auto_resume_regression_macos_custom_home_and_cli_failure() {
        use std::io::Write;
        use base64::{engine::general_purpose::STANDARD, Engine};
        let dir = std::env::temp_dir().join(format!("cockpit-ag-recovery-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("antigravity/bin")).unwrap();
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let agentapi = dir.join("antigravity/bin/agentapi");
        std::fs::write(&agentapi, "#!/bin/sh\n[ \"$ANTIGRAVITY_LS_ADDRESS\" = localhost:54321 ] || exit 9\n[ \"$ANTIGRAVITY_CSRF_TOKEN\" = fixture-secret ] || exit 8\nexit 0\n").unwrap();
        std::fs::write(dir.join("bin/lsof"), "#!/bin/sh\nif [ ! -f \"$ANTIGRAVITY_HOME/probed\" ]; then touch \"$ANTIGRAVITY_HOME/probed\"; exit 0; fi\necho 'language_server 1 user TCP 127.0.0.1:54321 LISTEN'\n").unwrap();
        std::fs::write(dir.join("bin/agy"), "#!/bin/sh\nexit 5\n").unwrap();
        std::fs::write(dir.join("bin/ps"), "#!/bin/sh\necho '1 /Applications/Antigravity.app/Contents/Resources/bin/language_server --csrf_token fixture-secret'\n").unwrap();
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            for path in [&agentapi, &dir.join("bin/lsof"), &dir.join("bin/agy"), &dir.join("bin/ps")] {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        let encoded = STANDARD.encode(serde_json::json!({"thread_id":"test-thread", "prompt":"Continue 'quoted' task"}).to_string());
        for expect_success in [true, false] {
            if !expect_success { std::fs::remove_file(&agentapi).unwrap(); }
            let mut child = std::process::Command::new("python3").args(["-", &encoded])
                .env("ANTIGRAVITY_HOME", &dir).env("PATH", format!("{}:/usr/bin:/bin", dir.join("bin").display()))
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            child.stdin.take().unwrap().write_all(PYTHON_REMOTE_RESUME.as_bytes()).unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            let text = String::from_utf8_lossy(&output.stdout);
            let json = text.lines().find_map(|line| line.strip_prefix("__ANTIGRAVITY_RESUME_RESULT__")).unwrap();
            let result: ResumeTaskResult = serde_json::from_str(json).unwrap();
            assert_eq!(result.success, expect_success, "{}", result.message);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn test_task_exclusion_logic() {
        let test_task_id = "test:antigravity:exclude:123";
        let _ = set_task_excluded(test_task_id, false);
        assert!(!load_excluded_task_ids().contains(test_task_id));
        set_task_excluded(test_task_id, true).unwrap();
        assert!(load_excluded_task_ids().contains(test_task_id));
        set_task_excluded(test_task_id, false).unwrap();
        assert!(!load_excluded_task_ids().contains(test_task_id));
    }

    #[test]
    fn test_task_delete_dismiss_logic() {
        let test_task_id = "test:antigravity:delete:999";
        let _ = delete_interrupted_task(test_task_id);
        assert!(load_dismissed_task_ids().contains(test_task_id));
    }

    #[tokio::test]
    async fn test_remote_detection_on_pve() {
        if let Ok(server_list) = ssh_server::list_servers() {
            if let Some(server) = server_list.servers.iter().find(|s| s.host.contains("pve-ubuntu")) {
                println!("Testing Antigravity on server: {} ({})", server.name, server.host);
                let tasks = detect_remote_tasks(server).await;
                println!("Detected remote Antigravity tasks: {:?}", tasks);
                assert!(tasks.is_ok());
                let tasks = tasks.unwrap();
                println!("Found tasks count: {}", tasks.len());
            }
        }
    }

    #[test]
    fn test_find_local_ls_port() {
        let port = find_local_ls_port();
        println!("find_local_ls_port result: {:?}", port);
        if let Some(p) = port {
            assert!(p > 1024);
        }
    }

    #[test]
    fn test_ensure_antigravity_launch_path() {
        let result = crate::modules::process::ensure_antigravity_launch_path_configured();
        println!("ensure_antigravity_launch_path_configured: {:?}", result);
        assert!(result.is_ok());
    }
}
