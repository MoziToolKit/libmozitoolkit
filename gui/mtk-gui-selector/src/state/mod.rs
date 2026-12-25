//! Application state for `mtk-gui selector` (selection, clear/preset, undo/redo, view mode, unknown blocks).

pub mod gizmo;
pub mod history;

use std::collections::{BTreeMap, BTreeSet};

use mtk_save::{LevelData, PlayerLocation};

use crate::protocol::{
    AnchorSyncState, MeshingOptions, SelectionBox, SelectorMessage, SessionConfig, TargetContainer,
};
use gizmo::{ActiveDrag, AnchorDrag, AnchorHandle, GizmoHandle};
use history::{HistoryEntry, SelectionHistory};
use mtk_gui_core::Translations;

/// Viewport projection / surface visualization mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    /// Full 3D perspective orbit/fly viewport.
    Perspective3D,
    /// Orthographic top-down view with `+Y` surface-only face culling.
    TopDownOrtho,
}

/// Non-blocking startup/hot-reload progress overlay state displayed inside the central 3D viewport.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewportLoadingState {
    pub fraction: f32,
    pub stage_key: &'static str,
    pub stage_fallback: &'static str,
    pub detail: String,
    pub error: Option<String>,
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

/// Comparable snapshot of the local editable draft used to detect real local changes
/// and suppress echo loops when applying host-pushed `StateSync` updates.
#[derive(Debug, Clone, PartialEq)]
struct LocalDraftSnapshot {
    target_id: Option<String>,
    dimension: String,
    min: Option<[i32; 3]>,
    max: Option<[i32; 3]>,
    meshing_options: MeshingOptions,
    anchor: AnchorSyncState,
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
    pub hovered_anchor_handle: Option<AnchorHandle>,
    pub hovered_block: Option<[i32; 3]>,
    pub active_drag: Option<ActiveDrag>,
    pub active_anchor_drag: Option<AnchorDrag>,
    pub box_create: Option<BoxCreateDrag>,
    /// Show the interactive 3D World Anchor Gizmo in the viewport.
    pub show_anchor_gizmo: bool,
    /// Passed to `CommitAnchor`: keeps meshes visually stationary and inverse-compensates children.
    pub compensate_in_place: bool,
    /// Whether the right-hand inspector sidebar is currently expanded (`N` hotkey / header button).
    pub sidebar_open: bool,
    pub unknown_blocks: UnknownBlocksTracker,
    pub show_unknown_popover: bool,
    pub loaded_tile_count: usize,
    pub near_tile_count: usize,
    /// Active background world/asset bootstrap or hot-reload progress shown over the 3D viewport.
    pub loading: Option<ViewportLoadingState>,
    pub host_busy: bool,
    pub status_message: String,
    /// Same-world Blender containers available for binding / updating.
    pub targets: Vec<TargetContainer>,
    /// Currently bound Blender container UUID (`None` = create a new container on Apply).
    pub bound_target_id: Option<String>,
    /// Active meshing & shading options for the bound container (or defaults when creating a new container).
    pub meshing_options: MeshingOptions,
    /// Live world-anchor state for the bound container (locked + preview edit state).
    pub anchor: AnchorSyncState,
    /// Last applied host `StateSync` revision (drops stale out-of-order updates).
    last_host_revision: u64,
    /// Monotonic outgoing revision counter for `SelectorMessage::DraftUpdated`.
    local_draft_revision: u64,
    /// Last synced/emitted snapshot used to suppress echo loops.
    last_synced_draft: Option<LocalDraftSnapshot>,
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
                t.anchor = t.anchor.normalized();
                t
            })
            .collect();
        let default_meshing = config.meshing_options.clone().normalized();
        let bound_target_id = config
            .active_target_id
            .clone()
            .filter(|id| targets.iter().any(|t| t.id == *id));
        let (meshing_options, anchor) = bound_target_id
            .as_deref()
            .and_then(|id| targets.iter().find(|t| t.id == id))
            .map(|t| (t.meshing_options.clone(), t.anchor.clone()))
            .unwrap_or((default_meshing, AnchorSyncState::default()));
        let init_entry = HistoryEntry::new(dimension.clone(), initial_selection);
        let selection = init_entry.selection.clone();
        let history = SelectionHistory::new(init_entry);
        let mut state = Self {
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
            hovered_anchor_handle: None,
            hovered_block: None,
            active_drag: None,
            active_anchor_drag: None,
            box_create: None,
            show_anchor_gizmo: true,
            compensate_in_place: true,
            sidebar_open: true,
            unknown_blocks: UnknownBlocksTracker::default(),
            show_unknown_popover: false,
            loaded_tile_count: 0,
            near_tile_count: 0,
            loading: None,
            host_busy: false,
            status_message: String::new(),
            targets,
            bound_target_id,
            meshing_options,
            anchor,
            last_host_revision: 0,
            local_draft_revision: 0,
            last_synced_draft: None,
            should_close: false,
            dimension_dirty: false,
        };
        state.sync_emitted_draft_baseline();
        state
    }

    /// Applies world metadata loaded asynchronously off the main thread without disturbing user edits.
    pub fn apply_loaded_world_metadata(
        &mut self,
        level_data: LevelData,
        dimensions: Vec<String>,
        players: Vec<PlayerLocation>,
    ) {
        self.level_data = level_data;
        if !dimensions.is_empty() {
            self.dimensions = dimensions;
        }
        self.players = players;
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

    /// Cancels any in-progress gizmo drag, anchor drag, or box creation without losing state.
    pub fn cancel_active_gesture(&mut self) -> bool {
        let a = self.active_drag.take().is_some();
        let b = self.drag_preview.take().is_some();
        let c = self.box_create.take().is_some();
        let d = if let Some(ad) = self.active_anchor_drag.take() {
            if self.bound_target_id.is_some() {
                if ad.was_editing {
                    self.anchor.editing = true;
                    self.anchor.preview_anchor = Some(ad.initial_anchor);
                } else {
                    self.anchor.editing = false;
                    self.anchor.preview_anchor = None;
                }
                self.meshing_options.origin_anchor = ad.initial_anchor;
            } else {
                self.meshing_options.origin_anchor = ad.initial_anchor;
            }
            true
        } else {
            false
        };
        a || b || c || d
    }

    /// Computes the exact Minecraft bottom-center coordinate for the current selection box
    /// (aligned with `mtk-voxel` `OriginAnchor::resolve`).
    #[inline]
    pub fn selection_bottom_center(&self) -> Option<[f32; 3]> {
        let sel = self.effective_selection()?;
        Some([
            ((sel.min[0] + sel.max[0] + 1) as f32) * 0.5,
            sel.min[1] as f32,
            ((sel.min[2] + sel.max[2] + 1) as f32) * 0.5,
        ])
    }

    /// Returns the effective Minecraft world coordinate `[X, Y, Z]` currently represented by the
    /// 3D World Anchor Gizmo (preview anchor when editing, locked anchor for bound containers,
    /// or creation-time `origin_mode` resolution for `+ New Container`).
    pub fn effective_anchor_mc(&self) -> Option<[f32; 3]> {
        if self.bound_target_id.is_some() {
            if self.anchor.editing {
                if let Some(p) = self.anchor.preview_anchor {
                    return Some(p);
                }
            }
            if let Some(l) = self.anchor.locked_anchor {
                return Some(l);
            }
            return self.selection_bottom_center();
        }
        match self.meshing_options.origin_mode.as_str() {
            "world_origin" => Some([0.0, 0.0, 0.0]),
            "manual" => Some(self.meshing_options.origin_anchor),
            _ => self.selection_bottom_center(),
        }
    }

    /// Updates the live anchor coordinate from a 3D Gizmo drag, HUD input, or preset button.
    pub fn set_live_anchor_mc(&mut self, pos: [f32; 3]) {
        let clean = [
            if pos[0].is_finite() { pos[0] } else { 0.0 },
            if pos[1].is_finite() { pos[1] } else { 0.0 },
            if pos[2].is_finite() { pos[2] } else { 0.0 },
        ];
        if self.bound_target_id.is_some() {
            self.anchor.editing = true;
            self.anchor.preview_anchor = Some(clean);
            self.meshing_options.origin_mode = "manual".to_string();
            self.meshing_options.origin_anchor = clean;
        } else {
            self.meshing_options.origin_mode = "manual".to_string();
            self.meshing_options.origin_anchor = clean;
        }
    }

    /// Cancels interactive anchor preview editing for the bound container, restoring its locked anchor.
    pub fn cancel_anchor_edit(&mut self) {
        self.active_anchor_drag = None;
        self.anchor.editing = false;
        self.anchor.preview_anchor = None;
        if let Some(locked) = self.anchor.locked_anchor {
            self.meshing_options.origin_mode = "manual".to_string();
            self.meshing_options.origin_anchor = locked;
        }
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

    fn current_draft_snapshot(&self) -> LocalDraftSnapshot {
        let eff = self.effective_selection();
        LocalDraftSnapshot {
            target_id: self.bound_target_id.clone(),
            dimension: self.dimension.clone(),
            min: eff.map(|s| s.min),
            max: eff.map(|s| s.max),
            meshing_options: self.meshing_options.clone().normalized(),
            anchor: self.anchor.clone().normalized(),
        }
    }

    /// Snapshots the current local state as already synced with the host so host-originated
    /// updates or target switches never echo back as `SelectorMessage::DraftUpdated`.
    pub fn sync_emitted_draft_baseline(&mut self) {
        self.last_synced_draft = Some(self.current_draft_snapshot());
    }

    /// Returns a `SelectorMessage::DraftUpdated` whenever local settings, selection bounds,
    /// dimension, or anchor state diverged from the last synced baseline.
    pub fn take_outgoing_draft_update(&mut self) -> Option<SelectorMessage> {
        let snap = self.current_draft_snapshot();
        if self.last_synced_draft.as_ref() == Some(&snap) {
            return None;
        }
        self.local_draft_revision = self.local_draft_revision.saturating_add(1);
        self.last_synced_draft = Some(snap.clone());
        Some(SelectorMessage::DraftUpdated {
            revision: self.local_draft_revision,
            target_id: snap.target_id,
            dimension: snap.dimension,
            min: snap.min,
            max: snap.max,
            meshing_options: snap.meshing_options,
            anchor: snap.anchor,
        })
    }

    /// Reconciles an authoritative `HostMessage::StateSync` pushed from Blender.
    ///
    /// - Drops stale revisions (`revision > 0 && revision <= last_host_revision`).
    /// - If `active_target_id` is `Some(id)` and present in `targets`, binds to `id` and loads its state.
    /// - If the previously bound container disappeared (deleted in Blender), unbinds back to "New Container".
    /// - If the previously bound container is still alive and the user is not mid-drag, reconciles
    ///   updated meshing options, anchor state, and changed bounds/dimension live without echoing back.
    pub fn apply_host_state_sync(
        &mut self,
        revision: u64,
        targets: Vec<TargetContainer>,
        active_target_id: Option<String>,
    ) {
        if revision > 0 && revision <= self.last_host_revision {
            return;
        }
        if revision > self.last_host_revision {
            self.last_host_revision = revision;
        }

        let prev_bound_target = self.bound_target().cloned();
        self.targets = targets
            .into_iter()
            .map(|mut t| {
                t.meshing_options = t.meshing_options.normalized();
                t.anchor = t.anchor.normalized();
                t
            })
            .collect();

        let is_mid_drag = self.active_drag.is_some()
            || self.active_anchor_drag.is_some()
            || self.box_create.is_some();

        if let Some(req_id) = active_target_id {
            if let Some(target) = self.targets.iter().find(|t| t.id == req_id).cloned() {
                self.bound_target_id = Some(req_id);
                self.meshing_options = target.meshing_options;
                self.anchor = target.anchor;
                if !is_mid_drag {
                    let prev_dim = self.dimension.clone();
                    let next_sel = SelectionBox::from_corners(
                        target.dimension.clone(),
                        target.min,
                        target.max,
                    );
                    self.dimension = next_sel.dimension.clone();
                    self.selection = Some(next_sel);
                    if self.dimension != prev_dim {
                        self.on_dimension_changed();
                    }
                }
                self.sync_emitted_draft_baseline();
                return;
            }
        }

        if let Some(ref cur_id) = self.bound_target_id.clone() {
            if let Some(target) = self.targets.iter().find(|t| t.id == *cur_id).cloned() {
                if !is_mid_drag {
                    self.meshing_options = target.meshing_options.clone();
                    self.anchor = target.anchor.clone();

                    let bounds_changed = match prev_bound_target {
                        Some(ref prev) => {
                            prev.dimension != target.dimension
                                || prev.min != target.min
                                || prev.max != target.max
                        }
                        None => true,
                    };
                    if bounds_changed {
                        let prev_dim = self.dimension.clone();
                        let next_sel = SelectionBox::from_corners(
                            target.dimension.clone(),
                            target.min,
                            target.max,
                        );
                        self.dimension = next_sel.dimension.clone();
                        self.selection = Some(next_sel);
                        if self.dimension != prev_dim {
                            self.on_dimension_changed();
                        }
                    }
                    self.sync_emitted_draft_baseline();
                }
            } else {
                self.bound_target_id = None;
                self.meshing_options = self.config.meshing_options.clone().normalized();
                self.anchor = AnchorSyncState::default();
                self.sync_emitted_draft_baseline();
            }
        }
    }

    /// Switches target binding (`None` = create new container).
    ///
    /// - Selecting an existing container immediately switches the active viewport selection,
    ///   dimension, per-container meshing options, and anchor state (pushing onto Undo history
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
            self.anchor = target.anchor;
            let sel = SelectionBox::from_corners(target.dimension, target.min, target.max);
            self.set_selection(sel.clone());
            self.sync_emitted_draft_baseline();
            return Some(sel);
        }
        self.meshing_options = self.config.meshing_options.clone().normalized();
        self.anchor = AnchorSyncState::default();
        self.clear_selection();
        self.sync_emitted_draft_baseline();
        None
    }

    /// Explicitly loads the currently bound container's `(dimension, min, max)` and meshing options
    /// into the active selection (pushing onto Undo history so `Ctrl+Z` can restore the previous box).
    pub fn load_bound_target_bounds(&mut self) -> Option<SelectionBox> {
        let target = self.bound_target()?.clone();
        self.meshing_options = target.meshing_options;
        self.anchor = target.anchor;
        let sel = SelectionBox::from_corners(target.dimension, target.min, target.max);
        self.set_selection(sel.clone());
        self.sync_emitted_draft_baseline();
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
            anchor: AnchorSyncState::default(),
        };
        let t2 = TargetContainer {
            id: "uuid-2".to_string(),
            name: "NetherHub".to_string(),
            dimension: "the_nether".to_string(),
            min: [-16, 40, -16],
            max: [16, 80, 16],
            meshing_options: opts_2.clone(),
            anchor: AnchorSyncState::default(),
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
        state.apply_host_state_sync(1, vec![t1.clone()], Some("uuid-1".to_string()));
        assert_eq!(
            state.bound_target().map(|t| t.name.as_str()),
            Some("Castle")
        );
        assert_eq!(state.meshing_options, opts_1);
        // Host-applied state must NOT echo back as an outgoing DraftUpdated.
        assert!(state.take_outgoing_draft_update().is_none());

        // Real-time Blender edit to bound container's meshing options & bounds immediately updates selector.
        let mut t1_live = t1.clone();
        t1_live.meshing_options.region_chunks = 8;
        t1_live.meshing_options.origin_mode = "manual".to_string();
        t1_live.meshing_options.origin_anchor = [12.0, 64.0, -4.0];
        t1_live.min = [-8, 50, -8];
        t1_live.max = [24, 96, 24];
        state.apply_host_state_sync(2, vec![t1_live.clone(), t2.clone()], None);
        assert_eq!(state.meshing_options.region_chunks, 8);
        assert_eq!(state.meshing_options.origin_mode, "manual");
        assert_eq!(state.meshing_options.origin_anchor, [12.0, 64.0, -4.0]);
        assert_eq!(state.selection.as_ref().map(|s| s.min), Some([-8, 50, -8]));
        assert!(state.take_outgoing_draft_update().is_none());

        // Stale host revision is ignored.
        state.apply_host_state_sync(1, vec![t1.clone()], None);
        assert_eq!(state.meshing_options.region_chunks, 8);

        // Local edit in Selector emits one DraftUpdated with incremented revision and does not re-emit.
        state.meshing_options.enable_ao = false;
        let outgoing = state
            .take_outgoing_draft_update()
            .expect("local edit must emit DraftUpdated");
        match outgoing {
            SelectorMessage::DraftUpdated {
                revision,
                target_id,
                meshing_options,
                ..
            } => {
                assert_eq!(revision, 1);
                assert_eq!(target_id.as_deref(), Some("uuid-1"));
                assert!(!meshing_options.enable_ao);
            }
            other => panic!("expected DraftUpdated, got {other:?}"),
        }
        assert!(state.take_outgoing_draft_update().is_none());

        // Switching target immediately loads that container's bounds, dimension, and meshing options
        // (and pushes onto Undo stack so Ctrl+Z can still recover the prior selection).
        let switched = state
            .select_target(Some("uuid-2".to_string()))
            .expect("auto-switch");
        assert_eq!(state.bound_target().map(|t| t.id.as_str()), Some("uuid-2"));
        assert_eq!(switched.dimension, "the_nether");
        assert_eq!(switched.min, [-16, 40, -16]);
        assert_eq!(state.meshing_options, opts_2);
        assert!(state.take_outgoing_draft_update().is_none());

        // Unbinding back to "+ New Container" restores default meshing options and clears active box.
        assert!(state.select_target(None).is_none());
        assert!(state.bound_target().is_none());
        assert!(state.selection.is_none());
        assert_eq!(state.meshing_options, MeshingOptions::default());

        // Selecting container 1 loads its bounds and options.
        let loaded_1 = state
            .select_target(Some("uuid-1".to_string()))
            .expect("load t1");
        assert_eq!(loaded_1.min, [-8, 50, -8]);
        assert_eq!(state.meshing_options.region_chunks, 8);

        // Rename in Blender updates display name without losing binding.
        let mut t1_renamed = t1_live.clone();
        t1_renamed.name = "Main_Castle".to_string();
        state.apply_host_state_sync(3, vec![t1_renamed], None);
        assert_eq!(
            state.bound_target().map(|t| t.name.as_str()),
            Some("Main_Castle")
        );

        // Deleting the bound container in Blender automatically unbinds back to New Container.
        state.apply_host_state_sync(4, vec![t2], None);
        assert!(state.bound_target().is_none());
        assert_eq!(state.meshing_options, MeshingOptions::default());
    }

    #[test]
    fn apply_loaded_world_metadata_preserves_selection_and_updates_lists() {
        let placeholder = mtk_save::LevelData {
            level_name: "WorldFolder".to_string(),
            version_name: String::new(),
            data_version: 0,
            spawn: glam::IVec3::new(0, 64, 0),
            player: None,
            time: 0,
            day_time: 0,
            hardcore: false,
            game_type: 0,
        };
        let mut state = SelectorState::new(
            SessionConfig::default(),
            placeholder,
            vec!["overworld".to_string()],
            Vec::new(),
            "overworld".to_string(),
            Some(SelectionBox::from_corners(
                "overworld",
                [10, 60, 10],
                [20, 70, 20],
            )),
        );
        state.loading = Some(ViewportLoadingState {
            fraction: 0.05,
            stage_key: "loading.world_meta",
            stage_fallback: "Reading world metadata…",
            detail: "WorldFolder".to_string(),
            error: None,
        });

        let real_level = mtk_save::LevelData {
            level_name: "My Real World".to_string(),
            version_name: "1.21.4".to_string(),
            data_version: 4189,
            spawn: glam::IVec3::new(100, 70, -50),
            player: None,
            time: 0,
            day_time: 0,
            hardcore: false,
            game_type: 1,
        };
        state.apply_loaded_world_metadata(
            real_level,
            vec!["overworld".to_string(), "the_nether".to_string()],
            Vec::new(),
        );
        assert_eq!(state.level_data.level_name, "My Real World");
        assert_eq!(state.level_data.version_name, "1.21.4");
        assert_eq!(state.dimensions, vec!["overworld", "the_nether"]);
        assert_eq!(state.selection.as_ref().map(|s| s.min), Some([10, 60, 10]));
        assert_eq!(state.loading.as_ref().map(|l| l.fraction), Some(0.05));
    }
}
