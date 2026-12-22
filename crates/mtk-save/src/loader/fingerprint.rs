//! Zero-decompression Anvil `.mca` source fingerprinting for incremental Save Refresh.
//!
//! Built directly on `mtk_voxel_storage::FingerprintHasher` (xxHash64 SSOT), allowing
//! untouched macro-regions (and unchanged unified selections) to skip zlib/lz4 decompression,
//! NBT parsing, section meshing, point-cloud extraction, and host mesh injection.

use std::time::UNIX_EPOCH;

use mtk_voxel_storage::FingerprintHasher;

use super::stream_loader::SaveBoxStreamLoader;
use crate::error::SaveError;

const SAVE_REGION_FP_VERSION: u8 = 1;
const SAVE_SELECTION_FP_VERSION: u8 = 1;

impl SaveBoxStreamLoader {
    /// Computes (and memoizes) a zero-decompression xxHash64 digest over the raw compressed
    /// `region/*.mca` and `entities/*.mca` payloads for chunk column `(cx, cz)`.
    pub(super) fn chunk_raw_hash(&mut self, cx: i32, cz: i32) -> Result<u64, SaveError> {
        if let Some(&cached) = self.chunk_raw_hashes.get(&(cx, cz)) {
            return Ok(cached);
        }

        let mca_rx = cx >> 5;
        let mca_rz = cz >> 5;
        let mut h = FingerprintHasher::new();

        if let Some(rf) = self.region_cache.get_or_open(mca_rx, mca_rz) {
            if rf.has_chunk(cx, cz) {
                if let Some(raw) = rf.read_chunk_raw(cx, cz)? {
                    h.write_u8(1);
                    h.write_u8(raw.comp_type);
                    h.write_bytes(&raw.data);
                } else {
                    h.write_u8(0);
                }
            } else {
                h.write_u8(0);
            }
        } else {
            h.write_u8(0);
        }

        if let Some(ref mut ec) = self.entity_cache {
            if let Some(erf) = ec.get_or_open(mca_rx, mca_rz) {
                if erf.has_chunk(cx, cz) {
                    if let Some(raw) = erf.read_chunk_raw(cx, cz)? {
                        h.write_u8(1);
                        h.write_u8(raw.comp_type);
                        h.write_bytes(&raw.data);
                    } else {
                        h.write_u8(0);
                    }
                } else {
                    h.write_u8(0);
                }
            } else {
                h.write_u8(0);
            }
        } else {
            h.write_u8(0);
        }

        let digest = h.finish();
        self.chunk_raw_hashes.insert((cx, cz), digest);
        Ok(digest)
    }

    /// Computes (and caches) a lightweight metadata fingerprint over `<world>/data/map_*.dat`
    /// so filled-map updates invalidate dependent item-frame regions without reading map NBT.
    pub(super) fn filled_maps_dir_fingerprint(&mut self) -> u64 {
        if let Some(cached) = self.filled_maps_dir_fp {
            return cached;
        }

        let mut h = FingerprintHasher::new();
        let data_dir = self.map_world_root.join("data");
        if let Ok(read_dir) = std::fs::read_dir(&data_dir) {
            let mut entries: Vec<(String, u64, u64, u32)> = Vec::new();
            for entry in read_dir.flatten() {
                let name = entry.file_name();
                let Some(name_str) = name.to_str() else {
                    continue;
                };
                if !name_str.starts_with("map_") || !name_str.ends_with(".dat") {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                let (secs, nanos) = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| (d.as_secs(), d.subsec_nanos()))
                    .unwrap_or((0, 0));
                entries.push((name_str.to_string(), meta.len(), secs, nanos));
            }
            entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            h.write_u32(entries.len() as u32);
            for (name, len, secs, nanos) in entries {
                h.write_str(&name);
                h.write_u64(len);
                h.write_u64(secs);
                h.write_u32(nanos);
            }
        } else {
            h.write_u32(0);
        }

        let digest = h.finish();
        self.filled_maps_dir_fp = Some(digest);
        digest
    }

