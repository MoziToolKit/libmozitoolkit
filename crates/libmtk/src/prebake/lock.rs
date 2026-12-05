//! Host-agnostic asset cache lock manager.
//!
//! Combines an in-process RAII lease registry (for O(1) UI polling and same-process
//! reader/writer coordination) with kernel-level advisory/mandatory file locks
//! (`std::fs::File::try_lock` / `try_lock_shared`) on `<cache_dir>/.mtkcache.lock`.
//!
//! On Windows, shared locks additionally hold read-only handles without
//! `FILE_SHARE_DELETE` on existing `.mtkcache` packages in the locked directory so
//! external file-manager deletions fail cleanly while Live Sync or meshing runs.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::MtkError;

pub(crate) const CACHE_LOCK_FILE_NAME: &str = ".mtkcache.lock";

#[derive(Debug, Default)]
struct DirLockState {
    readers: usize,
    reader_reasons: Vec<String>,
    writer: Option<String>,
}

fn registry() -> &'static Mutex<HashMap<PathBuf, DirLockState>> {
    static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, DirLockState>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Access mode for a cache directory lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheLockMode {
    /// Shared reader lease (Live Sync, large mesh builds, save import).
    Shared,
    /// Exclusive writer lease (precompilation, cache clearing).
    Exclusive,
}

/// Snapshot of the current lock state for a cache directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheLockStatus {
    pub is_locked: bool,
    pub mode: &'static str,
    pub reason: Option<String>,
    pub reader_count: usize,
}

impl CacheLockStatus {
    fn unlocked() -> Self {
        Self {
            is_locked: false,
            mode: "UNLOCKED",
            reason: None,
            reader_count: 0,
        }
    }
}

/// RAII guard holding an active cache directory lease.
///
/// Releasing or dropping the guard automatically releases both the in-process
/// lease and the underlying OS file lock.
pub struct CacheLockGuard {
    canonical_dir: PathBuf,
    mode: CacheLockMode,
    reason: String,
    os_lock_file: Option<File>,
    _protected_packages: Vec<File>,
}

impl CacheLockGuard {
    /// Canonical path of the locked cache directory.
    pub fn cache_dir(&self) -> &Path {
        &self.canonical_dir
    }

    /// Mode held by this guard.
    pub fn mode(&self) -> CacheLockMode {
        self.mode
    }

    /// Human-readable reason associated with this guard.
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

impl Drop for CacheLockGuard {
    fn drop(&mut self) {
        {
            let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
            let mut remove_entry = false;
            if let Some(state) = map.get_mut(&self.canonical_dir) {
                match self.mode {
                    CacheLockMode::Shared => {
                        state.readers = state.readers.saturating_sub(1);
                        if let Some(pos) =
                            state.reader_reasons.iter().position(|r| r == &self.reason)
                        {
                            state.reader_reasons.remove(pos);
                        }
                    }
                    CacheLockMode::Exclusive => {
                        state.writer = None;
                    }
                }
                remove_entry = state.readers == 0 && state.writer.is_none();
            }
            if remove_entry {
                map.remove(&self.canonical_dir);
            }
        }

        // Release protected package handles first, then explicitly unlock and drop
        // the OS lock anchor (`unlock()` releases immediately even if another thread
        // in this process is mid-`fork()` before `exec()` closes O_CLOEXEC fds).
        self._protected_packages.clear();
        if let Some(file) = self.os_lock_file.take() {
            if self.mode == CacheLockMode::Exclusive {
                let _ = file.set_len(0);
            }
            let _ = file.unlock();
        }
    }
}

fn canonicalize_existing(dir: &Path) -> PathBuf {
    fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

fn open_lock_anchor(dir: &Path, create: bool) -> std::io::Result<File> {
    let lock_path = dir.join(CACHE_LOCK_FILE_NAME);
    let mut opts = OpenOptions::new();
    opts.read(true).write(true);
    if create {
        opts.create(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Allow multiple handles from reader/writer processes to open the lock anchor
        // so `try_lock` / `try_lock_shared` can arbitrate, while omitting FILE_SHARE_DELETE
        // to block casual file-manager deletion while any handle is open.
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        opts.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    opts.open(lock_path)
}

#[cfg(windows)]
fn open_protected_package_handles(dir: &Path) -> Vec<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;

    let mut handles = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return handles;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("mtkcache"))
        {
            if let Ok(file) = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&path)
            {
                handles.push(file);
            }
        }
    }
    handles
}

#[cfg(not(windows))]
fn open_protected_package_handles(_dir: &Path) -> Vec<File> {
    Vec::new()
}

