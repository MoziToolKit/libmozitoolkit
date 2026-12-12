# GEMINI.md - libmozitoolkit (Rust Core) 架构与开发规范

本文档是 `libmozitoolkit` 工作区的核心架构准则与开发铁律。全局通用开发规范与 CLI 工具偏好遵循用户全局规则。

---

## 0. 第一原则与消费者边界

- **唯一消费者**：`../MoziToolKit` (Blender Addon) 与 `../yefira` (Minecraft 服务端模组)。**不存在任何第三方下游、旧版 wheel、旧版 `.blend` 或旧版配置的兼容义务。**
- **Data In, Data Out**：核心只接受连续 POD 缓冲、显式配置与纯数据 DTO，返回新的纯数据结果。禁止把宿主对象、UI 状态、进程级全局单例混入核心 API。
- **一个能力，一个规范入口**：同一能力只允许一个公开入口。禁止为了“兼容 / 方便 / 未来扩展”并列暴露 `foo`、`foo_flat`、`foo_paletted`、`foo_with_options`、`foo_v2` 等多套 API。
- **零消费者即删除**：没有真实调用方的 API、类型、字段、配置项、测试专用导出，必须在同一提交中物理删除；禁止 `#[deprecated]`、兼容 shim、别名转发、条件编译旧路径与“保留一个版本观察”。

---

## 1. 项目定位与协同拓扑

- **本工作区职责**：纯 Rust 实现的通用 3D/体素几何处理核心引擎，纯数据输入输出 (Data-in, Data-out)、宿主无关 (Host-Agnostic)、高性能无头计算。
- **协同边界**：
  - 为相对路径 `../MoziToolKit` (Blender Addon) 提供 `libmtk_py` (`bindings/mtk-py`)、`libmtk_blender_dna` (`adapters/blender/mtk-blender-dna-py`) 与 `libmtk_selector` (`crates/mtk-selector/python/libmtk_selector`，`py3-none-<platform>` wheel 内嵌 `mtk-selector` 原生二进制与宿主无关 IPC 启动器)；
  - 为相对路径 `../yefira` (Minecraft 服务端模组) 提供 `libmtk_jni` (`bindings/mtk-jni`) 原生 JNI 绑定与 RFC v3.1/v3.2 权威实时协同服务端引擎 (`LiveSyncServer`)；
  - 与 `../yefira` 共享 RFC v3.1 / v3.2 协议二进制体素编解码标准与 xxHash64 权威指纹 SSOT。
- **无兼容承诺（内部接口与派生缓存）**：本仓库的 Python API、Rust API、`.mtkcache` 派生缓存、`yefira` 线协议与配置结构均按“源码级同步升级”处理；唯一例外是面向用户归档/分发的 `.mtkscene` 场景交换格式（见规则 1 与规则 6 的只读向下兼容契约）。接口变更时直接修改消费者，不保留旧入口。

---

## 2. 核心架构规约与铁律 (Golden Rules)

### 规则 1：零兼容、零废弃、零 shim (No Compatibility, No Deprecation, No Shim)

- **禁止兼容层（内部 API 与缓存）**：内部代码严禁 `legacy_*` / `compat_*` / `*_old` / `*_v2` / `*_deprecated` 命名，严禁 `#[deprecated]`，严禁旧参数名转发，严禁“先保留、下版本再删”。（唯一受控例外：`.mtkscene` 场景交换包的公测只读格式兼容适配器，必须严格隔离在 `crates/mtk-package/src/scene/` 内部，不得泄漏到 `SceneBundle`、绑定层或下游宿主。）
- **禁止运行时能力探测**：绑定层与适配层严禁用 `hasattr()`、`try/except TypeError`、版本号分支去兼容不同原生模块版本。模块版本不匹配就抛错，要求重新构建/安装匹配产物。
- **禁止历史格式双读（`.mtkscene` 除外）**：`.mtkcache` 资产缓存、协议、配置只支持当前版本，旧格式直接拒绝并给出明确错误；仅 `.mtkscene` 对 `[MIN_SUPPORTED_SCENE_FORMAT_VERSION ..= SCENE_PACKAGE_FORMAT_VERSION]` 提供只读向下兼容（且永远只写入当前版本）。
- **API 变更即一次性破坏**：新增/修改 API 时，同一提交内完成：核心实现、绑定、`../MoziToolKit` 调用方、测试、文档。旧符号物理删除，不保留迁移期。
- **允许的运行时防御**：外部资源缺失、文件损坏、网络中断等运行期错误可以优雅返回 `Result` / 空结果 / 明确异常；但不得把它伪装成旧 API/旧格式兼容层。

