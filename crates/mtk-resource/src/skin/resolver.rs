//! Multi-tier resolver for player and custom head skin textures.

use std::collections::HashMap;
#[cfg(all(feature = "net", not(target_arch = "wasm32")))]
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

#[cfg(all(feature = "net", not(target_arch = "wasm32")))]
use super::circuit::SkinCircuitBreaker;
use super::index::{compute_sha256_hex, current_unix_timestamp, SkinIndex};
use super::mod_api::derive_skin_key;

pub use super::fetch::{
    decode_base64, extract_inline_png_from_base64, extract_skin_url_from_property_base64,
};

/// Checks PNG magic signature (89 50 4E 47 0D 0A 1A 0A).
#[inline]
pub(crate) fn is_valid_png_header(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n"
}

/// Validates player skin PNG bytes (PNG magic signature + rejects known mirror fallback skins).
pub fn is_valid_player_skin_png(bytes: &[u8]) -> bool {
    if !is_valid_png_header(bytes) {
        return false;
    }
    let hash = compute_sha256_hex(bytes);
    !super::index::is_mirror_fallback_hash(&hash)
}

/// Multi-tier resolver for player and custom head skin textures.
#[derive(Clone)]
pub struct SkinResolver {
    cache_dir: Option<PathBuf>,
    pub(crate) index: Arc<RwLock<SkinIndex>>,
    #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
    pub(crate) circuit: SkinCircuitBreaker,
    memory_cache: Arc<RwLock<HashMap<String, Vec<u8>>>>,
    #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
    in_flight: Arc<RwLock<HashSet<String>>>,
    failed_keys: Arc<RwLock<HashMap<String, u64>>>,
    timeout_secs: u64,
    validation_interval_secs: u64,
    negative_cache_ttl_secs: u64,
    allow_network: Arc<AtomicBool>,
    #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
    pub(crate) agent: Arc<ureq::Agent>,
}

impl std::fmt::Debug for SkinResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut d = f.debug_struct("SkinResolver");
        d.field("cache_dir", &self.cache_dir)
            .field("timeout_secs", &self.timeout_secs)
            .field("validation_interval_secs", &self.validation_interval_secs)
            .field("negative_cache_ttl_secs", &self.negative_cache_ttl_secs)
            .field("allow_network", &self.allow_network());
        #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
        d.field("circuit", &self.circuit);
        d.finish()
    }
}

impl Default for SkinResolver {
    fn default() -> Self {
        Self::new(None)
    }
}

