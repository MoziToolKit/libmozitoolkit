//! # Pure-Code Minecraft Debug World Generator
//!
//! Replaces legacy pre-baked voxel snapshots with dynamic, programmatic generation
//! matching vanilla Minecraft's canonical `DebugLevelSource` algorithm:
//! - All block states are brute-force enumerated from available resource packs (or built-ins).
//! - Arranged on an even grid at `y = 70` with 1-block spacing (`x = 2 * i + 1`, `z = 2 * j + 1`).
//! - Grid bounds are computed as `GRID_WIDTH = ceil(sqrt(N))`, `GRID_HEIGHT = ceil(N / GRID_WIDTH)`.
//! - Supports modded blocks out-of-the-box via `ResourcePackStack`.

#[cfg(feature = "serde")]
use std::collections::HashSet;
use std::path::Path;

use mtk_voxel_storage::{VoxelError, VoxelStorage};

/// Canonical Minecraft debug world block plane elevation.
pub const DEBUG_WORLD_Y: i32 = 70;

/// Returns true if the blockstate string represents any variant of air.
#[inline]
pub fn is_air_state(state: &str) -> bool {
    let name = state.split('[').next().unwrap_or(state);
    let short_name = name.strip_prefix("minecraft:").unwrap_or(name);
    matches!(short_name, "air" | "cave_air" | "void_air")
}

/// Pure-code generation of a canonical Minecraft debug world from an arbitrary slice of blockstate strings.
///
/// Implements the exact grid layout from vanilla Minecraft `DebugLevelSource`:
/// - `GRID_WIDTH = ceil(sqrt(N))`
/// - `GRID_HEIGHT = ceil(N / GRID_WIDTH)`
/// - Blocks are placed at `x = 2 * (index / GRID_WIDTH) + 1`, `y = 70`, `z = 2 * (index % GRID_WIDTH) + 1`
/// - Blocks are spaced 1 block apart in both X and Z directions.
/// - Air blocks are skipped.
/// - Dynamic bounds encompass the entire generated field.
pub fn create_debug_world_from_states<S: AsRef<str>>(
    states: &[S],
) -> Result<VoxelStorage, VoxelError> {
    let total = states.len();
    if total == 0 {
        return Err(VoxelError::MissingAssets(
            "Cannot generate debug world from an empty list of blockstates".into(),
        ));
    }

    let mut storage = VoxelStorage::new();
    let grid_width = (total as f32).sqrt().ceil() as i32;
    let grid_height = ((total as f32) / (grid_width as f32)).ceil() as i32;

    let max_x = (2 * grid_height + 1).max(1);
    let max_z = (2 * grid_width + 1).max(1);

    // Bounds encompass the generated blocks with boundary safety padding
    storage.set_bounds(0, 69, 0, max_x + 1, 3, max_z + 1);

    for (index, state_ref) in states.iter().enumerate() {
        let state_str = state_ref.as_ref();
        if is_air_state(state_str) {
            continue;
        }

        let i = (index as i32) / grid_width;
        let j = (index as i32) % grid_width;
        let x = 2 * i + 1;
        let y = DEBUG_WORLD_Y;
        let z = 2 * j + 1;

        storage.set_block(x, y, z, state_str, None);
    }

    storage.mark_all_sections_dirty();
    Ok(storage)
}

/// Pure-code generation of a canonical Minecraft debug world from a `ResourcePackStack`.
///
/// Scans all blockstate JSONs discovered across all active packs (including vanilla and any
/// loaded mods), enumerates all possible blockstate combinations, sorts them deterministically,
/// and lays them out into the canonical debug world grid.
///
/// # Gate
/// Strictly rejects execution if the pack stack does not contain a valid Minecraft Vanilla Client base pack.
pub fn create_debug_world_from_pack_stack(
    stack: &mtk_resource::ResourcePackStack,
) -> Result<VoxelStorage, VoxelError> {
    #[cfg(feature = "serde")]
    {
        if stack.is_empty() || !stack.has_vanilla_client_base() {
            return Err(VoxelError::MissingVanillaBasePack(
                "Cannot generate debug world: active resource pack stack must contain a valid Minecraft Vanilla Client base pack".into(),
            ));
        }

        let locs = stack.list_all_blockstate_locations();
        let mut all_states: Vec<String> = Vec::new();
        let mut seen = HashSet::new();

        for loc in &locs {
            let path = loc.to_asset_path("blockstates", "json");
            if let Some(bytes) = stack
                .open_asset_raw(&path)
                .map_err(|err| VoxelError::MissingAssets(err.to_string()))?
            {
                if let Ok(def) = serde_json::from_slice::<mtk_model::BlockStateDefinition>(&bytes) {
                    let states = def.enumerate_all_states(&loc.as_string());
                    for st in states {
                        if seen.insert(st.clone()) {
                            all_states.push(st);
                        }
                    }
                }
            }
        }

        if all_states.is_empty() {
            return Err(VoxelError::MissingAssets(
                "Cannot generate debug world: no blockstates discovered across resource pack stack"
                    .into(),
            ));
        }

        all_states.sort();
        create_debug_world_from_states(&all_states)
    }
    #[cfg(not(feature = "serde"))]
    {
        let _ = stack;
        Err(VoxelError::MissingAssets(
            "Cannot generate debug world from pack stack without the `serde` feature in mtk-voxel"
                .into(),
        ))
    }
}

/// Pure-code generation of a canonical Minecraft debug world from a `BakedModelDatabase`.
///
/// Takes all pre-baked blockstate keys already present in the database, sorts them
/// deterministically, and arranges them in the canonical debug world grid.
///
/// # Gate
/// Strictly rejects execution if the model database is empty.
pub fn create_debug_world_from_model_db(
    db: &mtk_model::BakedModelDatabase,
) -> Result<VoxelStorage, VoxelError> {
    if db.is_empty() {
        return Err(VoxelError::MissingAssets(
            "Cannot generate debug world: baked model database is empty".into(),
        ));
    }
    let mut states: Vec<String> = db
        .keys()
        .filter(|k| !k.starts_with("item/") && !k.contains(":item/"))
        .cloned()
        .collect();
    states.sort();
    create_debug_world_from_states(&states)
}

/// Pure-code generation of a canonical Minecraft debug world from an unpack/resource directory.
pub fn create_debug_world_from_dir(path: impl AsRef<Path>) -> Result<VoxelStorage, VoxelError> {
    let p = path.as_ref();
    if !p.exists() || !p.is_dir() {
        return Err(VoxelError::MalformedSnapshot(format!(
            "Directory does not exist or is not a directory: {}",
            p.display()
        )));
    }
    let mut stack = mtk_resource::ResourcePackStack::new();
    let pack = mtk_resource::DirectoryPack::new("DirectoryPack", p);
    stack.append_pack(Box::new(pack));
    create_debug_world_from_pack_stack(&stack)
}