### 规则 2：单一规范入口与最小暴露面 (One Canonical Entry, Minimal Surface)

- **默认私有**：`pub(crate)` / 私有模块是默认值。只有被其他 crate、CLI 或绑定明确消费的符号才允许 `pub`；测试不能作为公开 API 的消费者，只能消费 `pub(crate)` 或 `#[cfg(test)]` 入口。
- **模块不裸奔**：禁止把内部模块写成 `pub mod` 后依赖 `pub use` 转发全部内容。内部模块使用私有 `mod`，crate 根只 `pub use` 真正对外契约。
- **禁止巨型 re-export**：crate 根不得出现几十个符号的 `pub use` 清单。新增根导出必须能指出跨 crate 消费者；否则留在原模块内部或降为 `pub(crate)`。
- **一个能力一个名字**：如果批处理/零拷贝/调色板等实现不同，使用一个公开函数 + 内部派发，或一个显式配置 DTO；禁止把实现变体全部提升为公开 API。
- **禁止万能参数**：绑定函数禁止 `options: dict = None, **kwargs` 这类透传式签名。使用显式类型参数或一个强类型配置对象；参数超过约 8 个业务字段时必须收敛为配置 DTO。
- **禁止测试 API 进入稳定面**：测试专用、Mock 专用、底层单步算子只能存在于 Rust `#[cfg(test)]` 或 `unstable.testing`。稳定命名空间只放生产消费者真正调用的入口。
- **禁止包装器污染**：纯数据结果优先返回字典 / 连续缓冲 / 明确 DTO；禁止为 `dict` 再包一层 `PyXxxCapabilities` / `PyXxxResult`，除非该对象承担生命周期或句柄语义。
- **Rust 绑定侧最小导出**：`bindings/mtk-py` 的 `pub use` 只服务于 `#[pymodule]` 注册；PyO3 类与方法不需要对 Rust 其他 crate 公开时，一律 `pub(crate)`。

### 规则 3：Data In, Data Out 与无全局状态 (Pure Data Flow)

- **输入输出为纯数据**：位置、法线、UV、索引、调色板、状态串、配置均以连续缓冲 / POD / 明确 DTO 传递。禁止宿主句柄、Blender RNA、UI 回调状态进入核心 crate。
- **禁止进程级可变全局状态作为 API**：禁止把全局缓存（如 colormap 缓存、资源发现缓存、debug world 缓存）暴露为公开的 `set_*` / `clear_*` / `install_*` 接口。缓存必须是实例内部或函数内部实现细节，对外不可见。
- **禁止隐式回退策略**：绑定层不得在缺资源时偷偷使用内置资产、旧路径或 host fallback。缺什么就返回错误；回退策略由调用方显式决定并显式传参。
- **批量优先**：生产路径不得逐方块 / 逐面调用 Python 再回到 Rust。一次性传入扁平缓冲，Rust 内完成批处理，一次性返回结果。
- **禁止单实现抽象**：只有一种实现的 trait、只有一种变体的 enum、只为“未来可能扩展”而存在的泛型层，一律删除。

### 规则 4：胶水层轻量化与零拷贝 (Bindings & Zero-Copy Policy)

