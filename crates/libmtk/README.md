# libmtk

[![Crate](https://img.shields.io/badge/crate-libmtk-blue.svg)](Cargo.toml)
[![Rust](https://img.shields.io/badge/Rust-1.89%2B-orange.svg)](https://www.rust-lang.org)
[![Rayon](https://img.shields.io/badge/Rayon-Parallel-red.svg)](https://github.com/rayon-rs/rayon)
[![License: AGPL v3](https://img.shields.io/badge/License-AGPLv3-blue.svg)](../../LICENSE)

**`libmtk`** 是 libmozitoolkit 的**应用编排层（Application Layer）**，负责跨领域编排管线：端到端资产预编译（`prebake`）、存档加载网格化（`save`）、`.mtkscene` 解包网格化（`scene`）与 GPU 渲染批次转换（`render`）。纯 Rust 实现，严格遵循 **Host-Agnostic（宿主无关）** 架构设计。

> **边界约定**：本 crate **不重导出**领域 crate 或 `mtk-package` 的类型。
> `AssetCacheReader`、`ScenePackageReader`、`PackageManifest`、`export_scene_package` 等二进制容器与交换格式类型请直接从 [`mtk-package`](../mtk-package/) 引入；`MeshData`、`BakedModel`、`FaceCuller`、`SectionMesher` 等领域类型请直接从对应的 `mtk-*` crate 引入。

---

## 1. 架构职责

| 模块 | 核心职责 |
| :--- | :--- |
| **`prebake`** | 端到端资源包栈预编译为 `.mtkcache` (`precompile_all_assets`)、模型预烘焙 (`prebake_all_models`)、缓存目录锁与就绪度解析 (`resolve_active_cache_package`, `evaluate_stack_readiness`) |
| **`save`** | Anvil 存档区域加载与网格化 (`load_and_mesh_save`, `start_save_region_stream`) |
| **`scene`** | 解包 `.mtkscene` 并完成体素世界重建与网格化 (`load_and_mesh_scene_package`) |
| **`render`** | 将 `MeshData` 转换为按渲染层与图集分块的 `PerVertex` 渲染批次 (`build_render_scene`, `RenderScene`, `RenderBatch`, `RenderLayer`) |

---

## 2. 统一错误系统 (`MtkError`)

使用 `thiserror` 统一封装模型、体素、贴图、资源、材质、存档、包格式、I/O、线程锁与验证错误。

---

## 3. 核心 API 清单

```rust
// 1. 端到端资产预编译与缓存目录管理
pub fn precompile_all_assets(
    stack: &ResourcePackStack,
    cache_dir: impl AsRef<Path>,
    config: &PrecompileConfig,
) -> Result<PrecompileResult, MtkError>;

pub fn precompile_all_assets_with_progress(
    stack: &ResourcePackStack,
    cache_dir: impl AsRef<Path>,
    config: &PrecompileConfig,
    progress_callback: Option<ProgressCallback>,
) -> Result<PrecompileResult, MtkError>;

pub fn resolve_active_cache_package(
    cache_dir: impl AsRef<Path>,
    fingerprint: Option<&str>,
) -> Option<PathBuf>;

pub fn evaluate_stack_readiness(
    pack_paths: &[&str],
    cache_dir: impl AsRef<Path>,
) -> StackReadiness;

// 2. 存档与场景包网格化编排
pub fn load_and_mesh_save(req: SaveMeshRequest<'_>) -> Result<SaveMeshResult, MtkError>;
pub fn load_and_mesh_scene_package(
    path: impl AsRef<Path>,
    opts: SceneLoadOptions<'_>,
) -> Result<LoadedScene, MtkError>;

// 3. 渲染批次构建
pub fn build_render_scene(
    mesh: &MeshData,
    atlas_mapping: Option<&AtlasAddressMap>,
    weld_mode: WeldMode,
) -> RenderScene;
```

---

## 4. 快速上手示例

```rust
use std::path::Path;
use libmtk::{precompile_all_assets, PrecompileConfig};
use mtk_package::AssetCacheReader;
use mtk_resource::{DirectoryPack, ResourcePackStack};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut stack = ResourcePackStack::new();
    stack.push_pack(Box::new(DirectoryPack::new(
        "Vanilla",
        Path::new("/path/to/minecraft/resourcepack"),
    )));

    let config = PrecompileConfig::default();
    let result = precompile_all_assets(&stack, Path::new("/path/to/cache_dir"), &config)?;
    let reader = AssetCacheReader::open(&result.package_path)?;
    assert_eq!(reader.manifest()?.fingerprint, result.fingerprint);
    Ok(())
}
```
