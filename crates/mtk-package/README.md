# mtk-package

`mtk-package` 是 MoziToolKit 生态中纯 Rust、宿主无关的统一二进制存储包与场景交换 crate，负责 `.mtkcache`（全量资产预编译缓存）与 `.mtkscene`（轻量场景交换包）的底层容器、共享 Schema、`.mtkcache` 读取及 `.mtkscene` 编解码与导出。

---

## 1. 模块架构

- **`container/`**：64 字节固定头部 (`b"MTKP"`)、块级 Zstd 压缩 TOC、`memmap2` 零拷贝读取器 (`MtkPackageReader`) 与原子写入器 (`MtkPackageWriter` / `MtkPackageFileWriter`)。
- **`schema/`**：`.mtkcache` 与 `.mtkscene` 共享的 Chunk ID 契约 (`chunks::*`)、`PackageManifest`、`SceneCapabilities`、`PackageContents` 与 `AssetBundle`、`ASSET_CACHE_FORMAT_VERSION` / `MIN_SUPPORTED_SCENE_FORMAT_VERSION` / `SCENE_PACKAGE_FORMAT_VERSION`（其中 `.mtkscene` 对 `[MIN_SUPPORTED_SCENE_FORMAT_VERSION..=SCENE_PACKAGE_FORMAT_VERSION]` 提供只读向下兼容，写入恒为 `SCENE_PACKAGE_FORMAT_VERSION`）。
- **`cache/`**：`.mtkcache` 专责只读读取器 (`AssetCacheReader`) 与 16 字节指纹推导 (`fingerprint_str_to_bytes16`)。
- **`scene/`**：`.mtkscene` 读取校验 (`ScenePackageReader`, `SceneBundle`, `ValidationReport`) 与 Mini-Atlas 裁剪/模型 Tree-Shaking 导出管线 (`export_scene_package`, `export_scene_package_from_cache`)。

---

## 2. 核心类型与公共 API

- **底层容器**：[`PackageHeader`](src/container/header.rs), [`PackageProfile`](src/container/header.rs), [`MtkPackageWriter`](src/container/writer/mod.rs), [`MtkPackageFileWriter`](src/container/writer/file.rs), [`MtkPackageReader`](src/container/reader.rs), [`ChunkWriteOptions`](src/container/writer/mod.rs)
- **共享 Schema**：[`chunks`](src/schema/mod.rs), [`PackageManifest`](src/schema/manifest.rs), [`SceneCapabilities`](src/schema/manifest.rs), [`PackageContents`](src/schema/mod.rs), [`AssetBundle`](src/schema/source.rs)
- **缓存读取**：[`AssetCacheReader`](src/cache/mod.rs), [`fingerprint_str_to_bytes16`](src/cache/mod.rs)
- **场景交换与导出**：[`ScenePackageReader`](src/scene/reader.rs), [`SceneBundle`](src/scene/reader.rs), [`ValidationReport`](src/scene/validator.rs), [`export_scene_package`](src/scene/exporter/mod.rs), [`export_scene_package_from_cache`](src/scene/exporter/mod.rs)

---

## 3. 极简使用示例

### 写入与读取容器

```rust
use mtk_package::{ChunkWriteOptions, MtkPackageFileWriter, MtkPackageReader, PackageProfile};

let mut writer = MtkPackageFileWriter::create("test.mtkcache", PackageProfile::AssetCache, [0u8; 16])?;
writer.add_chunk(*b"MODL", "models/database", &model_bytes, &ChunkWriteOptions::zstd_fast())?;
writer.add_chunk(*b"ATLS", "atlas/chunk_001.png", &png_bytes, &ChunkWriteOptions::raw())?;
writer.add_json_chunk(*b"META", "manifest", &manifest_obj, &ChunkWriteOptions::zstd_fast())?;
let _header = writer.finish()?;

let reader = MtkPackageReader::open_file("test.mtkcache")?;
let model_bytes = reader.read_chunk_decompressed("models/database")?;
```

### 读取 `.mtkcache` 与 `.mtkscene`

```rust
use mtk_package::{AssetCacheReader, ScenePackageReader};

let cache = AssetCacheReader::open("pack.mtkcache")?;
let models = cache.load_models()?;

let scene = ScenePackageReader::open_file("build.mtkscene")?;
let bundle = scene.unpack()?;
```
