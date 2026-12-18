//! Application state for `mtk-selector` (selection, clear/preset, undo/redo, view mode, unknown blocks).

pub mod gizmo;
pub mod history;

use std::collections::{BTreeMap, BTreeSet};

use mtk_save::{LevelData, PlayerLocation};

use crate::protocol::{MeshingOptions, SelectionBox, SessionConfig, TargetContainer};
use crate::ui::i18n::Translations;
use gizmo::{ActiveDrag, GizmoHandle};
use history::{HistoryEntry, SelectionHistory};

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
    by_chunk: BTreeMap<(i32, i32), Vec<String>>,
    unique_states: BTreeSet<String>,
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

/// Active box-creation gesture (Yefira-aligned click-drag on terrain to create a new box).
#[derive(Debug, Clone, Copy)]
pub struct BoxCreateDrag {
    pub start_block: [i32; 3],
    pub current_block: [i32; 3],
    pub plane_y: f32,
}

impl BoxCreateDrag {
    pub fn preview_box(&self, dimension: &str) -> SelectionBox {
        SelectionBox::from_corners(dimension, self.start_block, self.current_block)
    }
}

/// Complete non-GPU state of the 3D selector application.
pub struct SelectorState {
    pub config: SessionConfig,
    pub tr: Translations,
    pub level_data: LevelData,
    pub dimensions: Vec<String>,
    pub players: Vec<PlayerLocation>,
    pub history: SelectionHistory,
    /// Currently active Minecraft dimension (persists even when selection is cleared).
    pub dimension: String,
    /// Committed active selection (`None` when cleared via `X`).
    pub selection: Option<SelectionBox>,
    /// Live drag preview box during Gizmo manipulation (rendered in Yefira lime green alongside committed cyan box).
    pub drag_preview: Option<SelectionBox>,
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
    pub loaded_tile_count: usize,
    pub near_tile_count: usize,
    pub host_busy: bool,
    pub status_message: String,
    /// Same-world Blender containers available for binding / updating.
    pub targets: Vec<TargetContainer>,
    /// Currently bound Blender container UUID (`None` = create a new container on Apply).
    pub bound_target_id: Option<String>,
    /// Active meshing & shading options for the bound container (or defaults when creating a new container).
    pub meshing_options: MeshingOptions,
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
        dimension: String,
        initial_selection: Option<SelectionBox>,
    ) -> Self {
        let is_nether = dimension == "the_nether";
        let tr = config
            .translation_file
            .as_deref()
            .map(Translations::load_file)
            .unwrap_or_default();
        let targets: Vec<TargetContainer> = config
            .targets
            .iter()
            .cloned()
            .map(|mut t| {
                t.meshing_options = t.meshing_options.normalized();
                t
            })
            .collect();
        let default_meshing = config.meshing_options.clone().normalized();
        let bound_target_id = config
            .active_target_id
            .clone()
            .filter(|id| targets.iter().any(|t| t.id == *id));
        let meshing_options = bound_target_id
            .as_deref()
            .and_then(|id| targets.iter().find(|t| t.id == id))
            .map(|t| t.meshing_options.clone())
            .unwrap_or(default_meshing);
        let init_entry = HistoryEntry::new(dimension.clone(), initial_selection);
        let selection = init_entry.selection.clone();
        let history = SelectionHistory::new(init_entry);
        Self {
            config,
            tr,
            level_data,
            dimensions,
            players,
            history,
            dimension,
            selection,
            drag_preview: None,
            view_mode: ViewMode::Perspective3D,
            y_clip_enabled: is_nether,
            y_clip_max: if is_nether { 120 } else { 320 },
            hovered_handle: None,
            hovered_block: None,
            active_drag: None,
            box_create: None,
            unknown_blocks: UnknownBlocksTracker::default(),
            show_unknown_popover: false,
            loaded_tile_count: 0,
            near_tile_count: 0,
            host_busy: false,
            status_message: String::new(),
            targets,
            bound_target_id,
            meshing_options,
            should_close: false,
            dimension_dirty: false,
        }
    }

    /// Returns the effective selection for Gizmo display (`drag_preview` during drag, otherwise `selection`).
    #[inline]
    pub fn effective_selection(&self) -> Option<&SelectionBox> {
        self.drag_preview.as_ref().or(self.selection.as_ref())
    }

    /// Commits the current `selection` and `dimension` into the Undo/Redo history stack.
    pub fn commit_selection(&mut self) -> bool {
        if let Some(ref mut sel) = self.selection {
            sel.dimension = self.dimension.clone();
            sel.normalize();
        }
        self.history.push(HistoryEntry::new(
            self.dimension.clone(),
            self.selection.clone(),
        ))
    }

    /// Replaces the active selection with `sel` and pushes an Undo entry.
    pub fn set_selection(&mut self, mut sel: SelectionBox) {
        let prev_dim = self.dimension.clone();
        sel.normalize();
        self.dimension = sel.dimension.clone();
        self.selection = Some(sel);
        self.drag_preview = None;
        self.active_drag = None;
        self.box_create = None;
        self.commit_selection();
        if self.dimension != prev_dim {
            self.on_dimension_changed();
        }
    }

    /// Yefira `X` action: clears the active selection (undoable via Ctrl+Z).
    pub fn clear_selection(&mut self) {
        self.active_drag = None;
        self.drag_preview = None;
        self.box_create = None;
        self.hovered_handle = None;
        if self.selection.is_some() {
            self.selection = None;
            self.commit_selection();
        }
    }

    /// Default preset action (`C` / button): creates the standard 49×49×49 box anchored at `anchor`
    /// matching initial world-open proportions (`[-24..+24, -8..+40, -24..+24]`).
    pub fn create_default_preset_box(&mut self, anchor: [i32; 3]) {
        let preset = SelectionBox::preset_default(self.dimension.clone(), anchor);
        self.set_selection(preset);
    }

    /// Cancels any in-progress gizmo drag or box creation without modifying the committed selection.
    pub fn cancel_active_gesture(&mut self) -> bool {
        let a = self.active_drag.take().is_some();
        let b = self.drag_preview.take().is_some();
        let c = self.box_create.take().is_some();
        a || b || c
    }

    /// Switches dimension, pushing a history entry and flagging the chunk stream to reload.
    pub fn switch_dimension(&mut self, new_dim: String) {
        if self.dimension == new_dim {
            return;
        }
        self.dimension = new_dim;
        if let Some(ref mut sel) = self.selection {
            sel.dimension = self.dimension.clone();
        }
        self.active_drag = None;
        self.drag_preview = None;
        self.box_create = None;
        self.commit_selection();
        self.on_dimension_changed();
    }

    fn on_dimension_changed(&mut self) {
        self.unknown_blocks.clear();
        self.dimension_dirty = true;
        if self.dimension == "the_nether" {
            self.y_clip_enabled = true;
            self.y_clip_max = 120;
        } else {
            self.y_clip_enabled = false;
            self.y_clip_max = 320;
        }
    }

    fn apply_history_entry(&mut self, entry: HistoryEntry) {
        let prev_dim = self.dimension.clone();
        self.dimension = entry.dimension;
        self.selection = entry.selection;
        self.drag_preview = None;
        self.active_drag = None;
        self.box_create = None;
        if self.dimension != prev_dim {
            self.on_dimension_changed();
        }
    }

    pub fn undo(&mut self) -> bool {
        if let Some(restored) = self.history.undo() {
            self.apply_history_entry(restored);
            return true;
        }
        false
    }

    pub fn redo(&mut self) -> bool {
        if let Some(restored) = self.history.redo() {
            self.apply_history_entry(restored);
            return true;
        }
        false
    }

    pub fn reset_selection(&mut self) -> bool {
        if let Some(restored) = self.history.reset_to_initial() {
            self.apply_history_entry(restored);
            return true;
        }
        false
    }

    /// Returns the currently bound Blender container target, if any.
    #[inline]
    pub fn bound_target(&self) -> Option<&TargetContainer> {
        let id = self.bound_target_id.as_deref()?;
        self.targets.iter().find(|t| t.id == id)
    }

    /// Reconciles an updated container list pushed from Blender.
    ///
    /// - If `active_target_id` is `Some(id)` and present in `targets`, binds to `id` (e.g. right after creating a new container).
    /// - If the previously bound container disappeared (deleted in Blender), automatically unbinds back to "New Container".
    pub fn update_targets(
        &mut self,
        targets: Vec<TargetContainer>,
        active_target_id: Option<String>,
    ) {
        self.targets = targets
            .into_iter()
            .map(|mut t| {
                t.meshing_options = t.meshing_options.normalized();
                t
            })
            .collect();
        if let Some(req_id) = active_target_id {
            if let Some(target) = self.targets.iter().find(|t| t.id == req_id).cloned() {
                self.bound_target_id = Some(req_id);
                self.meshing_options = target.meshing_options;
                return;
            }
        }
        if let Some(ref cur_id) = self.bound_target_id {
            if !self.targets.iter().any(|t| t.id == *cur_id) {
                self.bound_target_id = None;
                self.meshing_options = self.config.meshing_options.clone().normalized();
            }
        }
    }

    /// Switches target binding (`None` = create new container).
    ///
    /// - Selecting an existing container immediately switches the active viewport selection,
    ///   dimension, and per-container meshing options to that container (pushing onto Undo history
    ///   so `Ctrl+Z` can always recover the prior box) and returns `Some(sel)` so the camera frames it.
    /// - Switching to `+ New Container` (`None`) unbinds, restores host default meshing options, and
    ///   clears the active box (undoable) so the old bound container immediately becomes a gray reference
    ///   box without fighting the new selection.
    pub fn select_target(&mut self, target_id: Option<String>) -> Option<SelectionBox> {
        let valid_id = target_id.filter(|id| self.targets.iter().any(|t| t.id == *id));
        if valid_id == self.bound_target_id {
            return None;
        }
        self.bound_target_id = valid_id;
        if let Some(target) = self.bound_target().cloned() {
            self.meshing_options = target.meshing_options;
            let sel = SelectionBox::from_corners(target.dimension, target.min, target.max);
            self.set_selection(sel.clone());
            return Some(sel);
        }
        self.meshing_options = self.config.meshing_options.clone().normalized();
        self.clear_selection();
        None
    }

    /// Explicitly loads the currently bound container's `(dimension, min, max)` and meshing options
    /// into the active selection (pushing onto Undo history so `Ctrl+Z` can restore the previous box).
    pub fn load_bound_target_bounds(&mut self) -> Option<SelectionBox> {
        let target = self.bound_target()?.clone();
        self.meshing_options = target.meshing_options;
        let sel = SelectionBox::from_corners(target.dimension, target.min, target.max);
        self.set_selection(sel.clone());
        Some(sel)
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

    #[test]
    fn target_binding_state_machine_handles_create_rename_delete_and_bounds() {
        let opts_1 = MeshingOptions {
            region_chunks: 2,
            enable_ctm: false,
            ..Default::default()
        };
        let opts_2 = MeshingOptions {
            weld_mode: "per_vertex".to_string(),
            region_chunks: 8,
            enable_ao: false,
            ..Default::default()
        };
        let t1 = TargetContainer {
            id: "uuid-1".to_string(),
            name: "Castle".to_string(),
            dimension: "overworld".to_string(),
            min: [0, 60, 0],
            max: [31, 90, 31],
            meshing_options: opts_1.clone(),
        };
        let t2 = TargetContainer {
            id: "uuid-2".to_string(),
            name: "NetherHub".to_string(),
            dimension: "the_nether".to_string(),
            min: [-16, 40, -16],
            max: [16, 80, 16],
            meshing_options: opts_2.clone(),
        };
        let level = mtk_save::LevelData {
            level_name: "Test".to_string(),
            version_name: "1.21".to_string(),
            data_version: 4000,
            spawn: glam::IVec3::new(0, 64, 0),
            player: None,
            time: 0,
            day_time: 0,
            hardcore: false,
            game_type: 1,
        };
        let mut state = SelectorState::new(
            SessionConfig::default(),
            level,
            vec!["overworld".to_string(), "the_nether".to_string()],
            Vec::new(),
            "overworld".to_string(),
            Some(SelectionBox::from_corners(
                "overworld",
                [100, 64, 100],
                [115, 79, 115],
            )),
        );
        assert!(state.bound_target().is_none());

        // Host reports newly created container and auto-binds it with its meshing options.
        state.update_targets(vec![t1.clone()], Some("uuid-1".to_string()));
        assert_eq!(
            state.bound_target().map(|t| t.name.as_str()),
            Some("Castle")
        );
        assert_eq!(state.meshing_options, opts_1);

        // Switching target immediately loads that container's bounds, dimension, and meshing options
        // (and pushes onto Undo stack so Ctrl+Z can still recover the prior selection).
        state.update_targets(vec![t1.clone(), t2.clone()], None);
        let switched = state
            .select_target(Some("uuid-2".to_string()))
            .expect("auto-switch");
        assert_eq!(state.bound_target().map(|t| t.id.as_str()), Some("uuid-2"));
        assert_eq!(switched.dimension, "the_nether");
        assert_eq!(switched.min, [-16, 40, -16]);
        assert_eq!(state.meshing_options, opts_2);
        assert!(state.undo());
        assert_eq!(
            state.selection.as_ref().map(|s| s.min),
            Some([100, 64, 100])
        );

        // Unbinding back to "+ New Container" restores default meshing options and clears active box.
        assert!(state.select_target(None).is_none());
        assert!(state.bound_target().is_none());
        assert!(state.selection.is_none());
        assert_eq!(state.meshing_options, MeshingOptions::default());

        // Selecting container 1 loads its bounds and options.
        let loaded_1 = state
            .select_target(Some("uuid-1".to_string()))
            .expect("load t1");
        assert_eq!(loaded_1.min, [0, 60, 0]);
        assert_eq!(state.meshing_options, opts_1);

        // Rename in Blender updates display name without losing binding.
        let mut t1_renamed = t1.clone();
        t1_renamed.name = "Main_Castle".to_string();
        state.update_targets(vec![t1_renamed], None);
        assert_eq!(
            state.bound_target().map(|t| t.name.as_str()),
            Some("Main_Castle")
        );

        // Deleting the bound container in Blender automatically unbinds back to New Container.
        state.update_targets(vec![t2], None);
        assert!(state.bound_target().is_none());
        assert_eq!(state.meshing_options, MeshingOptions::default());
    }
}
