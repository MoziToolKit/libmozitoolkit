//! Host-agnostic active `.mtkcache` resolver.
//!
//! Blender and C4D both need to pick the cache package that matches the active
//! resource-pack stack fingerprint. Keeping the scan/validation policy here
//! avoids re-implementing glob/mtime/header rules in every host.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use mtk_package::AssetCacheReader;

use super::lock::{acquire_cache_lock, CACHE_LOCK_FILE_NAME};
use crate::MtkError;

/// Default maximum disk budget (in MiB) for `.mtkcache` directory before LRU pruning.
pub const DEFAULT_MAX_CACHE_SIZE_MB: u64 = 1024;

const LRU_TOUCH_DEBOUNCE: Duration = Duration::from_secs(60);

fn mtime(path: &Path) -> SystemTime {
    path.metadata()
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

/// Best-effort LRU timestamp refresh on `.mtkcache` open, debounced to avoid redundant metadata writes.
pub fn touch_cache_package(path: impl AsRef<Path>) {
    let p = path.as_ref();
    if !p.is_file() {
        return;
    }
    let now = SystemTime::now();
    if let Ok(meta) = p.metadata() {
        if let Ok(modified) = meta.modified() {
            if now.duration_since(modified).unwrap_or(Duration::ZERO) < LRU_TOUCH_DEBOUNCE {
                return;
            }
        }
    }
    #[cfg(unix)]
    let file_res = std::fs::File::open(p);
    #[cfg(not(unix))]
    let file_res = std::fs::OpenOptions::new().write(true).open(p);
    if let Ok(file) = file_res {
        let _ = file.set_modified(now);
    }
}

fn newest(mut candidates: Vec<PathBuf>) -> Option<PathBuf> {
    candidates.sort_by_key(|p| mtime(p));
    candidates.pop()
}

/// Resolve the active cache package in `cache_dir`.
///
/// * `fingerprint = Some(fp)`: prefer exact direct names, then scan all
///   `.mtkcache` files and validate their package header fingerprint. Returns
///   the newest matching package, or `None` if none match.
/// * `fingerprint = None`: returns the newest `.mtkcache` package.
pub fn resolve_active_cache_package(
    cache_dir: impl AsRef<Path>,
    fingerprint: Option<&str>,
) -> Option<PathBuf> {
    let dir = cache_dir.as_ref();
    if !dir.is_dir() {
        return None;
    }

    if let Some(fp) = fingerprint.filter(|value| !value.trim().is_empty()) {
        for name in [
            format!("{fp}.mtkcache"),
            format!("mtk_fp_{fp}.mtkcache"),
            fp.to_string(),
        ] {
            let candidate = dir.join(name);
            if AssetCacheReader::is_valid_cache_file(&candidate, fp) {
                return Some(candidate);
            }
        }

        let matching: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| path.extension().is_some_and(|ext| ext == "mtkcache"))
            .filter(|path| AssetCacheReader::is_valid_cache_file(path, fp))
            .collect();
        return newest(matching);
    }

    let all: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "mtkcache"))
        .filter(|path| path.is_file())
        .collect();
    newest(all)
}

/// Returns the newest `.mtkcache` in `cache_dir` *for introspection only*.
///
/// The panel shows "which cache is on disk" (fingerprint, build time) so the user can see that the
/// configured packs no longer match it. This never selects a cache for rendering: that path goes
/// through [`resolve_active_cache_package`], which validates the fingerprint.
pub fn newest_cache_package(cache_dir: impl AsRef<Path>) -> Option<PathBuf> {
    let dir = cache_dir.as_ref();
    if !dir.is_dir() {
        return None;
    }
    let all: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "mtkcache"))
        .filter(|path| path.is_file())
        .collect();
    newest(all)
}

