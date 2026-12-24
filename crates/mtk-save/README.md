# mtk-save

[![Crate](https://img.shields.io/badge/crate-mtk--save-blue.svg)](Cargo.toml)
[![Rust](https://img.shields.io/badge/Rust-1.88%2B-orange.svg)](https://www.rust-lang.org)
[![NBT](https://img.shields.io/badge/NBT-Zero--Copy%20Builtin-brightgreen.svg)](src/nbt/mod.rs)
[![License: AGPL v3](https://img.shields.io/badge/License-AGPLv3-blue.svg)](../../LICENSE)

**`mtk-save`** 是 `libmozitoolkit` (`libmtk`) 套件中的现代 Minecraft Java 版存档加载与空间切片引擎。纯 Safe Rust 实现，严格遵循 **Host-Agnostic（宿主无关）** 原则，基于内置零拷贝 NBT 解码器与 Anvil `.mca` 区域文件直接寻址，为上层体素网格化 (`mtk-voxel`)、实时协同与 Blender 插件提供极速的按需 3D 空间裁剪与流式数据源 (`VoxelSource`) 注入能力。

---

## 目录 (Table of Contents)

- [1. 架构定位与核心职责](#1-架构定位与核心职责)
- [2. 核心模块与系统拓扑](#2-核心模块与系统拓扑)
- [3. 核心数据结构与契约](#3-核心数据结构与契约)
  - [3.1 世界元数据与环境 (`level.rs`)](#31-世界元数据与环境-levelrs)
  - [3.2 Anvil 区域文件与扇区寻址 (`region.rs`)](#32-anvil-区域文件与扇区寻址-regionrs)
  - [3.3 区块切片解包与版本升级 (`chunk.rs` / `legacy.rs` / `upgrade.rs`)](#33-现代-118-区块切片解包-chunkrs)
  - [3.4 按需空间切片加载器 (`loader.rs`)](#34-按需空间切片加载器-loaderrs)
- [4. 核心公共 API 清单](#4-核心公共-api-清单)
- [5. 快速上手示例 (Quick Start)](#5-快速上手示例-quick-start)
  - [示例 1：读取并检查世界元数据 (`level.dat`)](#示例-1读取并检查世界元数据-leveldat)
  - [示例 2：按需 3D 边界盒切片加载至体素存储](#示例-2按需-3d-边界盒切片加载至体素存储)
- [6. Feature 开关与依赖](#6-feature-开关与依赖)
- [7. 开源协议 (License)](#7-开源协议-license)

---

## 1. 架构定位与核心职责

`mtk-save` 专为大规模 Minecraft Java 版世界存档（1.2–26.4+ 全 Anvil 世代）的高吞吐解析与局部按需提取而设计：

- **`level.dat` 极速审阅**：零拷贝反序列化世界版本号、生成时间戳、出生点坐标（兼容经典 `SpawnX/Y/Z` 与 1.21.9+/26.x `spawn.pos` 复合格式，`hardcore` 与 `difficulty_settings.hardcore`，`players/data/` 与 `playerdata/` 玩家定位，支持 GZip 与未压缩 `level.dat`）与多维度（主世界 Overworld、下界 The Nether、末地 The End，兼容 `DIM-1`/`DIM1` 与 `dimensions/.../region` 布局）寻址。
- **Anvil `.mca` 零开销寻址**：直接解析 4096 字节 Location Table 与时间戳表，按 4KiB 扇区直接定位目标 Chunk，仅解压所需区块的压缩数据流（GZip / Zlib / Uncompressed / LZ4，以及 `0x80` 外部 `.mcc` 超大区块）。
- **全 Anvil 跨版本 Chunk Section 解包与升级**：同时支持 26.3+ 紧凑 `block_states.palette`（纯默认状态 `List<String>` 与异构列表 `{ "": id }` / `{ id, properties }`）、1.18–26.2 顶层 `sections` (`block_states`/`biomes`/`block_entities`)、1.13–1.17.1 `Level.Sections` (`Palette`/`BlockStates`/`TileEntities`/`Biomes`，含 1.16+ 对齐与 1.13–1.15 跨 64-bit long 紧密打包) 以及 1.2–1.12.2 扁平化前 `Blocks`/`Data`/`Add` nibble 流（基于冻结的原版 `BlockStateData` 查找表、`ChunkPalettedStorageFix` 邻接与 TileEntity 状态修正、倒序旗帜染料色值与 `ByteArray(256)` 生物群系），按 `DataVersion` 统一升级为现代规范方块与生物群系 ID（注：1.12.2 及以前仅维护原版方块映射，1.13+ 天然兼容模组）。
- **按需 3D 空间切片 (On-Demand Spatial Slicing)**：依据用户指定的 3D 轴对齐包围盒 $[P_{\min}, P_{\max}]$，精确推算相交的 Region / Chunk / Section 坐标范围，仅加载落入选区内的区块，杜绝数十 GB 全图扫描导致的内存崩溃。
- **统一体素源 (`VoxelSource`) 桥接**：实现 `mtk_voxel_storage::VoxelSource`，使外部 Anvil 存档能够直接作为数据源驱动 `VoxelStorage`、`SectionMesher` 与 `VoxelWorld`。

---

## 2. 核心模块与系统拓扑

```
┌────────────────────────────────────────────────────────┐
│               Minecraft Java Save Directory            │
│  level.dat  │  region/r.*.*.mca  │ DIM-* / dimensions/...│
└───────────────────────────┬────────────────────────────┘
                            │ 寻址与流式读取
                            ▼
┌────────────────────────────────────────────────────────┐
│                        mtk-save                        │
│  ┌───────────────────────┐  ┌───────────────────────┐  │
│  │       LevelData       │  │      RegionFile       │  │
│  │ (元数据/维度/出生点)   │  │ (内部 4KiB 扇区 Seek) │  │
│  └───────────────────────┘  └───────────┬───────────┘  │
│                                         │ 压缩扇区数据  │
│                                         ▼              │
│                             ┌───────────────────────┐  │
│                             │      ChunkParser      │  │
│                             │ (内部零拷贝 / 位解包)  │  │
│                             └───────────┬───────────┘  │
│                                         │ Section 字典 │
│                             ┌───────────▼───────────┐  │
│                             │      SaveLoader       │  │
│                             │ (3D 边界盒空间切片)   │  │
│                             └───────────┬───────────┘  │
└─────────────────────────────────────────┼──────────────┘
                                          │ 填充 / 驱动
                                          ▼
                ┌───────────────────────────────────┐
                │   mtk-voxel (VoxelStorage / AO)   │
                └───────────────────────────────────┘
```

---

## 3. 核心数据结构与契约

### 3.1 世界元数据与环境 (`level.rs`)

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct LevelData {
    pub level_name: String,
    pub version_name: String,
    pub data_version: i32,
    pub spawn: IVec3,
    pub time: i64,
    pub day_time: i64,
    pub hardcore: bool,
    pub game_type: i32,
}
```

---

### 3.2 按需空间切片加载器 (`loader.rs`)

```rust
pub struct SaveLoader;
```
- `SaveLoader::read_level_data(save_dir: &Path) -> Result<LevelData, SaveError>`: 快速定位并读取世界配置。
- `SaveLoader::discover_dimensions(save_dir: &Path) -> Vec<String>`: 发现可用维度（`overworld`, `the_nether`, `the_end`, 自定义命名空间维度）。
- `SaveLoader::load_box_into_storage(...) -> Result<usize, SaveError>`: 给定世界目录、维度名称与 3D 轴对齐空间范围 $[P_{\min}, P_{\max}]$，精确裁剪提取相交区块并灌入 `VoxelStorage`（同步填充 `storage.entities` 视觉实体）。
- `SaveLoader::load_box_into_storage_with_progress(..., progress: Option<ProgressCallback>) -> Result<usize, SaveError>`: 带实时物理进度节流汇报的空间切片加载器（同步填充 `storage.entities`）。
- `SaveLoader::load_box_with_entities(...) -> Result<(usize, Vec<EntityInstance>), SaveError>`: 空间切片加载器，同时返回加载区块段数与视觉实体列表（并填充 `storage.entities`）。

---

## 4. 核心公共 API 清单

| 函数 / 方法 | 签名 / 描述 |
| :--- | :--- |
| `SaveLoader::read_level_data` | `(save_dir: &Path) -> Result<LevelData, SaveError>`：读取世界元数据。 |
| `SaveLoader::discover_dimensions` | `(save_dir: &Path) -> Vec<String>`：发现存档中的可用维度。 |
| `SaveLoader::load_box_into_storage` | `(save_dir, dimension, min_coord, max_coord, &mut storage) -> Result<usize, SaveError>`：按 3D 边界范围切片加载体素与视觉实体。 |
| `SaveLoader::load_box_into_storage_with_progress` | `(..., &mut storage, progress: Option<ProgressCallback>) -> Result<usize, SaveError>`：带进度汇报的切片加载。 |
| `SaveLoader::load_box_with_entities` | `(..., &mut storage, progress: Option<ProgressCallback>) -> Result<(usize, Vec<EntityInstance>), SaveError>`：切片加载体素并提取视觉实体列表。 |

---

## 5. 快速上手示例 (Quick Start)

在 `Cargo.toml` 中添加依赖：

```toml
[dependencies]
mtk-save = { version = "0.1.0" }
mtk-voxel = { version = "0.1.0" }
glam = "0.29"
```

### 示例 1：读取并检查世界元数据 (`level.dat`)

```rust
use std::path::Path;
use mtk_save::SaveLoader;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let save_dir = Path::new("/path/to/saves/MyWorld");
    let level_data = SaveLoader::read_level_data(save_dir)?;

    println!("World Name: {}", level_data.level_name);
    println!("Version: {} (DataVersion: {})", level_data.version_name, level_data.data_version);
    println!("Spawn Pos: ({}, {}, {})", level_data.spawn_x, level_data.spawn_y, level_data.spawn_z);
    println!("Hardcore: {}, Thundering: {}", level_data.hardcore, level_data.thundering);

    Ok(())
}
```

### 示例 2：按需 3D 边界盒切片加载至体素存储

```rust
use std::path::Path;
use glam::IVec3;
use mtk_save::SaveLoader;
use mtk_voxel_storage::VoxelStorage;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let save_dir = Path::new("/path/to/saves/MyWorld");
    let mut storage = VoxelStorage::new();

    // 定义需要提取的世界 3D 范围（例如以出生点为中心的 64x192x64 选区）
    let min_coord = IVec3::new(-32, -64, -32);
    let max_coord = IVec3::new(32, 128, 32);

    let loaded_sections = SaveLoader::load_box_into_storage(
        save_dir,
        "overworld", // 主世界
        min_coord,
        max_coord,
        &mut storage,
    )?;

    println!("Successfully loaded {} sections within 3D bounds", loaded_sections);
    Ok(())
}
```

---

## 6. Feature 开关与依赖

`mtk-save` 在 `Cargo.toml` 中提供特性开关：

| Feature | 默认启用 | 描述 |
| :--- | :---: | :--- |
| `serde` | 否 | 为 `LevelData` 等元数据结构体实现 `Serialize` 与 `Deserialize`。 |

---

## 7. 开源协议 (License)

本项目遵循 [GNU Affero General Public License v3.0 or later (`AGPL-3.0-or-later`)](../../LICENSE) 开源协议，并适用 [`ADDITIONAL_TERMS.md`](../../ADDITIONAL_TERMS.md) 中的第 7 条附加条款。
