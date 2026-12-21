//! Dynamic Atlas Chunk representation allocating 64x64 slots on a fixed-grid.

use std::collections::HashMap;

use crate::atlas::address_map::{AtlasAddressMap, AtlasChunkMeta, AtlasSpriteLocation, SpriteKind};
use crate::error::TextureError;
use mtk_resource::banner::VANILLA_BANNER_DYES;

/// Standard dimensions of a dynamic skin atlas chunk.
pub const DYNAMIC_ATLAS_WIDTH: u32 = 1024;
pub const DYNAMIC_ATLAS_HEIGHT: u32 = 1024;
pub(crate) const DYNAMIC_SLOT_SIZE: u32 = 64;
pub const DYNAMIC_SLOTS_PER_ROW: u32 = 16;
#[cfg(test)]
pub const DYNAMIC_TOTAL_SLOTS: usize = 256;

/// Default reserved chunk ID for the dynamic entity atlas (skins, banners, etc.)
pub use mtk_core::constants::atlas::{
    DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID, DEFAULT_DYNAMIC_MAPS_CHUNK_ID, DYNAMIC_MAPS_CHUNK_END,
};

/// Maximum number of dynamic chunks supported per domain (16 chunks each:
/// `0xFFE0..=0xFFEF` for 128×128 maps, `0xFFF0..=0xFFFF` for 64×64 entities).
pub(crate) const MAX_DYNAMIC_CHUNKS: usize = 16;
pub const DYNAMIC_CHUNK_START: u16 = DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID;

/// Canonical virtual texture identifier for a runtime dynamic atlas chunk.
pub fn dynamic_chunk_texture_id(chunk_id: u16) -> String {
    format!("dynamic/chunk_{chunk_id}.png")
}

/// Parses a `dynamic/chunk_<id>.png` identifier back into its dynamic chunk ID if valid.
pub fn parse_dynamic_chunk_texture_id(chunk_id: &str) -> Option<u16> {
    let cid = chunk_id
        .strip_prefix("dynamic/chunk_")?
        .strip_suffix(".png")?
        .parse::<u16>()
        .ok()?;
    (cid >= DEFAULT_DYNAMIC_MAPS_CHUNK_ID).then_some(cid)
}

/// Returns the square slot dimension in pixels for a dynamic chunk ID (`128` for
/// `0xFFE0..=0xFFEF` filled maps, `64` for `0xFFF0..=0xFFFF` entities), or `None` for
/// non-dynamic chunks.
#[inline]
const fn dynamic_chunk_slot_size(chunk_id: u16) -> Option<u32> {
    if chunk_id >= DEFAULT_DYNAMIC_MAPS_CHUNK_ID && chunk_id <= DYNAMIC_MAPS_CHUNK_END {
        Some(128)
    } else if chunk_id >= DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID {
        Some(DYNAMIC_SLOT_SIZE)
    } else {
        None
    }
}

/// Computes the pixel rectangle `[x, y, w, h]` for `(chunk_id, slot_index)` inside a
/// `DYNAMIC_ATLAS_WIDTH × DYNAMIC_ATLAS_HEIGHT` dynamic atlas buffer, returning `None` if
/// `chunk_id` is not a dynamic chunk or `slot_index` is out of bounds for that chunk's grid.
#[inline]
pub const fn dynamic_slot_pixel_rect(chunk_id: u16, slot_index: u16) -> Option<[u32; 4]> {
    let Some(slot_size) = dynamic_chunk_slot_size(chunk_id) else {
        return None;
    };
    let per_row = DYNAMIC_ATLAS_WIDTH / slot_size;
    let per_col = DYNAMIC_ATLAS_HEIGHT / slot_size;
    let idx = slot_index as u32;
    if idx >= per_row * per_col {
        return None;
    }
    let col = idx % per_row;
    let row = idx / per_row;
    Some([col * slot_size, row * slot_size, slot_size, slot_size])
}

/// Information about an allocated slot inside a dynamic atlas chunk.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicSlotInfo {
    pub slot_index: u16,
    pub col: u32,
    pub row: u32,
    pub pixel_rect: [u32; 4],
    pub uv_bounds: [f32; 4],
}

/// A fixed-size runtime dynamic atlas chunk that allocates square grid slots on demand
/// (`64×64` for entities or `128×128` for filled maps).
#[derive(Debug, Clone)]
pub struct DynamicAtlasChunk {
    pub chunk_id: u16,
    pub width: u32,
    pub height: u32,
    pub slot_size: u32,
    pub category: String,
    pub rgba_buffer: Vec<u8>,
    pub pinned_slots: u16,
    pub(crate) slot_map: HashMap<String, u16>,
    next_slot: u16,
}

impl Default for DynamicAtlasChunk {
    fn default() -> Self {
        Self::new(DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID)
    }
}

