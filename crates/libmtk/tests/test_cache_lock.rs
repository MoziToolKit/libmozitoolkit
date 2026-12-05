use std::fs;
use std::path::PathBuf;
use std::process::Command;

use libmtk::{
    acquire_cache_lock, cache_dir_stats, cache_lock_status, clear_cache_dir, precompile_all_assets,
    CacheLockMode, MtkError, PrecompileConfig,
};
use mtk_resource::{MemoryPack, ResourcePackStack};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "mtk_{}_{}_{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn shared_readers_coexist_and_block_exclusive_writer_until_dropped() {
    let dir = TempDir::new("cache_lock_rw");
    fs::write(dir.path.join("sample.mtkcache"), b"dummy").unwrap();

    let status0 = cache_lock_status(&dir.path);
    assert!(!status0.is_locked);
    assert_eq!(status0.mode, "UNLOCKED");

    let r1 = acquire_cache_lock(&dir.path, false, "Live Sync").expect("first reader");
    let r2 = acquire_cache_lock(&dir.path, false, "Mesh Rebuild").expect("second reader");
    assert_eq!(r1.mode(), CacheLockMode::Shared);
    assert_eq!(r2.mode(), CacheLockMode::Shared);

    let status_r = cache_lock_status(&dir.path);
    assert!(status_r.is_locked);
    assert_eq!(status_r.mode, "READING");
    assert_eq!(status_r.reader_count, 2);
    assert_eq!(status_r.reason.as_deref(), Some("Live Sync"));

    // Exclusive lock and clear_cache_dir must fail while readers hold leases.
    let err = acquire_cache_lock(&dir.path, true, "Precompile")
        .err()
        .expect("writer must fail while readers active");
    assert!(matches!(err, MtkError::CacheLocked { .. }));

    let clear_err = clear_cache_dir(&dir.path).expect_err("clear_cache_dir must block on reader");
    assert!(matches!(clear_err, MtkError::CacheLocked { .. }));
    assert!(dir.path.join("sample.mtkcache").exists());

    // Dropping one reader keeps the lock active.
    drop(r1);
    let status_one = cache_lock_status(&dir.path);
    assert!(status_one.is_locked);
    assert_eq!(status_one.reader_count, 1);
    assert_eq!(status_one.reason.as_deref(), Some("Mesh Rebuild"));
    assert!(clear_cache_dir(&dir.path).is_err());

    // Dropping the last reader unlocks the cache dir.
    drop(r2);
    let status_end = cache_lock_status(&dir.path);
    assert!(
        !status_end.is_locked,
        "expected unlocked after dropping all readers, got: {status_end:?}"
    );
    assert_eq!(status_end.mode, "UNLOCKED");

    // Lock anchor file is ignored by cache_dir_stats and clear_cache_dir clears real cache files.
    let stats_before = cache_dir_stats(&dir.path);
    assert_eq!(stats_before.file_count, 1);
    assert_eq!(stats_before.package_count, 1);

    let removed = clear_cache_dir(&dir.path).expect("clear succeeds when unlocked");
    assert_eq!(removed, 1);
    assert!(!dir.path.join("sample.mtkcache").exists());
    let stats_after = cache_dir_stats(&dir.path);
    assert_eq!(stats_after.file_count, 0);
    assert_eq!(stats_after.total_bytes, 0);
}

#[test]
fn exclusive_writer_blocks_both_readers_and_writers() {
    let dir = TempDir::new("cache_lock_excl");
    let w = acquire_cache_lock(&dir.path, true, "Precompiling asset cache").expect("writer lock");
    assert_eq!(w.mode(), CacheLockMode::Exclusive);

    let status = cache_lock_status(&dir.path);
    assert!(status.is_locked);
    assert_eq!(status.mode, "WRITING");
    assert_eq!(status.reason.as_deref(), Some("Precompiling asset cache"));

    assert!(matches!(
        acquire_cache_lock(&dir.path, false, "Live Sync"),
        Err(MtkError::CacheLocked { .. })
    ));
    assert!(matches!(
        acquire_cache_lock(&dir.path, true, "Clear"),
        Err(MtkError::CacheLocked { .. })
    ));

    drop(w);
    let st = cache_lock_status(&dir.path);
    assert!(
        !st.is_locked,
        "expected unlocked after drop(w), got: {st:?}"
    );
}

#[test]
fn precompile_all_assets_respects_active_reader_lock() {
    let cache_dir = TempDir::new("cache_lock_precompile");

    let mut stack = ResourcePackStack::new();
    let mut pack = MemoryPack::new("TestVanilla");
    pack.insert("assets/minecraft/textures/block/stone.png", vec![0u8; 4]);
    pack.insert(
        "assets/minecraft/blockstates/stone.json",
        br#"{"variants":{}}"#.to_vec(),
    );
    pack.insert(
        "assets/minecraft/models/block/stone.json",
        br#"{"elements":[]}"#.to_vec(),
    );
    stack.push_pack(Box::new(pack));
    assert!(stack.has_vanilla_client_base());

    let _reader = acquire_cache_lock(&cache_dir.path, false, "Live Sync").unwrap();
    let res = precompile_all_assets(&stack, &cache_dir.path, &PrecompileConfig::default());
    assert!(matches!(res, Err(MtkError::CacheLocked { .. })));
}

#[test]
fn cache_lock_status_does_not_create_missing_directory() {
    let base = TempDir::new("cache_lock_nodir");
    let missing = base.path.join("non_existent_subdir");
    let status = cache_lock_status(&missing);
    assert!(!status.is_locked);
    assert!(!missing.exists());
}

#[test]
fn cross_process_os_lock_prevents_concurrent_clear_and_releases_on_exit() {
    let dir = TempDir::new("cache_lock_cross_proc");
    let lock_path = dir.path.join(".mtkcache.lock");
    fs::write(dir.path.join("live.mtkcache"), b"data").unwrap();

    // Hold a shared OS lock in-process and verify another OS process cannot obtain exclusive lock.
    let reader = acquire_cache_lock(&dir.path, false, "Cross-process reader").unwrap();
    let probe_script = format!(
        r#"import fcntl, sys
f = open({:?}, 'r+')
try:
    fcntl.flock(f.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
    sys.exit(0)
except BlockingIOError:
    sys.exit(2)
"#,
        lock_path.to_string_lossy()
    );
    if cfg!(unix) {
        let out = Command::new("python3")
            .arg("-c")
            .arg(&probe_script)
            .output()
            .expect("python3 available on unix");
        assert_eq!(
            out.status.code(),
            Some(2),
            "another process must observe EWOULDBLOCK while reader holds OS lock; stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    drop(reader);
    if cfg!(unix) {
        let out = Command::new("python3")
            .arg("-c")
            .arg(&probe_script)
            .output()
            .expect("python3 available on unix");
        assert_eq!(
            out.status.code(),
            Some(0),
            "another process must succeed once reader drops lock"
        );
    }
}