- `mtk-py` 只负责跨语言数据类型转换与内存桥接，严禁编写复杂几何算法、资源发现策略、材质回退策略。
- 几何与贴图像素优先采用 Buffer Protocol / memoryview / typed buffer 零拷贝；memoryview 必须带标准类型字符（`'f'`, `'i'`, `'I'`, `'H'`, `'B'`），禁止未类型化裸字节流与逐元素深拷贝。
- 零拷贝路径必须有真实消费者与性能证据；没有消费者的 DNA/并行/特殊路径直接删除。
- 绑定层不得复制核心逻辑。发现绑定里出现几何/材质/格式判断时，把逻辑下沉到核心 crate 或直接删除。

### 规则 5：生物群系与调色板单一事实源 (Biome Palette SSOT)

- 所有 Biome Tint 与颜色映射必须以 `mtk-material::biome` 为唯一权威事实源（内置 66 种原版调色板与线性色彩数学），严禁在其他 Crate 或前端分散、硬编码重复调色板。
- 颜色输入输出统一使用明确色彩空间字段（`srgb` / `linear`），禁止在 API 名字或参数上含糊其辞。

### 规则 6：资产缓存 (.mtkcache) 与场景交换包 (.mtkscene) 规范

- **全量资产预烘焙**：Atlas 拼接、PBR 对齐与 Model Baking 由 `libmtk::prebake` 统一无头处理（版本由 `crates/mtk-package/src/schema/manifest.rs::ASSET_CACHE_FORMAT_VERSION` 唯一控制）。
- **场景交换中间格式**：`.mtkscene` 读写、校验与导出由 `mtk-package` 统一编解码（版本由 `crates/mtk-package/src/schema/manifest.rs::SCENE_PACKAGE_FORMAT_VERSION` 唯一控制），包含：
  1. 稀疏体素紧凑流 (`crates/mtk-voxel-storage/src/sparse/mod.rs`)；
  2. 动态裁剪重装箱的自包含 Mini-Atlas（多通道 PBR 裁剪与 UV 并行重映射）；
  3. Tree-Shaken 方块模型库，实现脱离原版权威资产的便携场景独立分发与网格重构。
- `.mtkcache` 格式版本只增不改：旧版本缓存直接拒绝并提示重编译，不写旧字段兼容读取或自动迁移。
- **`.mtkscene` 公测只读向下兼容**：自公测基线版本（`MIN_SUPPORTED_SCENE_FORMAT_VERSION`）起，读取器 (`ScenePackageReader` / `AssetBundle`) 接受 `[MIN_SUPPORTED_SCENE_FORMAT_VERSION ..= SCENE_PACKAGE_FORMAT_VERSION]` 区间并统一归一化为当前 `SceneBundle`（保留原始 `metadata.format_version` 供诊断/UI 识别）；写入/导出端始终只写入 `SCENE_PACKAGE_FORMAT_VERSION`，**禁止写入旧版本**。演进新特性时优先采用新增独立可选 Chunk 或带 `#[serde(default)]` 的 JSON Chunk；仅在核心二进制 `postcard` 结构不可避免变更时，在 `crates/mtk-package/src/scene/` 内部保留受控的旧版反序列化转换器并附带真实二进制 fixture 回归测试。

### 规则 7：双轮子体系与构建特性门禁

- **日常开发态直连与修改后必编铁律**：使用 Cargo 标准别名 `cargo build-all-py`（已内联附带 `--features extension-module`），构建产物软链接至相对路径 `../MoziToolKit/dev/lib/`。**铁律：凡是对核心 crate 或 Python 绑定层进行任何修改或重构，任务交付前必须无条件执行 `cargo build-all-py` 全量编译**，保证下游 `../MoziToolKit` 能够即时获取最新动态库（.so / .dylib / .pyd）进行无缝测试与联调，严禁仅跑单元测试而遗漏编译导致前端运行旧版本。
- **构建门禁红线**：**严禁在 `Cargo.toml` 的 `default` 中开启 `extension-module`**（避免破坏独立测试二进制导致 `cargo test` 缺失 `libpython` 符号失败）。
- **发布态构建**：使用 `maturin build --release` 产出跨平台 wheels；严禁在全局 Python 环境中执行 `pip install`。

