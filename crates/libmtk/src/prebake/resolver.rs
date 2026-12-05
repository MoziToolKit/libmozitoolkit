//! Host-agnostic active `.mtkcache` resolver.
//!
//! Blender and C4D both need to pick the cache package that matches the active
//! resource-pack stack fingerprint. Keeping the scan/validation policy here
//! avoids re-implementing glob/mtime/header rules in every host.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::lock::{acquire_cache_lock, CACHE_LOCK_FILE_NAME};
use super::reader::AssetCacheReader;
use crate::MtkError;

fn mtime(path: &Path) -> SystemTime {
    path.metadata()
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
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
