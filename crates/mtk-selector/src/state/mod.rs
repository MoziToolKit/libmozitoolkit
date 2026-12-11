//! Application state for `mtk-selector` (selection, undo/redo, view mode, unknown blocks).

pub mod gizmo;
pub mod history;

use std::collections::{BTreeMap, BTreeSet};

use mtk_save::{LevelData, PlayerLocation};

use crate::protocol::{SelectionBox, SessionConfig};
use gizmo::{ActiveDrag, GizmoHandle};
use history::SelectionHistory;

/// Viewport projection / surface visualization mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    /// Full 3D perspective orbit/fly viewport.
    Perspective3D,
    /// Orthographic top-down view with `+Y` surface-only face culling.
    TopDownOrtho,
}

/// Tracks unknown blockstates encountered across currently loaded chunks.
#[derive(Debug, Clone, Default)]
pub struct UnknownBlocksTracker {
    /// Per-chunk map of unknown blockstate names so evicted chunks can be pruned cleanly.
    by_chunk: BTreeMap<(i32, i32), Vec<String>>,
    /// Deduplicated set of all currently visible unknown blockstates.
    unique_states: BTreeSet<String>,
    /// Grouped namespace counts for concise status bar tooltips.
    by_namespace: BTreeMap<String, usize>,
}

impl UnknownBlocksTracker {
    pub fn record_chunk(&mut self, cx: i32, cz: i32, unknown_states: Vec<String>) {
        if unknown_states.is_empty() {
            if self.by_chunk.remove(&(cx, cz)).is_some() {
                self.rebuild_summary();
            }
            return;
        }
        self.by_chunk.insert((cx, cz), unknown_states);
        self.rebuild_summary();
    }

    pub fn remove_chunk(&mut self, cx: i32, cz: i32) {
        if self.by_chunk.remove(&(cx, cz)).is_some() {
            self.rebuild_summary();
        }
    }

    pub fn clear(&mut self) {
        self.by_chunk.clear();
        self.unique_states.clear();
        self.by_namespace.clear();
    }

    #[inline]
    pub fn has_unknown(&self) -> bool {
        !self.unique_states.is_empty()
    }

    #[inline]
    pub fn unique_count(&self) -> usize {
        self.unique_states.len()
    }

    #[inline]
    pub fn unique_states(&self) -> &BTreeSet<String> {
        &self.unique_states
    }

    #[inline]
    pub fn namespaces(&self) -> &BTreeMap<String, usize> {
        &self.by_namespace
    }

    fn rebuild_summary(&mut self) {
        self.unique_states.clear();
        self.by_namespace.clear();
        for list in self.by_chunk.values() {
            for state in list {
                if self.unique_states.insert(state.clone()) {
                    let ns = state
                        .split_once(':')
                        .map(|(n, _)| n)
                        .unwrap_or("minecraft")
                        .to_string();
                    *self.by_namespace.entry(ns).or_insert(0) += 1;
                }
            }
        }
    }
}

/// Active box-creation gesture (click-drag on terrain / plane to create a brand new box).
#[derive(Debug, Clone, Copy)]
pub struct BoxCreateDrag {
    pub start_block: [i32; 3],
    pub current_block: [i32; 3],
    pub plane_y: f32,
}

/// Complete non-GPU state of the 3D selector application.
pub struct SelectorState {
    pub config: SessionConfig,
    pub level_data: LevelData,
    pub dimensions: Vec<String>,
    pub players: Vec<PlayerLocation>,
    pub history: SelectionHistory,
    /// Live working selection (equals `history.current()` when not actively dragging).
    pub selection: SelectionBox,
    pub view_mode: ViewMode,
    /// Optional Y-axis ceiling clip (culls geometry above `y_clip_max`, essential for Nether/caves).
    pub y_clip_enabled: bool,
    pub y_clip_max: i32,
    pub hovered_handle: Option<GizmoHandle>,
    pub hovered_block: Option<[i32; 3]>,
    pub active_drag: Option<ActiveDrag>,
    pub box_create: Option<BoxCreateDrag>,
    pub unknown_blocks: UnknownBlocksTracker,
    pub show_unknown_popover: bool,
    pub loaded_chunk_count: usize,
    pub host_busy: bool,
    pub status_message: String,
    pub should_close: bool,
    /// Set when the dimension changes so the chunk stream reloads the new dimension.
    pub dimension_dirty: bool,
}

