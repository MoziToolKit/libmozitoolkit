//! # Headless Asset Prebaking and Cache Engine
//!
//! Performs unified end-to-end asset precompilation (Atlas stitching, canonical PBR decoding,
//! and multi-threaded Model baking) directly into `.mtkcache` binary package files.

mod engine;
mod items;
mod lock;
mod models;
mod preload;
mod resolver;

pub use engine::{
    precompile_all_assets, precompile_all_assets_with_progress, PrecompileConfig, PrecompileResult,
};
pub use lock::{
    acquire_cache_lock, cache_lock_status, CacheLockGuard, CacheLockMode, CacheLockStatus,
};
pub use models::prebake_all_models;

pub use resolver::{
    cache_dir_stats, clear_cache_dir, evaluate_stack_readiness, newest_cache_package,
    prune_cache_dir, resolve_active_cache_package, touch_cache_package, CacheDirStats,
    CachePruneStats, StackReadiness, DEFAULT_MAX_CACHE_SIZE_MB,
};