### 规则 8：内存安全、Panic 防御与模块防膨胀

- **严禁滥用 Panic**：胶水层与适配层非测试代码严禁 `.unwrap()` / `.expect()`，统一使用 `Result` / `PyResult` 冒泡。
- **最小可见性**：严格限制结构体字段与内部辅助函数的 `pub` 可见性；结构体字段默认私有，提供明确构造器/访问器。
- **模块防膨胀**：源码单文件常规控制在 500 行以内，杜绝无界追加巨石文件。
- **禁止注释掉的旧实现**：删除即删除，不保留注释代码、`#[allow(dead_code)]` 死代码、TODO 兼容项。

### 规则 9：API 准入与删除审计 (API Admission & Deletion Audit)

新增或修改公开 API 前，提交说明 / PR 描述必须逐项回答：

1. **消费者**：`../MoziToolKit`、`../yefira` 或本仓库 CLI/绑定中的具体文件与调用点是什么？没有真实调用方直接拒绝。
2. **规范入口**：这是该能力的唯一入口吗？是否与已有 API 重复？重复则合并或删除旧入口。
3. **数据流**：输入输出是否都是纯数据/缓冲/DTO？是否引入全局状态或隐式回退？
4. **删除清单**：本次是否删除了被替代的旧入口、旧参数、旧测试与旧文档？没有删除清单的“新增”视为未完成。
5. **文档与测试**：文档是否同步更新？测试是否覆盖新的唯一入口？

删除审计必须执行：

```bash
# 1. Python 稳定面快照（构建后）
PYTHONPATH=../MoziToolKit/dev/lib python3 - <<'PY'
import inspect, libmtk_py
for name in sorted(n for n in dir(libmtk_py) if not n.startswith("_")):
    obj = getattr(libmtk_py, name)
    print(name, "CLASS" if inspect.isclass(obj) else "")
PY

# 2. 消费者检索：0 命中即删除候选
rg -n '\bSymbolName\b' ../MoziToolKit ../yefira

# 3. Rust 根导出与公开模块审计
rg -n '^pub (use|mod)' crates/*/src/lib.rs bindings/*/src/lib.rs adapters/*/src/lib.rs
```

删除规则：

- Rust 侧：`pub use` 无跨 crate 消费者 → 删除根导出；模块仅内部使用 → `mod`；item 仅本 crate 使用 → `pub(crate)`；完全无引用 → 删除。
- Python 侧：稳定顶层无生产消费者 → 删除；仅测试/工具使用 → 下沉 `unstable.testing` 或删除；仅 Rust 内部使用 → 不注册到 `#[pymodule]`。
- 文档侧：删除符号的同时删除 README / API 文档 / 示例 / 测试中的引用。禁止留下“已废弃但可用”的说明。

### 规则 10：文档同步与推送前 CI 完整门禁 (Mandatory Pre-Push Gate)

**文档同步是 API 定义的一部分**。任何 API / 格式 / 配置变更必须在同一提交更新：

- 根目录 `README.md`；
- 对应 crate 的 `README.md`；
- `docs/API_REFERENCE.md`、`docs/BINDINGS_DESIGN.md`、`docs/PACKAGE_SPEC.md`（如涉及）；
- `bindings/mtk-py/README.md`（Python 导出面唯一手册）；
- `../MoziToolKit` 的 bridge 文档、调用方与测试（若接口改变）。

文档中不得出现已删除符号、旧参数名、旧版本兼容说明。CI 前用 `rg` 检查变更符号是否仍残留在文档/示例中。

**推送前硬性门禁铁律 (Hard Pre-Push Gate — 参考 `.github/workflows/ci.yml`)**：
在执行任何 `git push`（向远端推送任何分支或 tag）之前，**必须无条件在本地跑完以下与 `.github/workflows/ci.yml` 完全对齐的全部门禁并全部通过（零 Warning、零 Error、零资产跳过）**。任何一项未跑或失败时，**严禁执行 `git push`**：

