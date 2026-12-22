# `mtk-voxel-storage`

Pure voxel storage primitives decoupled from meshing, culling, fluid, texture, and CTM dependencies.

## 主要导出

- **Section 存储**: `SectionStorage`, `SectionBiomes`, `block_index`, `padded_index`, `SECTION_SIZE`, `BlockEntityData`
- **稀疏世界容器**: `VoxelStorage`
- **点云与场景交换流**: `VoxelPointCloud`, `PointCloudVoxelSource`, `SparseVoxelPayload`, `SparseVoxelColumns`
- **坐标变换与误差类型**: `OriginAnchor`, `VoxelTransform`, `VoxelError`, `CoordinateSystem`, `WeldMode`
- **抽象数据源 Trait**: `VoxelReader`, `VoxelWriter`, `VoxelSource`, `ingest_from_source`
