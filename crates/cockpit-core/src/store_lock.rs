use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// Cross-process advisory file lock backed by `std::fs::File::lock`.
///
/// The lock is released automatically when the guard is dropped. Works across
/// threads and OS processes on macOS, Linux, and Windows without `unsafe`.
#[derive(Debug)]
pub struct StoreFileLock {
    path: PathBuf,
    file: File,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreLockError {
    #[error("failed to create lock directory for {path}: {source}")]
    CreateDir {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to open lock file {path}: {source}")]
    Open {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("lock file {path} is currently held by another process or thread")]
    Busy { path: PathBuf },
    #[error("timed out after {timeout_ms}ms waiting for lock file {path}")]
    Timeout { path: PathBuf, timeout_ms: u64 },
    #[error("failed to lock file {path}: {source}")]
    Lock {
        path: PathBuf,
        source: std::io::Error,
    },
}

const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(15);

fn open_lock_file(path: &Path) -> Result<File, StoreLockError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| StoreLockError::CreateDir {
                path: path.to_path_buf(),
                source,
            })?;
        }
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|source| StoreLockError::Open {
            path: path.to_path_buf(),
            source,
        })
}

impl StoreFileLock {
    /// Derive the companion lock file path for a store file
    /// (e.g. `accounts.json` -> `accounts.json.lock`).
    pub fn lock_path_for(store_path: &Path) -> PathBuf {
        let mut os = store_path.as_os_str().to_os_string();
        os.push(".lock");
        PathBuf::from(os)
    }

    /// Block indefinitely until an exclusive lock on `path` is acquired.
    pub fn lock_blocking(path: impl AsRef<Path>) -> Result<Self, StoreLockError> {
        let path = path.as_ref().to_path_buf();
        let file = open_lock_file(&path)?;
        file.lock().map_err(|source| StoreLockError::Lock {
            path: path.clone(),
            source,
        })?;
        Ok(Self { path, file })
    }

    /// Block indefinitely until a shared (read) lock on `path` is acquired.
    pub fn lock_shared_blocking(path: impl AsRef<Path>) -> Result<Self, StoreLockError> {
        let path = path.as_ref().to_path_buf();
        let file = open_lock_file(&path)?;
        file.lock_shared().map_err(|source| StoreLockError::Lock {
            path: path.clone(),
            source,
        })?;
        Ok(Self { path, file })
    }

    /// Try to acquire an exclusive lock without blocking.
    pub fn try_lock(path: impl AsRef<Path>) -> Result<Self, StoreLockError> {
        let path = path.as_ref().to_path_buf();
        let file = open_lock_file(&path)?;
        match file.try_lock() {
            Ok(()) => Ok(Self { path, file }),
            Err(TryLockError::WouldBlock) => Err(StoreLockError::Busy { path }),
            Err(TryLockError::Error(source)) => Err(StoreLockError::Lock { path, source }),
        }
    }

    /// Try to acquire a shared (read) lock without blocking.
    pub fn try_lock_shared(path: impl AsRef<Path>) -> Result<Self, StoreLockError> {
        let path = path.as_ref().to_path_buf();
        let file = open_lock_file(&path)?;
        match file.try_lock_shared() {
            Ok(()) => Ok(Self { path, file }),
            Err(TryLockError::WouldBlock) => Err(StoreLockError::Busy { path }),
            Err(TryLockError::Error(source)) => Err(StoreLockError::Lock { path, source }),
        }
    }

    /// Acquire an exclusive lock on `path`, polling until `timeout` expires.
    pub fn lock_with_timeout(
        path: impl AsRef<Path>,
        timeout: Duration,
    ) -> Result<Self, StoreLockError> {
        let path = path.as_ref().to_path_buf();
        let file = open_lock_file(&path)?;
        let deadline = Instant::now() + timeout;

        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { path, file }),
                Err(TryLockError::WouldBlock) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(StoreLockError::Timeout {
                            path,
                            timeout_ms: timeout.as_millis().min(u128::from(u64::MAX)) as u64,
                        });
                    }
                    let remaining = deadline.saturating_duration_since(now);
                    thread::sleep(remaining.min(DEFAULT_POLL_INTERVAL));
                }
                Err(TryLockError::Error(source)) => {
                    return Err(StoreLockError::Lock { path, source });
                }
            }
        }
    }

    /// Path of the underlying lock file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Access the underlying locked `File` handle.
    pub fn file(&self) -> &File {
        &self.file
    }

    /// Execute `f` while holding an exclusive lock on `path`.
    pub fn with_lock<T, E, F>(
        path: impl AsRef<Path>,
        timeout: Duration,
        f: F,
    ) -> Result<T, E>
    where
        E: From<StoreLockError>,
        F: FnOnce() -> Result<T, E>,
    {
        let _guard = Self::lock_with_timeout(path, timeout)?;
        f()
    }
}

impl Drop for StoreFileLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("cockpit-core-lock-test-{}-{}", label, nanos))
            .join("store.json.lock")
    }

    fn cleanup(lock_path: &Path) {
        if let Some(parent) = lock_path.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn lock_path_for_appends_lock_suffix() {
        let p = Path::new("/tmp/foo/accounts.json");
        assert_eq!(
            StoreFileLock::lock_path_for(p),
            PathBuf::from("/tmp/foo/accounts.json.lock")
        );
    }

    #[test]
    fn try_lock_rejects_second_exclusive_holder_and_releases_on_drop() {
        let path = unique_temp_path("exclusive");
        let first = StoreFileLock::try_lock(&path).expect("first lock");
        let second = StoreFileLock::try_lock(&path);
        assert!(matches!(second, Err(StoreLockError::Busy { .. })));

        drop(first);
        let third = StoreFileLock::try_lock(&path).expect("lock after drop");
        drop(third);
        cleanup(&path);
    }

    #[test]
    fn lock_with_timeout_returns_timeout_when_held() {
        let path = unique_temp_path("timeout");
        let _guard = StoreFileLock::try_lock(&path).expect("holder lock");

        let start = Instant::now();
        let err = StoreFileLock::lock_with_timeout(&path, Duration::from_millis(60))
            .expect_err("expected timeout");
        assert!(matches!(err, StoreLockError::Timeout { .. }));
        assert!(start.elapsed() >= Duration::from_millis(50));
        cleanup(&path);
    }

    #[test]
    fn lock_with_timeout_succeeds_after_other_thread_releases() {
        let path = unique_temp_path("wait");
        let guard = StoreFileLock::try_lock(&path).expect("initial lock");
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            drop(guard);
        });

        let acquired = StoreFileLock::lock_with_timeout(&path, Duration::from_secs(2))
            .expect("should acquire after release");
        handle.join().unwrap();
        drop(acquired);
        cleanup(&path);
    }

    #[test]
    fn shared_locks_coexist_but_block_exclusive() {
        let path = unique_temp_path("shared");
        let r1 = StoreFileLock::try_lock_shared(&path).expect("first shared");
        let r2 = StoreFileLock::try_lock_shared(&path).expect("second shared");
        let w = StoreFileLock::try_lock(&path);
        assert!(matches!(w, Err(StoreLockError::Busy { .. })));

        drop(r1);
        drop(r2);
        let _w2 = StoreFileLock::try_lock(&path).expect("exclusive after readers drop");
        cleanup(&path);
    }
}
