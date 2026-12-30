use super::*;
use std::ffi::{c_char, c_void, CString};

unsafe extern "C" {
    fn cockpit_resume_antigravity_desktop(
        thread: *const c_char,
        title: *const c_char,
        message: *const c_char,
        prefer_retry: bool,
        context: *const c_void,
        eligible: extern "C" fn(*const c_void) -> bool,
    ) -> i32;
}

struct Attempt<'a> {
    task: &'a InterruptedAntigravityTask,
    root: PathBuf,
    index: i64,
    token: Option<u64>,
}

extern "C" fn eligible(context: *const c_void) -> bool {
    // Swift calls synchronously and never retains the pointer.
    let attempt = unsafe { &*context.cast::<Attempt>() };
    let task = attempt.task;
    if let Some(token) = attempt.token {
        if !auto_restore_allowed(task)
            || crate::modules::auto_restore_countdown::token("antigravity", &task.id) != Some(token)
        {
            return false;
        }
    }
    // Navigation can take several seconds. The parent may have restarted
    // before its next step is written. A busy child alone is still allowed.
    terminal::parent_idle(&attempt.root, &task.thread_id)
        && terminal::latest(&attempt.root, &task.thread_id, task.updated_at)
            .is_some_and(|s| s.index == attempt.index && s.error.is_some())
}

pub(super) fn resume(
    root: PathBuf,
    task: &InterruptedAntigravityTask,
    prompt: &str,
    token: Option<u64>,
) -> Result<ResumeTaskResult, String> {
    let id = uuid::Uuid::parse_str(&task.thread_id)
        .map_err(|_| "Invalid Antigravity conversation ID")?;
    let step = terminal::latest(&root, &task.thread_id, task.updated_at)
        .ok_or("Cannot verify desktop interruption")?;
    let attempt = Attempt {
        task,
        root,
        index: step.index,
        token,
    };
    let thread = CString::new(id.to_string()).unwrap();
    let title = CString::new(task.title.as_str()).map_err(|_| "Invalid conversation title")?;
    let message = CString::new(prompt).map_err(|_| "Invalid recovery prompt")?;
    let code = unsafe {
        cockpit_resume_antigravity_desktop(
            thread.as_ptr(),
            title.as_ptr(),
            message.as_ptr(),
            prompt == DEFAULT_RECOVERY_PROMPT,
            (&attempt as *const Attempt).cast(),
            eligible,
        )
    };
    match code {
        0 | 6 => (),
        1 => return Err(
            "Cockpit could not select and verify the interrupted Antigravity chat. Check the sidebar and any unsent draft."
                .into(),
        ),
        2 => {
            return Err(
                "Allow Cockpit Tools in macOS Accessibility to resume Antigravity desktop chats."
                    .into(),
            )
        }
        3 => return Err("Antigravity has a draft or a pending send. Cockpit preserved it.".into()),
        4 => return Err("Automatic restore cancelled".into()),
        _ => return Err("Antigravity did not accept the desktop recovery prompt.".into()),
    }
    // Native Retry continues the same turn without creating a USER_INPUT.
    for _ in 0..120 {
        if code == 6 && terminal::advanced(&attempt.root, &task.thread_id, attempt.index) {
            return Ok(ResumeTaskResult {
                success: true,
                message: format!("Antigravity continued the interrupted turn in {id}"),
            });
        }
        if code == 0 && terminal::recorded(&attempt.root, &task.thread_id, attempt.index, prompt) {
            return Ok(ResumeTaskResult {
                success: true,
                message: format!("Antigravity recorded the continuation in {id}"),
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Err("Antigravity has not confirmed progress in the interrupted conversation.".into())
}
