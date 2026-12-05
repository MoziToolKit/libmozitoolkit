use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};

use mtk_sync::{normalize_stream_progress, LiveSyncSession, SyncEvent};

use crate::mesh::PyMeshData;

pub(super) fn sync_events_to_pylist<'py>(
    py: Python<'py>,
    session: &LiveSyncSession,
    events: Vec<SyncEvent>,
) -> PyResult<Bound<'py, PyList>> {
    let list = PyList::empty(py);

    for evt in events {
        let dict = PyDict::new(py);
        match evt {
            SyncEvent::StatusChange(status) => {
                dict.set_item("type", "STATUS_CHANGE")?;
                dict.set_item("status", status)?;
            }
            SyncEvent::SelectionUpdated { min_pos, size } => {
                dict.set_item("type", "SELECTION_UPDATED")?;
                dict.set_item("min_x", min_pos.x)?;
                dict.set_item("min_y", min_pos.y)?;
                dict.set_item("min_z", min_pos.z)?;
                dict.set_item("size_x", size.x)?;
                dict.set_item("size_y", size.y)?;
                dict.set_item("size_z", size.z)?;
            }
            SyncEvent::Handshake {
                epoch,
                sequence,
                decision,
                decision_code,
                dimension,
            } => {
                dict.set_item("type", "HANDSHAKE")?;
                dict.set_item("epoch", epoch)?;
                dict.set_item("sequence", sequence)?;
                dict.set_item("decision", decision)?;
                dict.set_item("decision_code", decision_code)?;
                dict.set_item("dimension", dimension)?;
            }
            SyncEvent::WorldMeshReady {
                mesh,
                generation,
                profile,
            } => {
                dict.set_item("type", "WORLD_MESH_READY")?;
                let (dyn_atlases, dyn_slots) = if mesh.has_dynamic_entity_chunks() {
                    (
                        Some(session.dynamic_entity_atlases()),
                        Some(session.dynamic_entity_slots()),
                    )
                } else {
                    (None, None)
                };
                let py_mesh = PyMeshData {
                    inner: mesh,
                    profile,
                    dynamic_entity_atlases: dyn_atlases,
                    dynamic_entity_slots: dyn_slots,
                    materials_are_slots: false,
                    views: Default::default(),
                };
                dict.set_item("mesh", py_mesh)?;
                dict.set_item("generation", generation)?;
            }
            SyncEvent::RegionMeshesReady {
                region_chunks,
                regions,
                is_full_sync,
                generation,
                profile,
            } => {
                dict.set_item("type", "REGION_MESHES_READY")?;
                dict.set_item("region_chunks", region_chunks)?;
                dict.set_item("is_full_sync", is_full_sync)?;
                dict.set_item("generation", generation)?;
                let any_dynamic = regions
                    .iter()
                    .any(|(_, m)| m.as_ref().is_some_and(|x| x.has_dynamic_entity_chunks()));
                let (shared_atlases, shared_slots) = if any_dynamic {
                    (
                        Some(session.dynamic_entity_atlases()),
                        Some(session.dynamic_entity_slots()),
                    )
                } else {
                    (None, None)
                };
                let regions_dict = PyDict::new(py);
                let mut profile_opt = profile;
                for (coord, mesh_opt) in regions {
                    match mesh_opt {
                        Some(mesh) => {
                            let uses_dyn = mesh.has_dynamic_entity_chunks();
                            let py_mesh = PyMeshData {
                                inner: mesh,
                                profile: profile_opt.take(),
                                dynamic_entity_atlases: if uses_dyn {
                                    shared_atlases.clone()
                                } else {
                                    None
                                },
                                dynamic_entity_slots: if uses_dyn {
                                    shared_slots.clone()
                                } else {
                                    None
                                },
                                materials_are_slots: false,
                                views: Default::default(),
                            };
                            regions_dict.set_item(coord, py_mesh)?;
                        }
                        None => {
                            regions_dict.set_item(coord, py.None())?;
                        }
                    }
                }
                dict.set_item("regions", regions_dict)?;
            }
            SyncEvent::StreamProgress {
                stage,
                current,
                total,
                message,
            } => {
                dict.set_item("type", "STREAM_PROGRESS")?;
                dict.set_item("stage", &stage)?;
                dict.set_item("current", current)?;
                dict.set_item("total", total)?;
                dict.set_item("message", message)?;
                let pct = normalize_stream_progress(&stage, current, total);
                dict.set_item("percent", pct)?;
                dict.set_item("overall_percent", pct)?;
            }
            SyncEvent::StreamFinished { built_sections } => {
                dict.set_item("type", "STREAM_FINISHED")?;
                dict.set_item("built_sections", built_sections)?;
            }
            SyncEvent::DeltaApplied {
                change_count,
                affected_sections,
            } => {
                dict.set_item("type", "DELTA_APPLIED")?;
                dict.set_item("change_count", change_count)?;
                let aff_list = PyList::empty(py);
                for c in affected_sections {
                    let _ = aff_list.append((c.x, c.y, c.z));
                }
                dict.set_item("affected_sections", aff_list)?;
            }
            SyncEvent::Verified {
                is_verified,
                message,
            } => {
                dict.set_item("type", "VERIFIED")?;
                dict.set_item("is_verified", is_verified)?;
                dict.set_item("message", message)?;
            }
            SyncEvent::Warning(msg) => {
                dict.set_item("type", "WARNING")?;
                dict.set_item("message", msg)?;
            }
            SyncEvent::Error(msg) => {
                dict.set_item("type", "ERROR")?;
                dict.set_item("message", msg)?;
            }
        }
        list.append(dict)?;
    }

    Ok(list)
}