/// Evaluates the readiness/freshness status of precompiled caches against an active stack and cache directory.
/// Returns one of: "READY", "MISSING", "STALE", "NO_PACKS", "NO_VANILLA".
pub(crate) fn evaluate_cache_status(
    cache_dir: impl AsRef<Path>,
    stack_pack_count: usize,
    has_vanilla: bool,
    expected_fingerprint: &str,
) -> &'static str {
    if stack_pack_count == 0 {
        return "NO_PACKS";
    }
    if !has_vanilla {
        return "NO_VANILLA";
    }

    let dir = cache_dir.as_ref();
    let has_any_package = if dir.is_dir() {
        std::fs::read_dir(dir)
            .ok()
            .map(|mut rd| {
                rd.any(|ent| {
                    ent.ok().map(|e| e.path()).is_some_and(|p| {
                        p.extension().is_some_and(|ext| ext == "mtkcache") && p.is_file()
                    })
                })
            })
            .unwrap_or(false)
    } else {
        false
    };

    let fp = expected_fingerprint.trim();
    if fp.is_empty() {
        return if has_any_package { "STALE" } else { "MISSING" };
    }

    if resolve_active_cache_package(dir, Some(fp)).is_some() {
        return "READY";
    }

    if has_any_package {
        "STALE"
    } else {
        "MISSING"
    }
}

/// Complete stack readiness evaluation result for host UI and asset cache validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackReadiness {
    pub status: &'static str,
    pub has_vanilla: bool,
    pub pack_count: usize,
    pub fingerprint: String,
    pub package_path: Option<String>,
}

/// Evaluates resource pack stack readiness, fingerprint, and active `.mtkcache` path in one call.
pub fn evaluate_stack_readiness(
    pack_paths: &[&str],
    cache_dir: impl AsRef<Path>,
) -> StackReadiness {
    let dir = cache_dir.as_ref();
    let has_vanilla = pack_paths
        .iter()
        .any(|p| mtk_resource::path_provides_vanilla_client(Path::new(p)));
    let fingerprint =
        mtk_resource::ResourcePackStack::compute_fingerprint_from_paths(pack_paths.to_vec());
    let status = evaluate_cache_status(dir, pack_paths.len(), has_vanilla, &fingerprint);
    let package_path = resolve_active_cache_package(dir, Some(&fingerprint))
        .map(|p| p.to_string_lossy().into_owned());
    StackReadiness {
        status,
        has_vanilla,
        pack_count: pack_paths.len(),
        fingerprint,
        package_path,
    }
}

/// Disk usage statistics for a `.mtkcache` directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheDirStats {
    pub total_bytes: u64,
    pub file_count: usize,
    pub package_count: usize,
}

/// Computes total bytes, file count, and `.mtkcache` package count recursively inside `cache_dir`.
pub fn cache_dir_stats(cache_dir: impl AsRef<Path>) -> CacheDirStats {
    let mut stats = CacheDirStats::default();
    let mut stack = vec![cache_dir.as_ref().to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for entry in rd.flatten() {
                let path = entry.path();
                if path
                    .file_name()
                    .is_some_and(|name| name == CACHE_LOCK_FILE_NAME)
                {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(meta) = entry.metadata() {
                    stats.total_bytes = stats.total_bytes.saturating_add(meta.len());
                    stats.file_count += 1;
                    if path
                        .extension()
                        .map(|e| e.to_string_lossy().eq_ignore_ascii_case("mtkcache"))
                        .unwrap_or(false)
                    {
                        stats.package_count += 1;
                    }
                }
            }
        }
    }
    stats
}

/// Clears all files and subdirectories directly inside `cache_dir`, returning removed entry count.
///
/// Acquires an exclusive cache lock on `cache_dir` before removing entries so active Live Sync
/// sessions, meshing jobs, or concurrent precompilations cannot have their cache wiped out.
pub fn clear_cache_dir(cache_dir: impl AsRef<Path>) -> Result<usize, MtkError> {
    let root = cache_dir.as_ref();
    if !root.is_dir() {
        return Ok(0);
    }
    let _guard = acquire_cache_lock(root, true, "Clearing asset cache")?;

    let mut count = 0usize;
    for entry in std::fs::read_dir(root)?.flatten() {
        let p = entry.path();
        if p.file_name()
            .is_some_and(|name| name == CACHE_LOCK_FILE_NAME)
        {
            continue;
        }
        let ok = if p.is_dir() {
            std::fs::remove_dir_all(&p).is_ok()
        } else {
            std::fs::remove_file(&p).is_ok()
        };
        if ok {
            count += 1;
        }
    }
    Ok(count)
}