impl SkinResolver {
    #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
    fn build_agent(timeout_secs: u64) -> ureq::Agent {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(timeout_secs)))
            .user_agent("MoziToolKit/2.0")
            .build();
        ureq::Agent::new_with_config(config)
    }

    /// Creates a new resolver with an optional on-disk cache directory.
    pub fn new(cache_dir: Option<PathBuf>) -> Self {
        let index = if let Some(ref dir) = cache_dir {
            let _ = fs::create_dir_all(dir);
            SkinIndex::load_and_migrate(dir)
        } else {
            SkinIndex::default()
        };

        let timeout_secs = 5;

        Self {
            cache_dir,
            index: Arc::new(RwLock::new(index)),
            #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
            circuit: SkinCircuitBreaker::default(),
            memory_cache: Arc::new(RwLock::new(HashMap::new())),
            #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
            in_flight: Arc::new(RwLock::new(HashSet::new())),
            failed_keys: Arc::new(RwLock::new(HashMap::new())),
            timeout_secs,
            validation_interval_secs: 3600, // 1 hour validation TTL
            negative_cache_ttl_secs: 300,   // 5 minutes negative cache cooldown
            allow_network: Arc::new(AtomicBool::new(true)),
            #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
            agent: Arc::new(Self::build_agent(timeout_secs)),
        }
    }

    /// Sets whether outbound network requests are permitted on construction.
    #[must_use]
    pub fn with_allow_network(self, allow_network: bool) -> Self {
        self.allow_network.store(allow_network, Ordering::Relaxed);
        self
    }

    /// Enables or disables outbound network requests on this resolver.
    #[inline]
    pub fn set_allow_network(&self, allow_network: bool) {
        self.allow_network.store(allow_network, Ordering::Relaxed);
    }

    /// Returns true if outbound network requests are currently permitted.
    #[inline]
    pub fn allow_network(&self) -> bool {
        self.allow_network.load(Ordering::Relaxed)
    }

    /// Returns true if the circuit breaker is currently tripped (fast-fail mode).
    #[inline]
    pub fn is_circuit_tripped(&self) -> bool {
        #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
        {
            self.circuit.is_tripped()
        }
        #[cfg(any(not(feature = "net"), target_arch = "wasm32"))]
        {
            false
        }
    }

    #[cfg(test)]
    pub(crate) fn backdate_negative_cache_entry_for_test(&self, key: &str, secs: u64) {
        if let Ok(mut failures) = self.failed_keys.write() {
            if let Some(fail_time) = failures.get_mut(key) {
                *fail_time = fail_time.saturating_sub(secs);
            }
        }
    }

    pub(crate) fn is_negative_cached(&self, key: &str, hash_opt: Option<&str>) -> bool {
        if let Ok(failures) = self.failed_keys.read() {
            let now = current_unix_timestamp();
            if let Some(&fail_time) = failures.get(key) {
                if now.saturating_sub(fail_time) < self.negative_cache_ttl_secs {
                    return true;
                }
            }
            if let Some(h) = hash_opt {
                if let Some(&fail_time) = failures.get(h) {
                    if now.saturating_sub(fail_time) < self.negative_cache_ttl_secs {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Injects a decoded or mock skin PNG directly into the in-memory cache.
    pub fn register_memory_skin(&self, key: &str, png_bytes: Vec<u8>) {
        if let Ok(mut mem) = self.memory_cache.write() {
            mem.insert(key.to_string(), png_bytes);
        }
    }

    /// Resolves the canonical 64-hex content hash if known in index or URL.
    pub fn resolve_skin_hash(
        &self,
        skin_url: Option<&str>,
        uuid: Option<&str>,
        name: Option<&str>,
    ) -> Option<String> {
        if let Ok(idx) = self.index.read() {
            idx.find_hash(skin_url, uuid, name)
        } else {
            None
        }
    }

    /// Fast, non-blocking check to retrieve skin bytes in 0 seconds if already in memory or disk.
    ///
    /// Checks memory cache, index-mapped content hash (`<hash>.png`), and performs on-the-fly
    /// legacy file migration if an unmigrated legacy file is discovered.
    pub fn try_resolve_cached(
        &self,
        skin_url: Option<&str>,
        uuid: Option<&str>,
        name: Option<&str>,
    ) -> Option<Vec<u8>> {
        let key = derive_skin_key(skin_url, uuid, name);
        let hash_opt = self.resolve_skin_hash(skin_url, uuid, name);

        // 1. Check in-memory cache by hash, derived key, or player-name key fallback
        if let Ok(mem) = self.memory_cache.read() {
            if let Some(ref h) = hash_opt {
                if let Some(bytes) = mem.get(h) {
                    return Some(bytes.clone());
                }
            }
            if let Some(bytes) = mem.get(&key) {
                return Some(bytes.clone());
            }
            if let Some(n) = name {
                let name_key = derive_skin_key(None, None, Some(n));
                if name_key != key {
                    if let Some(bytes) = mem.get(&name_key) {
                        return Some(bytes.clone());
                    }
                }
            }
        }

        // 2. Check negative cache
        if self.is_negative_cached(&key, hash_opt.as_deref()) {
            return None;
        }

        // 3. Check disk cache
        if let Some(ref dir) = self.cache_dir {
            // Check by canonical content hash first (<hash>.png)
            if let Some(ref h) = hash_opt {
                let path = dir.join(format!("{}.png", h));
                if let Ok(bytes) = fs::read(&path) {
                    if is_valid_png_header(&bytes) {
                        if let Ok(mut mem) = self.memory_cache.write() {
                            mem.insert(h.clone(), bytes.clone());
                            mem.insert(key, bytes.clone());
                        }
                        return Some(bytes);
                    }
                }
            }

            // Fallback check by key name (e.g. legacy file); reject path separators or traversal.
            let safe_legacy_key = !key.is_empty()
                && !key.contains('/')
                && !key.contains('\\')
                && !key.contains("..");
            let path = safe_legacy_key.then(|| dir.join(format!("{}.png", key)));
            if let Some(path) = path {
                if let Ok(bytes) = fs::read(&path) {
                    if is_valid_png_header(&bytes) {
                        let h = compute_sha256_hex(&bytes);
                        let target_path = dir.join(format!("{}.png", h));
                        let _ = fs::write(&target_path, &bytes);
                        let _ = fs::remove_file(&path);
                        if let Ok(mut idx) = self.index.write() {
                            let now = current_unix_timestamp();
                            idx.record_mapping(&h, skin_url, uuid, name, now);
                            let _ = idx.save_to_disk(dir);
                        }
                        if let Ok(mut mem) = self.memory_cache.write() {
                            mem.insert(h, bytes.clone());
                            mem.insert(key, bytes.clone());
                        }
                        return Some(bytes);
                    }
                }
            }
        }

        None
    }

    /// Synchronous resolution: checks cache, performs network fetch if needed, and caches results.
    pub fn resolve_skin_png(
        &self,
        skin_url: Option<&str>,
        uuid: Option<&str>,
        name: Option<&str>,
    ) -> Option<Vec<u8>> {
        let key = derive_skin_key(skin_url, uuid, name);

        // 1. Non-blocking cache check (0 seconds)
        if let Some(bytes) = self.try_resolve_cached(skin_url, uuid, name) {
            return Some(bytes);
        }

        if !self.allow_network() {
            return None;
        }

        // 2. Network resolution
        #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
        {
            if let Some((remote_url, bytes)) = self.fetch_network_with_url(skin_url, uuid, name) {
                // Clear from failed_keys on success
                if let Ok(mut failures) = self.failed_keys.write() {
                    failures.remove(&key);
                }

                let hash = compute_sha256_hex(&bytes);
                let now = current_unix_timestamp();

                // Record mapping in in-memory index (and persist to disk if cache_dir is set)
                if let Ok(mut idx) = self.index.write() {
                    idx.record_mapping(&hash, remote_url.as_deref(), uuid, name, now);
                    if let Some(ref dir) = self.cache_dir {
                        let target_path = dir.join(format!("{}.png", hash));
                        let _ = fs::write(target_path, &bytes);
                        let _ = idx.save_to_disk(dir);
                    }
                }

                // Save to memory cache
                if let Ok(mut mem) = self.memory_cache.write() {
                    mem.insert(hash, bytes.clone());
                    mem.insert(key, bytes.clone());
                }
                return Some(bytes);
            }
        }

        // 3. Mark failure in negative cache to avoid spamming network
        if let Ok(mut failures) = self.failed_keys.write() {
            failures.insert(key, current_unix_timestamp());
        }

        None
    }

    /// Queues a non-blocking background fetch for a skin if not already cached or pending.
    pub fn queue_fetch_background<F>(
        &self,
        skin_url: Option<String>,
        uuid: Option<String>,
        name: Option<String>,
        on_complete: F,
    ) where
        F: FnOnce(String, Option<Vec<u8>>) + Send + 'static,
    {
        let key = derive_skin_key(skin_url.as_deref(), uuid.as_deref(), name.as_deref());

        // Don't re-queue if already in memory cache or known failure
        if let Ok(mem) = self.memory_cache.read() {
            if let Some(bytes) = mem.get(&key) {
                on_complete(key, Some(bytes.clone()));
                return;
            }
        }
        if !self.allow_network() {
            on_complete(key, None);
            return;
        }
        if self.is_negative_cached(&key, None) {
            on_complete(key, None);
            return;
        }

        #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
        {
            // Dedup multiple requests in-flight
            if let Ok(mut flights) = self.in_flight.write() {
                if flights.contains(&key) {
                    return;
                }
                flights.insert(key.clone());
            }

            let resolver = self.clone();
            std::thread::spawn(move || {
                let res = resolver.resolve_skin_png(
                    skin_url.as_deref(),
                    uuid.as_deref(),
                    name.as_deref(),
                );
                if let Ok(mut flights) = resolver.in_flight.write() {
                    flights.remove(&key);
                }
                on_complete(key, res);
            });
        }
        #[cfg(any(not(feature = "net"), target_arch = "wasm32"))]
        {
            let _ = (skin_url, uuid, name);
            on_complete(key, None);
        }
    }

    /// Checks online status in the background if cached data is stale or unverified,
    /// updating `index.json` and notifying the callback if the remote skin has changed.
    pub fn check_and_queue_online_validation<F>(
        &self,
        uuid: Option<String>,
        name: Option<String>,
        on_updated: F,
    ) where
        F: FnOnce(String, Vec<u8>) + Send + 'static,
    {
        #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
        {
            if !self.allow_network() {
                return;
            }
            if uuid.is_none() && name.is_none() {
                return;
            }

            let needs_check = {
                if let Ok(idx) = self.index.read() {
                    if let Some(h) = idx.find_hash(None, uuid.as_deref(), name.as_deref()) {
                        if let Some(rec) = idx.skins.get(&h) {
                            let now = current_unix_timestamp();
                            now.saturating_sub(rec.last_checked) >= self.validation_interval_secs
                        } else {
                            true
                        }
                    } else {
                        true
                    }
                } else {
                    false
                }
            };

            if !needs_check {
                return;
            }

            let key = derive_skin_key(None, uuid.as_deref(), name.as_deref());
            if let Ok(mut flights) = self.in_flight.write() {
                if flights.contains(&key) {
                    return;
                }
                flights.insert(key.clone());
            }

            let resolver = self.clone();
            std::thread::spawn(move || {
                resolver.perform_online_validation(
                    uuid.as_deref(),
                    name.as_deref(),
                    &key,
                    on_updated,
                );
                if let Ok(mut flights) = resolver.in_flight.write() {
                    flights.remove(&key);
                }
            });
        }
        #[cfg(any(not(feature = "net"), target_arch = "wasm32"))]
        {
            let _ = (uuid, name, on_updated);
        }
    }

    #[cfg(all(feature = "net", not(target_arch = "wasm32")))]
    fn perform_online_validation<F>(
        &self,
        uuid: Option<&str>,
        name: Option<&str>,
        key: &str,
        on_updated: F,
    ) where
        F: FnOnce(String, Vec<u8>),
    {
        let cached_hash = self.resolve_skin_hash(None, uuid, name);

        if let Some((remote_url, bytes)) = self.fetch_network_with_url(None, uuid, name) {
            let remote_hash = compute_sha256_hex(&bytes);
            let now = current_unix_timestamp();

            if let Some(ref current_h) = cached_hash {
                if current_h == &remote_hash {
                    // Skin unchanged: update timestamp and persist index
                    if let Ok(mut idx) = self.index.write() {
                        if let Some(rec) = idx.skins.get_mut(current_h) {
                            rec.last_checked = now;
                        }
                        if let Some(ref dir) = self.cache_dir {
                            let _ = idx.save_to_disk(dir);
                        }
                    }
                    return;
                }
            }

            // Skin updated online: write new file, update index, and notify callback
            if let Some(ref dir) = self.cache_dir {
                let target_path = dir.join(format!("{}.png", remote_hash));
                let _ = fs::write(target_path, &bytes);
                if let Ok(mut idx) = self.index.write() {
                    idx.record_mapping(&remote_hash, remote_url.as_deref(), uuid, name, now);
                    let _ = idx.save_to_disk(dir);
                }
            }

            if let Ok(mut mem) = self.memory_cache.write() {
                mem.insert(remote_hash, bytes.clone());
                mem.insert(key.to_string(), bytes.clone());
            }

            on_updated(key.to_string(), bytes);
        }
    }
}