impl DynamicAtlasChunk {
    /// Creates a new empty 64×64 dynamic entity atlas chunk with the given `chunk_id`.
    pub fn new(chunk_id: u16) -> Self {
        Self::new_with_layout(chunk_id, DYNAMIC_SLOT_SIZE, "entities")
    }

    /// Creates a new empty dynamic atlas chunk with an explicit square `slot_size` and `category`.
    pub fn new_with_layout(chunk_id: u16, slot_size: u32, category: impl Into<String>) -> Self {
        let size = (DYNAMIC_ATLAS_WIDTH * DYNAMIC_ATLAS_HEIGHT * 4) as usize;
        Self {
            chunk_id,
            width: DYNAMIC_ATLAS_WIDTH,
            height: DYNAMIC_ATLAS_HEIGHT,
            slot_size: slot_size.max(1),
            category: category.into(),
            rgba_buffer: vec![0u8; size],
            pinned_slots: 0,
            slot_map: HashMap::new(),
            next_slot: 0,
        }
    }

    /// Number of slots per row in this chunk.
    #[inline]
    pub fn slots_per_row(&self) -> u32 {
        (self.width / self.slot_size).max(1)
    }

    /// Total slot capacity of this chunk (`256` for 64×64 entities, `64` for 128×128 maps).
    #[inline]
    pub fn total_slots(&self) -> usize {
        let per_row = self.slots_per_row() as usize;
        let per_col = (self.height / self.slot_size).max(1) as usize;
        per_row * per_col
    }

    /// Creates a synthetic 64x64 banner cloth fallback buffer (neutral light-gray cloth).
    pub fn create_fallback_banner_base() -> crate::RgbaBuffer {
        let mut buf = crate::RgbaBuffer::new(64, 64);
        // Cloth front/back/sides in standard banner UV layout occupies (0, 0, 42, 41)
        for y in 0..41 {
            for x in 0..42 {
                let is_border = x == 0 || x == 41 || y == 0 || y == 40;
                let val = if is_border { 220u8 } else { 244u8 };
                buf.set_pixel(x, y, [val, val, val, 255]);
            }
        }
        buf
    }

    /// Prewarms slots 0..15 with the 16 vanilla dye colors of banner cloth, pinning them permanently.
    pub fn prewarm_vanilla_banners(
        &mut self,
        base_cloth: Option<&crate::RgbaBuffer>,
    ) -> Result<(), TextureError> {
        let fallback;
        let cloth = match base_cloth {
            Some(c) => c,
            None => {
                fallback = Self::create_fallback_banner_base();
                &fallback
            }
        };

        for (idx, (name, rgb)) in VANILLA_BANNER_DYES.iter().enumerate() {
            let slot = idx as u16;
            let tinted = cloth.to_tinted(*rgb);
            self.blit_skin_rgba(slot, &tinted.pixels, tinted.width, tinted.height)?;

            let aliases = [
                format!("banner:{}", name),
                format!("minecraft:banner/{}", name),
                format!("banner/{}", name),
                format!("minecraft:{}_banner", name),
                format!("{}_banner", name),
                name.to_string(),
            ];
            for alias in aliases {
                self.slot_map.insert(alias, slot);
            }
        }

        self.pinned_slots = 16;
        self.next_slot = self.next_slot.max(16);
        Ok(())
    }

    /// Returns the number of currently allocated unique skin slots.
    pub fn allocated_count(&self) -> usize {
        self.next_slot as usize
    }

    /// Checks if a skin key has already been allocated a slot.
    pub fn contains_key(&self, skin_key: &str) -> bool {
        self.slot_map.contains_key(skin_key)
    }

    /// Gets the slot index for a skin key, if already allocated.
    pub fn get_slot(&self, skin_key: &str) -> Option<u16> {
        self.slot_map.get(skin_key).copied()
    }

    /// Whether the next allocation will recycle a slot instead of consuming a fresh one.
    ///
    /// Callers that keep their own key -> slot index (e.g. `DynamicAtlasManager`) need this to
    /// mirror the eviction `allocate_slot` performs.
    pub fn will_wrap(&self) -> bool {
        (self.next_slot as usize) >= self.total_slots()
    }

