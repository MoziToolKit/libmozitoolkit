use std::fs;
use std::path::PathBuf;
use std::process::Command;

use libmtk::{
    acquire_cache_lock, cache_dir_stats, cache_lock_status, clear_cache_dir, precompile_all_assets,
    prune_cache_dir, touch_cache_package, CacheLockMode, MtkError, PrecompileConfig,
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
    let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([128, 128, 128, 255]));
    let mut png_bytes = Vec::new();
    img.write_to(
        &mut std::io::Cursor::new(&mut png_bytes),
        image::ImageFormat::Png,
    )
    .unwrap();
    pack.insert("assets/minecraft/textures/block/stone.png", png_bytes);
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

#[test]
fn prune_cache_dir_evicts_oldest_mtkcache_by_lru_mtime_and_protects_locks() {
    let dir = TempDir::new("cache_prune_lru");
    let old_pkg = dir.path.join("old.mtkcache");
    let mid_pkg = dir.path.join("mid.mtkcache");
    let new_pkg = dir.path.join("new.mtkcache");

    fs::write(&old_pkg, vec![1u8; 400]).unwrap();
    fs::write(&mid_pkg, vec![2u8; 400]).unwrap();
    fs::write(&new_pkg, vec![3u8; 400]).unwrap();

    let now = std::time::SystemTime::now();
    let t_old = now - std::time::Duration::from_secs(300);
    let t_mid = now - std::time::Duration::from_secs(200);
    let t_new = now - std::time::Duration::from_secs(100);
    fs::File::options()
        .write(true)
        .open(&old_pkg)
        .unwrap()
        .set_modified(t_old)
        .unwrap();
    fs::File::options()
        .write(true)
        .open(&mid_pkg)
        .unwrap()
        .set_modified(t_mid)
        .unwrap();
    fs::File::options()
        .write(true)
        .open(&new_pkg)
        .unwrap()
        .set_modified(t_new)
        .unwrap();

    // Touching old_pkg makes it newest in LRU order, so mid_pkg becomes oldest!
    touch_cache_package(&old_pkg);

    // Budget = 900 bytes -> 1200 bytes > 900 bytes -> only mid_pkg (400B) should be evicted.
    let stats = prune_cache_dir(&dir.path, 900).expect("prune succeeds");
    assert_eq!(stats.removed_packages, 1);
    assert_eq!(stats.freed_bytes, 400);
    assert_eq!(stats.remaining_bytes, 800);
    assert!(
        !mid_pkg.exists(),
        "oldest untouched package must be evicted"
    );
    assert!(old_pkg.exists(), "LRU-touched package must survive");
    assert!(new_pkg.exists(), "newest package must survive");

    // max_bytes == 0 disables pruning
    let noop = prune_cache_dir(&dir.path, 0).expect("zero budget is no-op");
    assert_eq!(noop.removed_packages, 0);
    assert_eq!(noop.remaining_bytes, 800);

    // Active shared reader lock blocks pruning
    let _reader = acquire_cache_lock(&dir.path, false, "Live Sync").unwrap();
    assert!(matches!(
        prune_cache_dir(&dir.path, 100),
        Err(MtkError::CacheLocked { .. })
    ));
}

#[test]
fn precompile_all_assets_enforces_max_cache_size_mb_and_keeps_new_package() {
    let cache_dir = TempDir::new("cache_precompile_budget");
    let stale_pkg = cache_dir.path.join("stale_big.mtkcache");
    fs::write(&stale_pkg, vec![0xAAu8; 1024 * 1024]).unwrap();
    let old_time = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    fs::File::options()
        .write(true)
        .open(&stale_pkg)
        .unwrap()
        .set_modified(old_time)
        .unwrap();

    let mut stack = ResourcePackStack::new();
    let mut pack = MemoryPack::new("TestVanilla");
    let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([128, 128, 128, 255]));
    let mut png_bytes = Vec::new();
    img.write_to(
        &mut std::io::Cursor::new(&mut png_bytes),
        image::ImageFormat::Png,
    )
    .unwrap();
    pack.insert("assets/minecraft/textures/block/stone.png", png_bytes);
    pack.insert(
        "assets/minecraft/blockstates/stone.json",
        br#"{"variants":{}}"#.to_vec(),
    );
    pack.insert(
        "assets/minecraft/models/block/stone.json",
        br#"{"elements":[]}"#.to_vec(),
    );
    stack.push_pack(Box::new(pack));

    let cfg = PrecompileConfig {
        max_atlas_width: 256,
        max_atlas_height: 256,
        atlas_category: "blocks".to_string(),
        compile_atlas: true,
        compile_models: true,
        num_threads: Some(1),
        max_cache_size_mb: 1,
    };
    let res = precompile_all_assets(&stack, &cache_dir.path, &cfg).expect("precompile succeeds");
    assert!(res.success);
    assert!(PathBuf::from(&res.package_path).is_file());
    assert!(
        !stale_pkg.exists(),
        "stale cache exceeding 1 MiB cap must be evicted"
    );
    assert_eq!(res.pruned_packages, 1);
    assert_eq!(res.pruned_bytes, 1024 * 1024);
}
