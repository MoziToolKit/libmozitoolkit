#![forbid(unsafe_code)]
//! # Generic 2D & 1D Greedy Meshing Engine
//!
//! Provides high-performance, deterministic rectangular greedy merging for 2D binary masks,
//! 2D paletted/attribute grids, and 1D outline spans.
//!
//! Widely consumed by:
//! - 2D Extruded Item Model Bakers (`mtk-model::item`) to drastically reduce quad counts
//!   for front, back, and perimeter side walls;
//! - Voxel scene slice meshing and coplanar block surface merges (`mtk-voxel`).

use alloc::vec;
use alloc::vec::Vec;

/// A merged 2D integer rectangle with top-left origin `(x, y)` and dimensions `(w, h)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GreedyRect {
    /// Column start index (0-based, horizontal).
    pub x: u32,
    /// Row start index (0-based, vertical).
    pub y: u32,
    /// Width in cells (horizontal span >= 1).
    pub w: u32,
    /// Height in cells (vertical span >= 1).
    pub h: u32,
}

impl GreedyRect {
    /// Creates a new greedy rectangle.
    #[inline]
    pub const fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    /// Area in cells.
    #[inline]
    pub const fn area(&self) -> u32 {
        self.w * self.h
    }
}

/// Merges a 2D binary mask (`true` = solid, `false` = empty) into a minimal disjoint set of `GreedyRect`s.
///
/// * `mask`: Row-major flat array of length `(width * height)`.
/// * `width`: Grid width in cells.
/// * `height`: Grid height in cells.
pub fn greedy_mesh_2d_mask(mask: &[bool], width: u32, height: u32) -> Vec<GreedyRect> {
    let total = (width as usize) * (height as usize);
    if total == 0 || mask.len() < total {
        return Vec::new();
    }

    let mut visited = vec![false; total];
    let mut rects = Vec::new();

    let w_usize = width as usize;
    let h_usize = height as usize;

    for y in 0..h_usize {
        for x in 0..w_usize {
            let idx = y * w_usize + x;
            if visited[idx] || !mask[idx] {
                continue;
            }

            // 1. Extend horizontally as far as possible
            let mut rect_w = 1;
            while x + rect_w < w_usize {
                let next_idx = y * w_usize + (x + rect_w);
                if !visited[next_idx] && mask[next_idx] {
                    rect_w += 1;
                } else {
                    break;
                }
            }

            // 2. Extend vertically as far as the entire row interval [x .. x + rect_w] is uniform and unvisited
            let mut rect_h = 1;
            'vertical: while y + rect_h < h_usize {
                let row_start = (y + rect_h) * w_usize + x;
                for col in 0..rect_w {
                    let check_idx = row_start + col;
                    if visited[check_idx] || !mask[check_idx] {
                        break 'vertical;
                    }
                }
                rect_h += 1;
            }

            // 3. Mark the whole rectangular region as visited
            for dy in 0..rect_h {
                let row_start = (y + dy) * w_usize + x;
                for dx in 0..rect_w {
                    visited[row_start + dx] = true;
                }
            }

            rects.push(GreedyRect::new(
                x as u32,
                y as u32,
                rect_w as u32,
                rect_h as u32,
            ));
        }
    }

    rects
}

/// Merges a 2D paletted or attribute-bearing grid into disjoint rectangular patches with uniform value.
///
/// Empty cells (`None`) are skipped.
pub fn greedy_mesh_2d_values<T: Eq + Clone>(
    grid: &[Option<T>],
    width: u32,
    height: u32,
) -> Vec<(GreedyRect, T)> {
    let total = (width as usize) * (height as usize);
    if total == 0 || grid.len() < total {
        return Vec::new();
    }

    let mut visited = vec![false; total];
    let mut rects = Vec::new();

    let w_usize = width as usize;
    let h_usize = height as usize;

    for y in 0..h_usize {
        for x in 0..w_usize {
            let idx = y * w_usize + x;
            if visited[idx] {
                continue;
            }
            let target_val = match &grid[idx] {
                Some(v) => v,
                None => continue,
            };

            // 1. Extend horizontally
            let mut rect_w = 1;
            while x + rect_w < w_usize {
                let next_idx = y * w_usize + (x + rect_w);
                if !visited[next_idx] {
                    if let Some(val) = &grid[next_idx] {
                        if val == target_val {
                            rect_w += 1;
                            continue;
                        }
                    }
                }
                break;
            }

            // 2. Extend vertically
            let mut rect_h = 1;
            'vertical: while y + rect_h < h_usize {
                let row_start = (y + rect_h) * w_usize + x;
                for col in 0..rect_w {
                    let check_idx = row_start + col;
                    if visited[check_idx] {
                        break 'vertical;
                    }
                    match &grid[check_idx] {
                        Some(val) if val == target_val => {}
                        _ => break 'vertical,
                    }
                }
                rect_h += 1;
            }

            // 3. Mark region visited
            for dy in 0..rect_h {
                let row_start = (y + dy) * w_usize + x;
                for dx in 0..rect_w {
                    visited[row_start + dx] = true;
                }
            }

            rects.push((
                GreedyRect::new(x as u32, y as u32, rect_w as u32, rect_h as u32),
                target_val.clone(),
            ));
        }
    }

    rects
}

/// Merges a 1D binary mask into continuous spans of `true` values.
///
/// Returns a list of `(start_index, length)` pairs.
#[inline]
pub fn greedy_span_1d(mask: &[bool]) -> Vec<(u32, u32)> {
    let mut spans = Vec::new();
    let mut i = 0;
    let len = mask.len();

    while i < len {
        if mask[i] {
            let start = i;
            while i < len && mask[i] {
                i += 1;
            }
            spans.push((start as u32, (i - start) as u32));
        } else {
            i += 1;
        }
    }

    spans
}