    /// Allocates or retrieves an existing slot for a skin key (natural deduplication).
    ///
    /// Respects `pinned_slots`: slots 0..pinned_slots are never evicted during wrap-around.
    pub fn allocate_slot(&mut self, skin_key: &str) -> u16 {
        if let Some(&slot_idx) = self.slot_map.get(skin_key) {
            return slot_idx;
        }

        let capacity = self.total_slots();
        let slot_idx = if (self.next_slot as usize) < capacity {
            let s = self.next_slot;
            self.next_slot += 1;
            s
        } else {
            // Reached maximum capacity; wrap around in round-robin sequence within dynamic range
            let dynamic_capacity = capacity.saturating_sub(self.pinned_slots as usize).max(1);
            let offset = (self.next_slot as usize - self.pinned_slots as usize) % dynamic_capacity;
            let s = (self.pinned_slots as usize + offset) as u16;
            self.next_slot = self.next_slot.wrapping_add(1);
            // Purge stale reverse entries previously mapping to this slot (pinned slots never purged)
            self.slot_map
                .retain(|_, &mut v| v != s || v < self.pinned_slots);
            s
        };

        self.slot_map.insert(skin_key.to_string(), slot_idx);
        slot_idx
    }

    /// Calculates physical pixel coordinates and normalized UV bounds for a given slot in this chunk.
    pub fn slot_info_for(&self, slot_idx: u16) -> DynamicSlotInfo {
        let per_row = self.slots_per_row();
        let col = (slot_idx as u32) % per_row;
        let row = (slot_idx as u32) / per_row;
        let px = col * self.slot_size;
        let py = row * self.slot_size;

        let u_min = px as f32 / self.width as f32;
        let u_max = (px + self.slot_size) as f32 / self.width as f32;
        let v_min = 1.0 - (py + self.slot_size) as f32 / self.height as f32;
        let v_max = 1.0 - py as f32 / self.height as f32;

        DynamicSlotInfo {
            slot_index: slot_idx,
            col,
            row,
            pixel_rect: [px, py, self.slot_size, self.slot_size],
            uv_bounds: [u_min, v_min, u_max, v_max],
        }
    }

    /// Calculates physical pixel coordinates and normalized UV bounds for a 64×64 entity slot.
    pub fn slot_info(slot_idx: u16) -> DynamicSlotInfo {
        let col = (slot_idx as u32) % DYNAMIC_SLOTS_PER_ROW;
        let row = (slot_idx as u32) / DYNAMIC_SLOTS_PER_ROW;
        let px = col * DYNAMIC_SLOT_SIZE;
        let py = row * DYNAMIC_SLOT_SIZE;

        let u_min = px as f32 / DYNAMIC_ATLAS_WIDTH as f32;
        let u_max = (px + DYNAMIC_SLOT_SIZE) as f32 / DYNAMIC_ATLAS_WIDTH as f32;
        let v_min = 1.0 - (py + DYNAMIC_SLOT_SIZE) as f32 / DYNAMIC_ATLAS_HEIGHT as f32;
        let v_max = 1.0 - py as f32 / DYNAMIC_ATLAS_HEIGHT as f32;

        DynamicSlotInfo {
            slot_index: slot_idx,
            col,
            row,
            pixel_rect: [px, py, DYNAMIC_SLOT_SIZE, DYNAMIC_SLOT_SIZE],
            uv_bounds: [u_min, v_min, u_max, v_max],
        }
    }

    /// Blits a raw RGBA pixel buffer matching this chunk's `slot_size` (or legacy 64×32 skin)
    /// directly into the allocated slot.
    pub fn blit_skin_rgba(
        &mut self,
        slot_idx: u16,
        skin_rgba: &[u8],
        skin_width: u32,
        skin_height: u32,
    ) -> Result<DynamicSlotInfo, TextureError> {
        let info = self.slot_info_for(slot_idx);

        let valid_dims = (skin_width == self.slot_size && skin_height == self.slot_size)
            || (self.slot_size == 64 && skin_width == 64 && skin_height == 32);
        if !valid_dims {
            return Err(TextureError::Baking(format!(
                "Invalid tile dimensions: {}x{} (expected {}x{})",
                skin_width, skin_height, self.slot_size, self.slot_size
            )));
        }

        let expected_len = (skin_width * skin_height * 4) as usize;
        if skin_rgba.len() < expected_len {
            return Err(TextureError::Baking(format!(
                "Tile RGBA buffer too small: expected {}, got {}",
                expected_len,
                skin_rgba.len()
            )));
        }

        let base_x = info.pixel_rect[0] as usize;
        let base_y = info.pixel_rect[1] as usize;
        let atlas_stride = (self.width * 4) as usize;
        let row_bytes = (skin_width * 4) as usize;

        for y in 0..(skin_height as usize) {
            let dst_offset = (base_y + y) * atlas_stride + base_x * 4;
            let src_offset = y * row_bytes;
            self.rgba_buffer[dst_offset..dst_offset + row_bytes]
                .copy_from_slice(&skin_rgba[src_offset..src_offset + row_bytes]);
        }

        // If legacy 64x32 skin, clear lower 32 rows (leaving transparent)
        if self.slot_size == 64 && skin_height == 32 {
            for y in 32..64 {
                let dst_offset = (base_y + y) * atlas_stride + base_x * 4;
                self.rgba_buffer[dst_offset..dst_offset + row_bytes].fill(0);
            }
        }

        Ok(info)
    }