```bash
# 1. 格式化、架构准则静态守卫与 Viewer JS 语法检查 (对应 CI `lint` job)
cargo fmt --all -- --check
python3 tools/ci_guardrails.py
for f in bindings/mtk-wasm/examples/viewer/*.js; do node --check "$f"; done

# 2. 全工作区 Clippy 严格静态分析 (-D warnings 严格拦截，对应 CI `lint` job)
cargo clippy --workspace --all-targets -- -D warnings

# 3. WebAssembly 交叉编译与 smoke 检查 (对应 CI `wasm` job)
cargo check -p mtk-wasm --target wasm32-unknown-unknown

# 4. DNA 独立性门禁 (mtk-blender-dna 严禁反向引入核心 crate，对应 CI `wheel-smoke` job)
cargo tree -p mtk-blender-dna | grep -Eq 'mtk-(core|ctm|voxel|voxel-storage|material|model|texture|resource)' && exit 1 || true

# 5. 全工作区单元与集成测试 (对应 CI `test` job)
#    自动消费 ../mc, ../26.2-Fabric.jar, ../SPBR-21.zip, ../mtk-save-world；
#    MTK_REQUIRE_REAL_ASSETS=1 把「缺资产导致跳过」变成失败，禁止在跳过状态下交付或推送
MTK_REQUIRE_REAL_ASSETS=1 cargo test --workspace --no-fail-fast

# 6. 原生绑定编译 (PyO3 + DNA + JNI) 与 Python 绑定测试 (对应 CI `wheel-smoke` + `test-windows`)
cargo build-all-py
cargo build-jni
PYTHONPATH=../MoziToolKit/dev/lib uv run --directory ../MoziToolKit pytest ../libmozitoolkit/bindings/mtk-py/tests/ -q
PYTHONPATH=../MoziToolKit/dev/lib uv run --directory ../MoziToolKit pytest ../libmozitoolkit/adapters/blender/mtk-blender-dna-py/tests/ -q
```

- **测试资产约定**：
  测试资产统一走 `mtk-testkit` 动态解析。工作区相邻父目录 (`..`，即 `/Volumes/Data/code_projects/mtk/`) 部署有全套 CI 资产：解包客户端（`../mc` 或 `../Minecraft_Source` / `../Minecraft_Unpacked`）、`../26.2-Fabric.jar`、`../SPBR-21.zip`、`../mtk-save-world`。本地运行 `cargo test --workspace` 会自动检测并覆盖全量资产路径测试。
  需要完整原版资产/存档的测试必须经由 `mtk_testkit::skip(...)` 记录跳过（输出可见的 `SKIP` 行）；设置 `MTK_REQUIRE_REAL_ASSETS=1` 后跳过即失败。**严禁在缺资产导致的跳过状态下交付代码**。

### 规则 11：三层数据交换与宿主无关批量规范 (Tiered Ingestion & Host-Agnostic Model)

- **三层数据交换架构**：
  1. **Tier 1 (DNA 极速零拷贝 - Fast-Path)**：`libmtk_blender_dna` 原生指针直写，仅作为可热插拔的极限加速插件，严禁作为不可替代的硬性前提；
  2. **Tier 2 (DCC 官方批量通道 - Official Safe-Batch)**：以 Blender `foreach_set` / 官方 CPython 稳定 API 为代表的安全通道，作为 DCC 宿主内的绝对安全定海神针；
  3. **Tier 3 (宿主无关标准连续缓冲模型 - Host-Agnostic Buffers)**：纯 Python 标准 Buffer Protocol / Typed MemoryView / NumPy 连续阵列。彻底脱离任何 DCC 运行时，供纯 Python CLI、无头数据管道或第三方 3D 引擎等零成本高效消费。
- **Buffer-First 与强类型规范**：
  - 所有数值型数组（位置、法线、UV、索引）必须通过 `_memoryview` 提供，且必须自带标准类型字符（`'f'`, `'i'`, `'I'`, `'H'`），严禁暴露未类型化的裸字节流，严禁向 Python 堆展开深拷贝列表；
  - 只有在存在真实宿主无关消费者时，才提供唯一的批处理字典导出（如 `to_buffers()`）；没有消费者时不得为假想场景保留；
  - `to_buffers()` 只能有一份规范实现，禁止再派生 `to_numpy()` / `to_dict()` / `to_flat_*` 等重复出口。
