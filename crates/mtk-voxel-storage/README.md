# `mtk-voxel-storage`

Pure voxel storage primitives decoupled from meshing, culling, fluid, texture, and CTM dependencies.

## 主要导出

- **Section 存储**: `SectionStorage`, `SectionBiomes`, `block_index`, `padded_index`, `SECTION_SIZE`, `BlockEntityData`
- **稀疏世界容器**: `VoxelStorage`
- **点云与场景交换流**: `VoxelPointCloud`, `PointCloudVoxelSource`, `SparseVoxelPayload`, `SparseVoxelColumns`
- **坐标变换与误差类型**: `OriginAnchor`, `VoxelTransform`, `VoxelError`, `CoordinateSystem`, `WeldMode`
- **权威内容指纹与哈希 SSOT**: `FingerprintHasher`, `compute_bytes_xxh64`, `SparseBlockEntry`, `compute_sparse_state_hash`, `compute_sparse_state_hash_for_storage`, `compute_sparse_state_hash_for_point_cloud`
- **抽象数据源 Trait**: `VoxelReader`, `VoxelWriter`, `VoxelSource`, `ingest_from_source`