    /// Decodes a PNG image from memory and blits it into the specified slot.
    pub fn blit_skin_png_bytes(
        &mut self,
        slot_idx: u16,
        png_bytes: &[u8],
    ) -> Result<DynamicSlotInfo, TextureError> {
        let dyn_img = image::load_from_memory(png_bytes).map_err(TextureError::Image)?;
        let rgba = dyn_img.to_rgba8();
        self.blit_skin_rgba(slot_idx, rgba.as_raw(), rgba.width(), rgba.height())
    }

    /// Associates an alias key with an already allocated slot or another key.
    pub fn add_alias(&mut self, alias_key: &str, target_key: &str) {
        if let Some(&slot_idx) = self.slot_map.get(target_key) {
            self.slot_map.insert(alias_key.to_string(), slot_idx);
        }
    }

    /// Convenience helper to allocate for primary hash, map aliases to that slot, and blit the skin PNG.
    pub fn add_skin_png_with_aliases(
        &mut self,
        primary_key: &str,
        aliases: &[&str],
        png_bytes: &[u8],
    ) -> Result<DynamicSlotInfo, TextureError> {
        let slot_idx = self.allocate_slot(primary_key);
        for &alias in aliases {
            if !alias.is_empty() {
                self.slot_map.insert(alias.to_string(), slot_idx);
            }
        }
        self.blit_skin_png_bytes(slot_idx, png_bytes)
    }

    /// Registers all currently allocated slots into the given `AtlasAddressMap`.
    pub fn register_to_address_map(&self, address_map: &mut AtlasAddressMap) {
        // Ensure the dynamic chunk meta is registered
        if !address_map
            .chunks
            .iter()
            .any(|c| c.chunk_id == self.chunk_id)
        {
            address_map.chunks.push(self.to_chunk_meta());
        }

        for (skin_key, &slot_idx) in &self.slot_map {
            let info = self.slot_info_for(slot_idx);
            let [px, py, pw, ph] = info.pixel_rect;
            let slot_alpha = crate::image::classify_rgba_rect_alpha_mode(
                &self.rgba_buffer,
                self.width,
                self.height,
                px,
                py,
                pw,
                ph,
            );
            let slot_avg_color = crate::image::average_rgba_rect_rgb_hex(
                &self.rgba_buffer,
                self.width,
                self.height,
                px,
                py,
                pw,
                ph,
            );
            let loc = AtlasSpriteLocation {
                chunk_id: self.chunk_id,
                category: self.category.clone(),
                is_animated: false,
                sprite_kind: SpriteKind::StaticAtlas,
                texture_id: 0,
                uv_bounds: info.uv_bounds,
                frame_0_uv_bounds: info.uv_bounds,
                local_uv_bounds: [0.0, 0.0, 1.0, 1.0],
                frame_uv_step: [0.0, 0.0],
                pixel_rect: info.pixel_rect,
                strip_pixel_rect: info.pixel_rect,
                frame_size: [self.slot_size, self.slot_size],
                frame_count: 1,
                animation: None,
                has_normal: false,
                has_specular: false,
                has_overlay: false,
                average_color: Some(slot_avg_color),
                is_opaque: slot_alpha == crate::atlas::SpriteAlphaMode::Opaque,
                alpha_mode: Some(slot_alpha),
                slot_index: Some(slot_idx),
            };

            let key_locs = mtk_resource::TextureKeyVariants::resource_locations_for_key(skin_key);

            for loc_key in key_locs {
                address_map.insert_with_source(
                    loc_key,
                    loc.clone(),
                    crate::atlas::AtlasKeySource::Dynamic,
                );
            }
        }
    }

    /// Produces AtlasChunkMeta representation for Blender DCC material binding.
    pub fn to_chunk_meta(&self) -> AtlasChunkMeta {
        let base_id = if self.chunk_id <= DYNAMIC_MAPS_CHUNK_END
            && self.chunk_id >= DEFAULT_DYNAMIC_MAPS_CHUNK_ID
        {
            DEFAULT_DYNAMIC_MAPS_CHUNK_ID
        } else {
            DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID
        };
        let category_chunk_index = (self.chunk_id.saturating_sub(base_id) + 1) as usize;
        let mut meta = AtlasChunkMeta {
            chunk_id: self.chunk_id,
            category: self.category.clone(),
            is_animated: false,
            category_chunk_index,
            width: self.width,
            height: self.height,
            has_normal: false,
            has_specular: false,
            has_overlay: false,
            has_orm: false,
            has_aux: false,
            has_tint: false,
            pbr: None,
            textures: Vec::new(),
        };
        meta.refresh_textures();
        meta
    }
}