- **调色板与索引格式 (Palette + Indices)**：
  - 离散字符串属性（材质键、方块状态、Biome 名等）强制遵循 `(palette: List[str], indices: memoryview)` 紧凑格式，严禁逐顶点/逐面生成独立 Python 字符串。
- **测试与底层算子隔离**：
  - 单方块细粒度烘焙、协议 Mock 编码器、底层几何切分等测试专属或底层细节算子，统一收敛至 `unstable.testing` 子模块，严禁污染顶层生产命名空间；
  - 仅被测试使用的稳定顶层 API 视为违规，必须下沉或删除。

### 规则 12：版本契约单一事实源与同步守卫 (Version SSOT Registry)

- **禁止在文档或测试中硬编码实时递增的版本数字**：所有版本号各自只在唯一的权威文件定义；测试必须引用本侧常量或断言类型/行为一致性。
- **修改任意契约版本后，必须立即执行 `python3 tools/ci_guardrails.py`**（0.1 秒静态校验仓内与跨邻近仓库 `../MoziToolKit`、`../yefira` 对齐状态，禁止等到 CI 或测试运行时才发现不匹配）：

| 契约维度 | 唯一事实源 (SSOT) | 必须同步的对端 / 检查点 | 何时递增 |
| :--- | :--- | :--- | :--- |
| **包 / Wheel 基础版本 & 滚动时间戳** | `Cargo.toml` `[workspace.package].version` + `tools/wheel_version.py` | `bindings/mtk-py/pyproject.toml`、`adapters/blender/mtk-blender-dna-py/pyproject.toml`、`crates/mtk-selector/python/pyproject.toml`、`crates/mtk-selector/python/libmtk_selector/_version.py`；打包态由 `../MoziToolKit/build.py` 写入 `build_info.json`（`.dev<unix_ts>` 精确锁死） | 发版 / 滚动 CI 自动打 `.dev<unix_ts>` |
| **容器帧头版本** | `crates/mtk-package/src/container/header.rs` (`CURRENT_VERSION_MAJOR` / `MINOR`) | `.mtkcache` / `.mtkscene` 读写器 | 容器 64B Header / TOC 二进制结构变化 |
| **资产缓存载荷版本** | `crates/mtk-package/src/schema/manifest.rs` (`ASSET_CACHE_FORMAT_VERSION`) | `mtk_package::ASSET_CACHE_FORMAT_VERSION`（禁止再派生别名） | `.mtkcache` 烘焙产物语义或布局变化 |
| **场景交换包载荷版本** | `crates/mtk-package/src/schema/manifest.rs` (`MIN_SUPPORTED_SCENE_FORMAT_VERSION`, `SCENE_PACKAGE_FORMAT_VERSION`) | `mtk_package::{MIN_SUPPORTED_SCENE_FORMAT_VERSION, SCENE_PACKAGE_FORMAT_VERSION}` | `.mtkscene` 稀疏体素/模型/Atlas 载荷变化（读取支持 `[MIN..=CURRENT]`，写入恒为 `CURRENT`） |
| **Live Sync 线协议版本** | `crates/mtk-sync/src/protocol/constants.rs` (`PROTOCOL_VERSION`) | `../yefira/.../WebSocketIntegrationTest.java`、`../yefira/scripts/verify_runtime.py` | WebSocket 二进制帧头 / Opcode / 载荷变化 |
| **Python 核心 API 合同** | `bindings/mtk-py/src/lib.rs` (`API_VERSION`) | `../MoziToolKit/bridge/engine.py` (`REQUIRED_API_VERSION`) | `libmtk_py` 导出符号或签名不兼容变更（本地开发态防呆） |
| **Python DNA 适配器 API 合同** | `adapters/blender/mtk-blender-dna-py/src/lib.rs` (`API_VERSION`) | `../MoziToolKit/bridge/engine.py` (`REQUIRED_DNA_API_VERSION`) | `libmtk_blender_dna` 导出符号或签名不兼容变更 |
| **Python 3D 选区器 Wheel API 合同** | `crates/mtk-selector/python/libmtk_selector/__init__.py` (`_API_VERSION`) | `../MoziToolKit/bridge/engine.py` (`REQUIRED_SELECTOR_API_VERSION`) | `libmtk_selector` 导出符号或 IPC 协议不兼容变更 |
| **JNI 原生 ABI 签名** | `bindings/mtk-jni/src/lib.rs` (`ABI_SIGNATURE`) | `../yefira/common-core/.../NativeSync.java` (`EXPECTED_ABI_SIGNATURE`) | `NativeSync` JNI 签名或结构体内存布局变化 |