    /// Computes a deterministic 64-bit source fingerprint for macro-region `(rx, rz)`
    /// (covering `region_chunks` x `region_chunks` chunks plus its 1-chunk culling/biome halo)
    /// without decompressing any `.mca` chunk payloads.
    ///
    /// Incorporates:
    /// - `meshing_fingerprint` (locked origin anchor, meshing/shading flags, `region_chunks`, asset cache fingerprint)
    /// - normalized dimension and `target_data_version`
    /// - exact local clipped block bounds of the region + 1-chunk halo against the selection
    /// - raw compressed chunk + entity `.mca` bytes for every in-selection chunk in the halo
    /// - lightweight `<world>/data/map_*.dat` directory metadata digest
    pub fn region_source_fingerprint(
        &mut self,
        rx: i32,
        rz: i32,
        region_chunks: i32,
        meshing_fingerprint: u64,
    ) -> Result<u64, SaveError> {
        let rc = region_chunks.max(1);
        let halo_cx0 = (rx * rc - 1).max(self.bounds.min_sec_x);
        let halo_cx1 = ((rx + 1) * rc).min(self.bounds.max_sec_x);
        let halo_cz0 = (rz * rc - 1).max(self.bounds.min_sec_z);
        let halo_cz1 = ((rz + 1) * rc).min(self.bounds.max_sec_z);

        let halo_min_x = ((rx * rc - 1) * 16).max(self.bounds.true_min.x);
        let halo_max_x = (((rx + 1) * rc + 1) * 16 - 1).min(self.bounds.true_max.x);
        let halo_min_z = ((rz * rc - 1) * 16).max(self.bounds.true_min.z);
        let halo_max_z = (((rz + 1) * rc + 1) * 16 - 1).min(self.bounds.true_max.z);

        let mut h = FingerprintHasher::new();
        h.write_u8(SAVE_REGION_FP_VERSION);
        h.write_u64(meshing_fingerprint);
        h.write_str(&self.dimension_key);
        h.write_i32(self.target_data_version);
        h.write_i32(rx);
        h.write_i32(rz);
        h.write_i32(rc);
        h.write_i32(halo_min_x);
        h.write_i32(halo_max_x);
        h.write_i32(self.bounds.true_min.y);
        h.write_i32(self.bounds.true_max.y);
        h.write_i32(halo_min_z);
        h.write_i32(halo_max_z);

        for cz in halo_cz0..=halo_cz1 {
            for cx in halo_cx0..=halo_cx1 {
                let chunk_hash = self.chunk_raw_hash(cx, cz)?;
                h.write_i32(cx);
                h.write_i32(cz);
                h.write_u64(chunk_hash);
            }
        }

        let maps_fp = self.filled_maps_dir_fingerprint();
        h.write_u64(maps_fp);
        Ok(h.finish())
    }

    /// Computes a deterministic 64-bit source fingerprint over the entire active selection box
    /// (for unified single-mesh `region_chunks == 0` no-op skip optimization) without decompressing
    /// any `.mca` chunk payloads.
    pub fn selection_source_fingerprint(
        &mut self,
        meshing_fingerprint: u64,
    ) -> Result<u64, SaveError> {
        let mut h = FingerprintHasher::new();
        h.write_u8(SAVE_SELECTION_FP_VERSION);
        h.write_u64(meshing_fingerprint);
        h.write_str(&self.dimension_key);
        h.write_i32(self.target_data_version);
        h.write_i32(self.bounds.true_min.x);
        h.write_i32(self.bounds.true_min.y);
        h.write_i32(self.bounds.true_min.z);
        h.write_i32(self.bounds.true_max.x);
        h.write_i32(self.bounds.true_max.y);
        h.write_i32(self.bounds.true_max.z);

        for cz in self.bounds.min_sec_z..=self.bounds.max_sec_z {
            for cx in self.bounds.min_sec_x..=self.bounds.max_sec_x {
                let chunk_hash = self.chunk_raw_hash(cx, cz)?;
                h.write_i32(cx);
                h.write_i32(cz);
                h.write_u64(chunk_hash);
            }
        }

        let maps_fp = self.filled_maps_dir_fingerprint();
        h.write_u64(maps_fp);
        Ok(h.finish())
    }
}
