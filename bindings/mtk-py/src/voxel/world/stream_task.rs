use pyo3::prelude::*;

/// Handle to a background region-streaming worker with bounded channel backpressure.
#[pyclass(name = "RegionStreamTask")]
pub struct PyRegionStreamTask {
    pub(super) inner: mtk_voxel::RegionStreamTask,
    pub(super) dynamic_entity_atlases: Option<std::collections::HashMap<u16, Vec<u8>>>,
    pub(super) dynamic_entity_slots: Option<std::collections::HashMap<String, (u16, u16)>>,
    pub(super) skipped_regions: Vec<(i32, i32)>,
    pub(super) region_hashes: std::collections::HashMap<(i32, i32), String>,
}

impl PyRegionStreamTask {
    pub(crate) fn from_task(
        inner: mtk_voxel::RegionStreamTask,
        dynamic_entity_atlases: Option<std::collections::HashMap<u16, Vec<u8>>>,
        dynamic_entity_slots: Option<std::collections::HashMap<String, (u16, u16)>>,
    ) -> Self {
        Self {
            inner,
            dynamic_entity_atlases,
            dynamic_entity_slots,
            skipped_regions: Vec::new(),
            region_hashes: std::collections::HashMap::new(),
        }
    }

    pub(crate) fn with_fingerprint_metadata(
        mut self,
        skipped_regions: Vec<(i32, i32)>,
        region_hashes: std::collections::HashMap<(i32, i32), String>,
    ) -> Self {
        self.skipped_regions = skipped_regions;
        self.region_hashes = region_hashes;
        self
    }
}

#[pymethods]
impl PyRegionStreamTask {
    /// Non-blocking pop of the next ready `(coord, mesh, point_cloud)` tuple, or `None`.
    pub fn try_next(
        &self,
        py: Python<'_>,
    ) -> Option<(
        (i32, i32),
        Option<crate::mesh::PyMeshData>,
        Option<crate::point_cloud::PyVoxelPointCloud>,
    )> {
        let item = py.detach(|| self.inner.try_next())?;
        let dyn_atlases = item
            .dynamic_entity_atlases
            .as_deref()
            .or(self.dynamic_entity_atlases.as_ref());
        let dyn_slots = item
            .dynamic_entity_slots
            .as_deref()
            .or(self.dynamic_entity_slots.as_ref());
        let py_mesh = item.mesh.map(|mesh| {
            crate::mesh::PyMeshData::from_world_mesh(mesh, None, dyn_atlases, dyn_slots)
        });
        let py_cloud = item
            .point_cloud
            .map(|cloud| crate::point_cloud::PyVoxelPointCloud {
                inner: cloud,
                views: Default::default(),
            });
        Some((item.coord, py_mesh, py_cloud))
    }

    /// Returns `True` when all regions have been delivered or the task was cancelled.
    pub fn is_finished(&self) -> bool {
        self.inner.is_finished()
    }

    #[getter]
    pub fn total_regions(&self) -> usize {
        self.inner.total_regions()
    }

    #[getter]
    pub fn completed_regions(&self) -> usize {
        self.inner.completed_regions()
    }

    /// Requests cooperative cancellation of the background streaming worker.
    pub fn cancel(&self) {
        self.inner.cancel();
    }

    #[getter]
    pub fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }

    #[getter]
    pub fn error(&self) -> Option<String> {
        self.inner.error()
    }

    /// Region coordinates skipped without re-decoding because their source + meshing hash matched.
    #[getter]
    pub fn skipped_regions(&self) -> Vec<(i32, i32)> {
        self.skipped_regions.clone()
    }

    /// Canonical `0x...` hex source + meshing fingerprints keyed by `(rx, rz)` for all active regions.
    #[getter]
    pub fn region_hashes(&self) -> std::collections::HashMap<(i32, i32), String> {
        self.region_hashes.clone()
    }

    /// Synchronously drains all remaining regions in Rust (releasing the GIL),
    /// returning `(items, timed_out)`. Eliminates Python 1ms spin-sleep loops.
    #[pyo3(signature = (timeout_ms=300_000))]
    pub fn drain_all(
        &self,
        py: Python<'_>,
        timeout_ms: u64,
    ) -> (
        Vec<(
            (i32, i32),
            Option<crate::mesh::PyMeshData>,
            Option<crate::point_cloud::PyVoxelPointCloud>,
        )>,
        bool,
    ) {
        let (raw_items, timed_out) = py.detach(|| self.inner.drain_all(timeout_ms));

        let mut out = Vec::with_capacity(raw_items.len());
        for item in raw_items {
            let dyn_atlases = item
                .dynamic_entity_atlases
                .as_deref()
                .or(self.dynamic_entity_atlases.as_ref());
            let dyn_slots = item
                .dynamic_entity_slots
                .as_deref()
                .or(self.dynamic_entity_slots.as_ref());
            let py_mesh = item.mesh.map(|mesh| {
                crate::mesh::PyMeshData::from_world_mesh(mesh, None, dyn_atlases, dyn_slots)
            });
            let py_cloud = item
                .point_cloud
                .map(|cloud| crate::point_cloud::PyVoxelPointCloud {
                    inner: cloud,
                    views: Default::default(),
                });
            out.push((item.coord, py_mesh, py_cloud));
        }
        (out, timed_out)
    }
}