---

## 3. 核心领域架构与模块划分

```
libmozitoolkit/
├── crates/
│   ├── mtk-core/       -> 基础几何基元、Quad、MeshData、像素切分与挤出算子、跨平台 Profile
│   ├── mtk-cull/       -> 6 向邻域遮挡状态机、2D 矩形差集切分
│   ├── mtk-model/      -> BlockState 状态解析、1.21+ Block Model JSON 烘焙
│   ├── mtk-voxel-storage/ -> 16x16x16 体素存储、VoxelPointCloud、稀疏体素 (`SparseVoxelPayload`)、统一体素源 (`VoxelSource`)
│   ├── mtk-voxel/      -> 18x18x18 Padded Apron、流体曲面、平滑 AO、SectionMesher/VoxelWorld、未知方块与 Debug World 生成
│   ├── mtk-sync/       -> RFC v3.1/v3.2 原生 WebSocket 同步客户端 (SyncClient) 与权威服务端 (LiveSyncServer) 控制面、增量流式编码与状态机
│   ├── mtk-resource/   -> VFS、.mcmeta 动图元数据、原版 atlases/*.json 解析
│   ├── mtk-ctm/        -> CTM 规则解析 (OptiFine/Continuity/Chisel/Fusion)、资源栈规则加载与 `CtmSolver` 求解
│   ├── mtk-texture/    -> 矩形装箱 Stitcher、多类别 PBR 图集与 Overlay 烘焙
│   ├── mtk-material/   -> 66 生物群系调色板引擎、规范 PBR 预解码、并行 UV
│   ├── mtk-save/       -> Anvil MCA、NBT、存档空间切片
│   ├── mtk-package/    -> 统一二进制容器、Schema、.mtkcache 读取器与 .mtkscene 读写/裁剪导出
│   ├── libmtk/         -> 极简应用编排层 (Prebake 预编译、Save 流式加载、Scene 网格化、Render 批处理)
│   └── mtk-testkit/    -> 测试用资产解析器与内置 fixtures
├── bindings/
│   ├── mtk-py/         -> 宿主无关 PyO3 Python 绑定 (libmtk_py)
│   ├── mtk-jni/        -> Minecraft 模组与 JVM 端高性能 JNI 原生绑定 (libmtk_jni)
│   └── mtk-wasm/       -> 宿主无关 WebAssembly 绑定（无消费者时按规则 1 删除）
└── adapters/
    ├── mtk-host-memory/-> 宿主连续内存切片安全检查底座
    └── blender/        -> Blender C++ 连续内存直写适配器 (libmtk_blender_dna)
```

---

## 4. 文档索引

- **系统架构设计**：[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)
- **公共 API 参考**：[`docs/API_REFERENCE.md`](docs/API_REFERENCE.md)
- **跨语言绑定设计**：[`docs/BINDINGS_DESIGN.md`](docs/BINDINGS_DESIGN.md)
- **API 暴露面审计**：[`docs/API_SURFACE_AUDIT.md`](docs/API_SURFACE_AUDIT.md)
- **路线图**：[`TODO.md`](./TODO.md)
