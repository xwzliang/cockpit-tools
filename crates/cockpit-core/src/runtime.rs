use std::future::Future;
use std::sync::OnceLock;

use tokio::runtime::{Handle, Runtime};
use tokio::task::JoinHandle;

static SHARED_RUNTIME: OnceLock<Runtime> = OnceLock::new();

fn fallback_runtime() -> &'static Runtime {
    SHARED_RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("cockpit-core-rt")
            .build()
            .expect("failed to initialize shared tokio runtime for cockpit-core")
    })
}

/// Return the current tokio runtime handle if inside one, otherwise return the
/// shared background runtime handle (drop-in replacement for `tauri::async_runtime`).
pub fn handle() -> Handle {
    Handle::try_current().unwrap_or_else(|_| fallback_runtime().handle().clone())
}

/// Spawn an async future on the active tokio runtime, or on the shared fallback
/// runtime when invoked from a plain OS thread.
pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    handle().spawn(future)
}

/// Spawn a blocking closure on the active tokio runtime's blocking pool, or on
/// the shared fallback runtime when invoked from a plain OS thread.
pub fn spawn_blocking<F, R>(func: F) -> JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    handle().spawn_blocking(func)
}

/// Run a future to completion using the current tokio runtime handle when
/// available, or the shared fallback runtime otherwise.
pub fn block_on<F>(future: F) -> F::Output
where
    F: Future,
{
    match Handle::try_current() {
        Ok(h) => tokio::task::block_in_place(|| h.block_on(future)),
        Err(_) => fallback_runtime().block_on(future),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_works_from_plain_thread() {
        let jh = spawn(async { 21 + 21 });
        assert_eq!(block_on(jh).unwrap(), 42);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn spawn_works_inside_tokio_runtime() {
        let jh = spawn(async { "ok" });
        assert_eq!(jh.await.unwrap(), "ok");
    }
}
