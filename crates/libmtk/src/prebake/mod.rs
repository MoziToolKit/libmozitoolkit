//! # Headless Asset Prebaking and Cache Engine
//!
//! Performs unified end-to-end asset precompilation (Atlas stitching, canonical PBR decoding,
//! and multi-threaded Model baking) directly into `.mtkcache` binary package files.

mod engine;
mod items;
mod lock;
mod models;
mod preload;
mod reader;
mod resolver;

pub use engine::{
    precompile_all_assets, precompile_all_assets_with_progress, PrecompileConfig, PrecompileResult,
};
pub use lock::{
    acquire_cache_lock, cache_lock_status, CacheLockGuard, CacheLockMode, CacheLockStatus,
};
pub use models::prebake_all_models;
pub use reader::{fingerprint_str_to_bytes16, AssetCacheReader, ASSET_CACHE_FORMAT_VERSION};

pub use resolver::{
    cache_dir_stats, clear_cache_dir, evaluate_stack_readiness, newest_cache_package,
    resolve_active_cache_package, CacheDirStats, StackReadiness,
};