fn read_lock_diagnostic(dir: &Path) -> Option<String> {
    let lock_path = dir.join(CACHE_LOCK_FILE_NAME);
    let mut file = OpenOptions::new().read(true).open(lock_path).ok()?;
    let mut buf = [0u8; 256];
    let n = file.read(&mut buf).ok()?;
    if n == 0 {
        return None;
    }
    let text = String::from_utf8_lossy(&buf[..n]);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("reason=") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn write_lock_diagnostic(file: &mut File, mode: CacheLockMode, reason: &str) {
    let mode_str = match mode {
        CacheLockMode::Shared => "READING",
        CacheLockMode::Exclusive => "WRITING",
    };
    let clean_reason = reason.replace(['\r', '\n'], " ");
    let payload = format!(
        "mode={mode_str}\npid={}\nreason={clean_reason}\n",
        std::process::id()
    );
    if file.seek(SeekFrom::Start(0)).is_ok() {
        let _ = file.set_len(0);
        let _ = file.write_all(payload.as_bytes());
        let _ = file.flush();
    }
}

/// Acquires a reader (`exclusive = false`) or writer (`exclusive = true`) lease on `cache_dir`.
///
/// Fails immediately with [`MtkError::CacheLocked`] if an incompatible lease is active in this
/// process or in another process holding the OS lock on `<cache_dir>/.mtkcache.lock`.
pub fn acquire_cache_lock(
    cache_dir: impl AsRef<Path>,
    exclusive: bool,
    reason: impl Into<String>,
) -> Result<CacheLockGuard, MtkError> {
    let raw_dir = cache_dir.as_ref();
    fs::create_dir_all(raw_dir)?;
    let canonical_dir = canonicalize_existing(raw_dir);
    let mode = if exclusive {
        CacheLockMode::Exclusive
    } else {
        CacheLockMode::Shared
    };
    let reason_str = {
        let r = reason.into();
        if r.trim().is_empty() {
            match mode {
                CacheLockMode::Shared => "Asset cache is in use".to_string(),
                CacheLockMode::Exclusive => "Modifying asset cache".to_string(),
            }
        } else {
            r
        }
    };

    // 1. Reserve slot in process-local registry first (prevents same-process races).
    {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        let state = map.entry(canonical_dir.clone()).or_default();
        match mode {
            CacheLockMode::Exclusive => {
                if let Some(existing_writer) = &state.writer {
                    return Err(MtkError::CacheLocked {
                        path: canonical_dir.display().to_string(),
                        reason: existing_writer.clone(),
                    });
                }
                if state.readers > 0 {
                    let msg = state
                        .reader_reasons
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "Active reader session".to_string());
                    return Err(MtkError::CacheLocked {
                        path: canonical_dir.display().to_string(),
                        reason: msg,
                    });
                }
                state.writer = Some(reason_str.clone());
            }
            CacheLockMode::Shared => {
                if let Some(existing_writer) = &state.writer {
                    return Err(MtkError::CacheLocked {
                        path: canonical_dir.display().to_string(),
                        reason: existing_writer.clone(),
                    });
                }
                state.readers += 1;
                state.reader_reasons.push(reason_str.clone());
            }
        }
    }

    // 2. Acquire OS kernel file lock on `<cache_dir>/.mtkcache.lock`.
    // Roll back the in-process slot if opening or locking fails.
    let rollback = || {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(state) = map.get_mut(&canonical_dir) {
            match mode {
                CacheLockMode::Exclusive => state.writer = None,
                CacheLockMode::Shared => {
                    state.readers = state.readers.saturating_sub(1);
                    if let Some(pos) = state.reader_reasons.iter().position(|r| r == &reason_str) {
                        state.reader_reasons.remove(pos);
                    }
                }
            }
            if state.readers == 0 && state.writer.is_none() {
                map.remove(&canonical_dir);
            }
        }
    };

    let mut lock_file = match open_lock_anchor(&canonical_dir, true) {
        Ok(f) => f,
        Err(err) => {
            rollback();
            return Err(MtkError::Io(err));
        }
    };

    let lock_attempt = if exclusive {
        lock_file.try_lock()
    } else {
        lock_file.try_lock_shared()
    };

    match lock_attempt {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            rollback();
            let ext_reason = read_lock_diagnostic(&canonical_dir)
                .unwrap_or_else(|| "Cache is locked by another process".to_string());
            return Err(MtkError::CacheLocked {
                path: canonical_dir.display().to_string(),
                reason: ext_reason,
            });
        }
        Err(TryLockError::Error(err)) => {
            rollback();
            return Err(MtkError::Io(err));
        }
    }

    if exclusive || lock_file.metadata().map(|m| m.len() == 0).unwrap_or(false) {
        write_lock_diagnostic(&mut lock_file, mode, &reason_str);
    }

    let protected_packages = if !exclusive {
        open_protected_package_handles(&canonical_dir)
    } else {
        Vec::new()
    };

    Ok(CacheLockGuard {
        canonical_dir,
        mode,
        reason: reason_str,
        os_lock_file: Some(lock_file),
        _protected_packages: protected_packages,
    })
}

/// Probes the current lock status of `cache_dir` without creating files or directories.
pub fn cache_lock_status(cache_dir: impl AsRef<Path>) -> CacheLockStatus {
    let raw_dir = cache_dir.as_ref();
    if !raw_dir.is_dir() {
        return CacheLockStatus::unlocked();
    }
    let canonical_dir = canonicalize_existing(raw_dir);

    {
        let map = registry().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(state) = map.get(&canonical_dir) {
            if let Some(writer_reason) = &state.writer {
                return CacheLockStatus {
                    is_locked: true,
                    mode: "WRITING",
                    reason: Some(writer_reason.clone()),
                    reader_count: state.readers,
                };
            }
            if state.readers > 0 {
                return CacheLockStatus {
                    is_locked: true,
                    mode: "READING",
                    reason: state.reader_reasons.first().cloned(),
                    reader_count: state.readers,
                };
            }
        }
    }

    let lock_path = canonical_dir.join(CACHE_LOCK_FILE_NAME);
    if !lock_path.is_file() {
        return CacheLockStatus::unlocked();
    }

    if let Ok(file) = open_lock_anchor(&canonical_dir, false) {
        match file.try_lock() {
            Ok(()) => {
                // Probe succeeded -> no other process holds any lock.
                drop(file);
                return CacheLockStatus::unlocked();
            }
            Err(TryLockError::WouldBlock) => {
                let reason = read_lock_diagnostic(&canonical_dir)
                    .unwrap_or_else(|| "Cache is locked by another process".to_string());
                return CacheLockStatus {
                    is_locked: true,
                    mode: "EXTERNAL",
                    reason: Some(reason),
                    reader_count: 0,
                };
            }
            Err(TryLockError::Error(_)) => {}
        }
    }

    CacheLockStatus::unlocked()
}