/// Disk-budget pruning summary returned by [`prune_cache_dir`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CachePruneStats {
    pub removed_packages: usize,
    pub removed_auxiliary_files: usize,
    pub freed_bytes: u64,
    pub remaining_bytes: u64,
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn is_protected(path: &Path, protected: &[PathBuf]) -> bool {
    if protected.is_empty() {
        return false;
    }
    let canon = canonical_or_owned(path);
    protected.iter().any(|p| p == &canon || p == path)
}

fn collect_eviction_candidates(
    root: &Path,
    only_mtkcache: bool,
    protected: &[PathBuf],
) -> Vec<(SystemTime, u64, PathBuf)> {
    let mut candidates = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for entry in rd.flatten() {
                let path = entry.path();
                if path
                    .file_name()
                    .is_some_and(|name| name == CACHE_LOCK_FILE_NAME)
                {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                } else if path.is_file() {
                    let is_pkg = path
                        .extension()
                        .map(|e| e.to_string_lossy().eq_ignore_ascii_case("mtkcache"))
                        .unwrap_or(false);
                    if only_mtkcache && !is_pkg {
                        continue;
                    }
                    if is_protected(&path, protected) {
                        continue;
                    }
                    let meta = match entry.metadata() {
                        Ok(m) => m,
                        Err(_) => continue,
                    };
                    let mod_time = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    candidates.push((mod_time, meta.len(), path));
                }
            }
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
    candidates
}

/// Evicts oldest `.mtkcache` packages (and auxiliary `skins/` files if still over budget)
/// inside an already exclusively locked `cache_dir` until `total_bytes <= max_bytes`.
pub(crate) fn prune_cache_dir_locked(
    cache_dir: &Path,
    max_bytes: u64,
    protected_paths: &[&Path],
) -> CachePruneStats {
    let initial = cache_dir_stats(cache_dir);
    if max_bytes == 0 || !cache_dir.is_dir() || initial.total_bytes <= max_bytes {
        return CachePruneStats {
            remaining_bytes: initial.total_bytes,
            ..Default::default()
        };
    }

    let protected: Vec<PathBuf> = protected_paths
        .iter()
        .map(|p| canonical_or_owned(p))
        .collect();
    let mut total_bytes = initial.total_bytes;
    let mut removed_packages = 0usize;
    let mut removed_auxiliary_files = 0usize;
    let mut freed_bytes = 0u64;

    // 1. Primary eviction pass: oldest `.mtkcache` packages first.
    for (_mtime, len, path) in collect_eviction_candidates(cache_dir, true, &protected) {
        if total_bytes <= max_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            removed_packages += 1;
            freed_bytes = freed_bytes.saturating_add(len);
            total_bytes = total_bytes.saturating_sub(len);
        }
    }

    // 2. Secondary eviction pass: oldest auxiliary skin cache files if still above budget.
    if total_bytes > max_bytes {
        let skins_dir = cache_dir.join("skins");
        if skins_dir.is_dir() {
            for (_mtime, len, path) in collect_eviction_candidates(&skins_dir, false, &protected) {
                if total_bytes <= max_bytes {
                    break;
                }
                if std::fs::remove_file(&path).is_ok() {
                    removed_auxiliary_files += 1;
                    freed_bytes = freed_bytes.saturating_add(len);
                    total_bytes = total_bytes.saturating_sub(len);
                }
            }
        }
    }

    let remaining_bytes = cache_dir_stats(cache_dir).total_bytes;
    CachePruneStats {
        removed_packages,
        removed_auxiliary_files,
        freed_bytes,
        remaining_bytes,
    }
}

/// Enforces `max_bytes` disk budget on `cache_dir` using LRU (`mtime`) eviction under an exclusive cache lock.
///
/// Passing `max_bytes == 0` disables pruning and returns current directory stats with zero removals.
pub fn prune_cache_dir(
    cache_dir: impl AsRef<Path>,
    max_bytes: u64,
) -> Result<CachePruneStats, MtkError> {
    let root = cache_dir.as_ref();
    if !root.is_dir() {
        return Ok(CachePruneStats::default());
    }
    if max_bytes == 0 {
        return Ok(CachePruneStats {
            remaining_bytes: cache_dir_stats(root).total_bytes,
            ..Default::default()
        });
    }
    let _guard = acquire_cache_lock(root, true, "Pruning asset cache")?;
    Ok(prune_cache_dir_locked(root, max_bytes, &[]))
}