impl SelectorState {
    pub fn new(
        config: SessionConfig,
        level_data: LevelData,
        dimensions: Vec<String>,
        players: Vec<PlayerLocation>,
        initial_selection: SelectionBox,
    ) -> Self {
        let is_nether = initial_selection.dimension == "the_nether";
        let history = SelectionHistory::new(initial_selection.clone());
        Self {
            config,
            level_data,
            dimensions,
            players,
            history,
            selection: initial_selection,
            view_mode: ViewMode::Perspective3D,
            y_clip_enabled: is_nether,
            y_clip_max: if is_nether { 120 } else { 320 },
            hovered_handle: None,
            hovered_block: None,
            active_drag: None,
            box_create: None,
            unknown_blocks: UnknownBlocksTracker::default(),
            show_unknown_popover: false,
            loaded_chunk_count: 0,
            host_busy: false,
            status_message: String::new(),
            should_close: false,
            dimension_dirty: false,
        }
    }

    /// Commits the current `selection` into the Undo/Redo history stack.
    pub fn commit_selection(&mut self) -> bool {
        self.selection.normalize();
        self.history.push(self.selection.clone())
    }

    /// Switches dimension, pushing a history entry and flagging the chunk stream to reload.
    pub fn switch_dimension(&mut self, new_dim: String) {
        if self.selection.dimension == new_dim {
            return;
        }
        self.selection.dimension = new_dim.clone();
        self.commit_selection();
        self.unknown_blocks.clear();
        self.dimension_dirty = true;
        if new_dim == "the_nether" {
            self.y_clip_enabled = true;
            self.y_clip_max = 120;
        } else {
            self.y_clip_enabled = false;
            self.y_clip_max = 320;
        }
    }

    pub fn undo(&mut self) -> bool {
        let prev_dim = self.selection.dimension.clone();
        if let Some(restored) = self.history.undo() {
            if restored.dimension != prev_dim {
                self.unknown_blocks.clear();
                self.dimension_dirty = true;
            }
            self.selection = restored;
            return true;
        }
        false
    }

    pub fn redo(&mut self) -> bool {
        let prev_dim = self.selection.dimension.clone();
        if let Some(restored) = self.history.redo() {
            if restored.dimension != prev_dim {
                self.unknown_blocks.clear();
                self.dimension_dirty = true;
            }
            self.selection = restored;
            return true;
        }
        false
    }

    pub fn reset_selection(&mut self) -> bool {
        let prev_dim = self.selection.dimension.clone();
        if let Some(restored) = self.history.reset_to_initial() {
            if restored.dimension != prev_dim {
                self.unknown_blocks.clear();
                self.dimension_dirty = true;
            }
            self.selection = restored;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_blocks_tracker_deduplicates_and_prunes_chunks() {
        let mut tracker = UnknownBlocksTracker::default();
        assert!(!tracker.has_unknown());

        tracker.record_chunk(
            0,
            0,
            vec![
                "create:cogwheel[axis=y]".to_string(),
                "create:brass_casing".to_string(),
            ],
        );
        tracker.record_chunk(
            1,
            0,
            vec![
                "create:cogwheel[axis=y]".to_string(),
                "botania:livingrock".to_string(),
            ],
        );

        assert!(tracker.has_unknown());
        assert_eq!(tracker.unique_count(), 3);
        assert_eq!(tracker.namespaces().get("create"), Some(&2));
        assert_eq!(tracker.namespaces().get("botania"), Some(&1));

        tracker.remove_chunk(1, 0);
        assert_eq!(tracker.unique_count(), 2);
        assert!(!tracker.namespaces().contains_key("botania"));
    }
}
