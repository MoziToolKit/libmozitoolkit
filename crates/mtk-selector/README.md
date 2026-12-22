# `mtk-selector`

独立原生 3D Minecraft 存档选区器（`winit` + `wgpu` + `egui`），隶属 `libmozitoolkit` Layer 3 桌面工具。

## 核心能力
- 脱离 Minecraft 游戏客户端直接打开本地 Java 版存档，自动定位至玩家上次所在位置（`Data.Player` / `playerdata/*.dat`）或世界出生点。
- **Distant Horizons / Horizon-Rust 启发的全自动多级 LOD 流式引擎 + Core SSOT 全景/近景管线 + 4 层精确 Front-to-Back 深度剥离 OIT**：按当前窗口视锥自动铺满视野（直至 `z_far = 8192` 远裁剪面，缩放全景无圆形截断），默认自动 **16 区块**近景精细（LOD 0）；远/中景区块与 Y-Clip 剖面盖帽统一消费核心 `mtk_voxel::BlockAppearanceResolver` SSOT 读取 `.mtkcache` 预烘焙 `average_color`（同步支持 `TransformedBlocks` 等方块实体、OBJ 模型、内置实体方块与空白多方块占位件，消除与近景的分叉）并采用标准 6 面体贪心合并（无图集采样、正交顶视零侧面顶点开销），近景（LOD 0）与 Blender/WASM **完全共享同一套模型、CTM、动态实体与材质管线**（本地解算旗帜、装饰陶罐、画、物品展示框与地图、书架、`TransformedBlocks`；玩家头颅纯离线零联网，支持内嵌 Base64 PNG 与本地磁盘缓存命中，未命中按原版 UUID 奇偶规则确定性回退内置 Steve / Alex）；支持在右侧栏按容器独立配置完整的 **网格生成与着色选项**，并对**网格分区**（方块表面区块接缝蓝色细线）、**环境光遮蔽 (AO)**（0ms Shader 瞬切）、**CTM 连接纹理**、**动态纹理**、**流体网格化**与**平滑生物群系过渡**提供实时视口预览；不透明/镂空/半透明严格按 `RenderLayer` 分批，半透明层（水、冰、染色玻璃、传送门及远景 LOD/Y-Clip 透明面）统一走 4 层精确 Front-to-Back Depth Peeling OIT + 背面剔除，彻底消除冰水叠层错序与内部背面透出；严格仅加载视锥内区块，采用视锥外 LRU 缓存与并行单块容错 `.mca` 解码。
- 100% 对齐 `Yefira` 模组端的选区样式与交互：`SelectionStyle` 精确青色/警示红选区框、同维度非激活容器灰色参考框、拖拽实时亮绿双框预览、`Pos1/Pos2/Center` 红绿蓝金三轴 3D 实体箭头 Gizmo、清空选区（`X`）、贴合地表的 `49×49×49` 默认预设选区（`C`）、聚焦选区（`V` / `F` / `Home`）、无选区时左键直接拖拽框选、`RMB / ESC` 取消拖拽、256 步 `Ctrl/Cmd+Z` 撤回重做历史栈。
- Blender 风格导航（`MMB` 轨道、`Shift+MMB` 平移、`Ctrl+MMB`/滚轮缩放、`RMB+WASD/QE` 飞行）与 **3D 透视 ↔ 正交顶面** 一键切换（`T` / `Numpad 7`）+ **Y 轴顶部剖切（Y-Clip）**。
- 支持从 Blender 宿主通过 `--session-stdin` 透传当前激活主题配色、`ui_scale` 与外部 JSON 翻译语言包路径（`translation_file` / `--translation-file`；新增语言仅需在插件 `i18n/selector/` 放置 `<locale>.json`，无需重编 Rust，缺失或未传入时优雅回退内置英文），并通过共享 `mtk-ipc` 零网络 OS 本地 IPC（UDS / Windows Named Pipe）实现全部网格/着色设置、选区草稿与锚点状态的双向实时同步，以及显式 **`Apply`** / **`Apply & Close`** / **`Cancel`** 提交。

## 构建与独立运行

```bash
# Release 构建并软链至 MoziToolKit 开发态目录
cargo build-selector
mkdir -p ../MoziToolKit/dev/bin
ln -sf "$(pwd)/target/release/mtk-selector" ../MoziToolKit/dev/bin/mtk-selector

# 独立命令行启动测试
./target/release/mtk-selector --world ../mtk-save-world --cache /path/to/active.mtkcache

# 打包为独立 `py3-none-<platform>` Python Wheel (`libmtk_selector`)
python3 tools/build_wheels.py --selector-only --out-dir target/wheels
```

## Python Wheel 封装 (`libmtk_selector`)
`crates/mtk-selector/python/libmtk_selector/` 提供宿主无关启动器与零网络 OS 本地 IPC 封装（基于 `libmtk_py.LocalIpcServer`，暴露 `open_session()`、`SelectorSession`、`is_available()`、`binary_path()`、`close_all_sessions()`），发布态将原生二进制内嵌于 `libmtk_selector/_bin/` 并由 `MoziToolKit` 作为独立平台 wheel 分发。

详细架构与 IPC 协议参见 [`docs/SELECTOR_DESIGN.md`](../../docs/SELECTOR_DESIGN.md)。
