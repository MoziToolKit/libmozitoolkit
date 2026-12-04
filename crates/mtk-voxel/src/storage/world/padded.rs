use glam::IVec3;

use super::container::VoxelStorage;
use crate::storage::{PaddedVoxelArray, SectionStorage};

impl VoxelStorage {
    /// Builds a 18x18x18 padded array for a target section coordinate.
    pub fn get_section_padded_array(&self, coord: IVec3) -> PaddedVoxelArray {
        let default_sec = SectionStorage::new(coord);
        let sec = self.sections.get(&coord).unwrap_or(&default_sec);

        let sec_wx = coord.x * 16;
        let sec_wy = coord.y * 16;
        let sec_wz = coord.z * 16;

        // Pre-lookup the 27 neighborhood sections to avoid 1,736 HashMap queries
        let mut neighbors = [None; 27];
        for dx in -1i32..=1 {
            for dy in -1i32..=1 {
                for dz in -1i32..=1 {
                    let n_coord = IVec3::new(coord.x + dx, coord.y + dy, coord.z + dz);
                    let idx = ((dx + 1) * 9 + (dy + 1) * 3 + (dz + 1)) as usize;
                    neighbors[idx] = self.sections.get(&n_coord);
                }
            }
        }

        let has_bounds = self.has_explicit_bounds;
        let mut padded = sec.build_padded_array(|lx, ly, lz| {
            if has_bounds && !self.contains(sec_wx + lx, sec_wy + ly, sec_wz + lz) {
                return "minecraft:air";
            }
            let dx = if lx < 0 {
                -1
            } else if lx >= 16 {
                1
            } else {
                0
            };
            let dy = if ly < 0 {
                -1
            } else if ly >= 16 {
                1
            } else {
                0
            };
            let dz = if lz < 0 {
                -1
            } else if lz >= 16 {
                1
            } else {
                0
            };
            let n_idx = ((dx + 1) * 9 + (dy + 1) * 3 + (dz + 1)) as usize;

            if let Some(n_sec) = neighbors[n_idx] {
                let local_x = (lx & 15) as usize;
                let local_y = (ly & 15) as usize;
                let local_z = (lz & 15) as usize;
                n_sec.get_local_state(local_x, local_y, local_z)
            } else {
                "minecraft:air"
            }
        });

        if self.has_explicit_bounds {
            for lx in 0..16 {
                let wx = sec_wx + lx as i32;
                for ly in 0..16 {
                    let wy = sec_wy + ly as i32;
                    for lz in 0..16 {
                        let wz = sec_wz + lz as i32;
                        if !self.contains(wx, wy, wz) {
                            let p_idx = (lx + 1) * 324 + (ly + 1) * 18 + (lz + 1);
                            padded.padded_voxels[p_idx] = 0;
                        }
                    }
                }
            }

            if !padded.block_entities.is_empty() {
                padded.block_entities.retain(|&local_idx, _| {
                    let lx = ((local_idx >> 8) & 15) as i32;
                    let ly = ((local_idx >> 4) & 15) as i32;
                    let lz = (local_idx & 15) as i32;
                    self.contains(sec_wx + lx, sec_wy + ly, sec_wz + lz)
                });
            }

            if !padded.static_entities.is_empty() {
                padded
                    .static_entities
                    .retain(|e| self.contains(e.block_pos[0], e.block_pos[1], e.block_pos[2]));
            }
        }

        let has_biomes = sec.biomes.is_some()
            || self.primary_biome.is_some()
            || !self.biome_column_map.is_empty();

        if !padded.is_empty && has_biomes {
            let (min_x, _, min_z, size_x, _, size_z) = self.get_bounds();
            let has_bounds = size_x > 0 && size_z > 0;
            let min_bound_x = min_x;
            let max_bound_x = min_x + size_x - 1;
            let min_bound_z = min_z;
            let max_bound_z = min_z + size_z - 1;

            // Sample queries must never escape the active selection: an unclamped read
            // would pick up placeholder/out-of-selection biome data at section borders.
            let clamp_x = |bx: i32| -> i32 {
                if has_bounds {
                    bx.clamp(min_bound_x, max_bound_x)
                } else {
                    bx
                }
            };
            let clamp_z = |bz: i32| -> i32 {
                if has_bounds {
                    bz.clamp(min_bound_z, max_bound_z)
                } else {
                    bz
                }
            };

            let is_3d = sec.biomes.as_ref().is_some_and(|b| b.varies_vertically());

            // Column order is the wire order the mesher expects: (qy ->) lx -> lz.
            // Each entry carries the y that column samples, so columns sharing a y share one
            // 20x20 pre-sampled neighborhood instead of re-running the 5x5 kernel through
            // `get_biome` 25 times each.
            let mut columns: Vec<(usize, usize, i32)> = Vec::with_capacity(1024);
            if is_3d {
                for qy in 0..4 {
                    let sample_y = sec_wy + (qy * 4) + 2;
                    for lx in 0..16 {
                        for lz in 0..16 {
                            columns.push((lx, lz, sample_y));
                        }
                    }
                }
            } else {
                let mid_y = sec_wy + 8;
                for lx in 0..16 {
                    for lz in 0..16 {
                        // Prefer block height in this column if non-air block exists, else mid_y
                        let mut sample_y = mid_y;
                        for ly in (0..16).rev() {
                            let state = sec.get_local_state(lx, ly, lz);
                            if state != "minecraft:air" && !state.starts_with("minecraft:air") {
                                sample_y = sec_wy + ly as i32;
                                break;
                            }
                        }
                        columns.push((lx, lz, sample_y));
                    }
                }
            }

            let mut biome_cols: Vec<crate::biome::SmoothedBiomeColumn> =
                vec![crate::biome::SmoothedBiomeColumn::default(); columns.len()];

            // Group by sample y (stable order keeps behaviour identical for ties).
            let mut by_y: Vec<usize> = (0..columns.len()).collect();
            by_y.sort_by_key(|&index| columns[index].2);

            // Kernel radius 2 means a 16-column section needs a 20x20 neighborhood.
            const GRID: usize = 16 + 2 * 2;
            let mut grid: Vec<&str> = Vec::with_capacity(GRID * GRID);
            let mut scratch = crate::biome::BiomeTintScratch::new();
            let mut biome_name_palette: Vec<String> = Vec::new();
            let mut biome_name_indices = vec![0u16; columns.len()];

            let mut group_start = 0;
            while group_start < by_y.len() {
                let sample_y = columns[by_y[group_start]].2;
                let mut group_end = group_start;
                while group_end < by_y.len() && columns[by_y[group_end]].2 == sample_y {
                    group_end += 1;
                }

                grid.clear();
                for gz in 0..GRID {
                    let wz = sec_wz - 2 + gz as i32;
                    let cz = clamp_z(wz);
                    for gx in 0..GRID {
                        let wx = sec_wx - 2 + gx as i32;
                        grid.push(self.get_biome(clamp_x(wx), sample_y, cz));
                    }
                }
                scratch.clear();

                for &index in &by_y[group_start..group_end] {
                    let (lx, lz, _) = columns[index];
                    let center_biome = grid[(lz + 2) * GRID + (lx + 2)];
                    let pal_idx = match biome_name_palette.iter().position(|b| b == center_biome) {
                        Some(i) => i as u16,
                        None => {
                            let i = biome_name_palette.len() as u16;
                            biome_name_palette.push(center_biome.to_string());
                            i
                        }
                    };
                    biome_name_indices[index] = pal_idx;

                    let mut sums = crate::biome::BiomeColumnSums::default();
                    for &(dx, dz, weight) in crate::biome::BIOME_KERNEL_R2 {
                        let gx = (lx as i32 + dx + 2) as usize;
                        let gz = (lz as i32 + dz + 2) as usize;
                        sums.accumulate(
                            &mut scratch,
                            grid[gz * GRID + gx],
                            sec_wx + lx as i32 + dx,
                            sec_wz + lz as i32 + dz,
                            weight,
                        );
                    }
                    biome_cols[index] = sums.finish();
                }

                group_start = group_end;
            }

            padded.biome_data = Some(biome_cols);
            padded.biome_column_names = Some((biome_name_palette, biome_name_indices));
        }

        padded
    }
}
