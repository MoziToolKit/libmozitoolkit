# `mtk-selector` 3D 存档选区器架构与设计规范

## 1. 定位与目标

`mtk-selector` 是 `libmozitoolkit` 工作区内的独立原生 3D 体素选区桌面应用（Layer 3 工具 crate，产出独立二进制 `mtk-selector`），用于**脱离 Minecraft 游戏客户端直接打开本地 Java 版存档，在高性能轻量 3D 视口中可视化导航并框选三维导入区域**，再通过显式提交（`Apply` / `Apply & Close`）将选区同步回宿主（Blender / `MoziToolKit`）。

### 核心设计原则
1. **独立 Sidecar 进程**：绝不嵌入 Blender 进程内弹窗（规避 macOS `AppKit` 主线程限制与跨图形上下文冲突），通过本地 IPC 与宿主通信，同时支持脱离 Blender 独立 CLI 启动。
2. **宿主视觉融合与外部化多语言**：Blender 拉起前提取当前激活主题（`preferences.themes[0]`）、`ui_scale` 并按 Blender 界面语言解析对应外部语言包文件（`i18n/selector/<locale>.json`），通过 session JSON 透传给 `mtk-selector`，实时映射到 `egui::Visuals`、3D 视口配色与全部 HUD 文案（独立启动或未命中键时自动回退内置英文，新增语种无需重编 Rust）。
3. **体素特化轻渲染**：直接 `mmap` 读取 `.mtkcache` 里的 `BakedModelDatabase`、Biome 调色板与 Albedo Atlas（跳过 PBR 法线/ORM/阴影），后台按需流式解压 `.mca` 区块并快速网格化，追求高帧率、低延迟启动。
4. **零阻塞预览**：选区器内不设置未知方块门禁拦截；未知方块统一按 `UnknownBlockStrategy::FallbackCube` 渲染为 `mozi:fallback` 棋盘格，并在底部状态栏亮起**红色警示徽章**（支持展开查看缺失方块列表）。
5. **稳定可控的显式工作流**：不做拖拽松手自动触发重算；用户通过 **`Apply`**（同步至 Blender 且保持窗口打开）、**`Apply & Close`**（同步并退出）、**`Cancel`** 主动提交，并配备完整的选区 **`Undo / Redo`** 历史栈。

---

## 2. 系统拓扑与数据流

```mermaid
flowchart LR
    subgraph Blender["Blender (MoziToolKit)"]
        Prefs["Preferences<br/>use_3d_selector_ui (default=True)"]
        ImportOp["MOZI_OT_import_minecraft_save<br/>(勾选即隐藏手动坐标)"]
        SavePanel["Save Container Panel<br/>Open 3D Selector 按钮"]
        Bridge["bridge/selector.py<br/>主题采集 + 进程管理 + IPC 轮询"]
    end

    subgraph Selector["mtk-selector (独立原生进程)"]
        Proto["protocol.rs<br/>SessionSpec / ThemePalette / IPC"]
        State["state/<br/>Selection / History(Undo/Redo) / Gizmo"]
        Camera["camera.rs<br/>Blender 导航 + 透视/正交顶视"]
        Stream["chunk_stream.rs<br/>后台 .mca 流式解码 + 未知方块统计"]
        Render["render/<br/>wgpu 轻量体素 Pass + 选区 Gizmo Pass"]
        HUD["ui/<br/>egui 主题映射 + HUD + 状态栏红标"]
    end

    Disk[("本地磁盘<br/>.mca 存档 + .mtkcache")]

    Prefs --> ImportOp
    ImportOp --> Bridge
    SavePanel --> Bridge
    Bridge -- "stdin JSON (world, cache, box, theme, ipc)" --> Proto
    Bridge <-- "零网络本地 IPC (mtk-ipc: StateSync / DraftUpdated / Apply / Cancel)" --> Proto
    Disk --> Stream
    Stream --> Render
    State --> Render
    State --> HUD
    Camera --> Render
```

---

## 3. 核心子系统规约

### 3.1 初始视角定位（`mtk-save` 玩家位置解析）
`mtk-save` 提供 `PlayerLocation { pos: [f64; 3], rotation: [f32; 2], dimension: String, name: Option<String> }`：
1. 若宿主传入了初始选区框（例如从 Blender 已有存档容器点“打开 3D 选区器”），直接进入该维度并聚焦选区中心。
2. 否则优先读取 `level.dat` 的 `Data.Player.{Pos, Rotation, Dimension}`，直接落在玩家上次退出位置与视角。
3. 若为多人服务端存档（无 `Data.Player`），扫描 `playerdata/*.dat` 选取最新修改时间的玩家位置。
4. 兜底回退至 `LevelData.spawn`。
5. 若存档目录存在 `yefira_selection.json` 且宿主未指定初始选区，自动读取其边界作为初始选区框。

### 3.2 视口导航与视图模式
- **Blender + Yefira 对齐导航**：
  - `MMB` 轨道旋转（Orbit）；
  - `Shift + MMB` 平移（Pan）；
  - `Ctrl + MMB` / 滚轮缩放（Zoom）；
  - 右键按住 + `WASD / Q / E` 飞行漫游（可选高速移动 `Shift`）；
  - `T` / `Numpad 7`：一键在 **3D 透视视图** 与 **正交顶面视图（Top-Down Ortho）** 间切换；
  - `V` / `F` / `Home`：聚焦当前选区（无选区时聚焦玩家位置或出生点）；
  - `X`：清空当前选区（支持 `Ctrl/Cmd+Z` 撤回）；
  - `C`：在鼠标悬停方块或焦点处生成 `16×16×16` 预设选区（与 Yefira `SelectionBox.presetAbove` 完全一致）。
- **纯顶面平面视图与 Y 轴剖切**：
  - 正交顶面视图与 3D 视图共享同一体素世界，LOD 1/2 网格将 `+Y` 顶面单独前置为连续索引段，正交顶视仅提交顶面索引范围（零侧面/底面顶点着色开销），远距离缩放自动切换至纯色 LOD 1/2 杜绝卡顿与图集闪烁。
  - 配有 **Y 轴顶部剖切滑块（Y-Clip / Ceiling Cut）**，全 LOD 层级统一在 GPU 端实时剔除高于截断高度 `clip_y` 的几何，解决下界基岩顶、地下矿洞与室内建筑遮挡问题。

### 3.3 三维选区与 Undo/Redo 历史栈（100% 对齐 Yefira 样式与操作）
- **选区操作**：
  - **清空与自由框选**：按 `X` 清空选区后，鼠标悬停方块即亮起 Yefira 发光青色框（`0xFF00FFEE`），直接**左键拖拽**即可创建新选区（也可在已有选区时用 `Shift + 左键` 直接重绘）；拖拽中按**右键或 `ESC`** 立即取消。
  - **Yefira 风格选区框与双框预览**：采用 `SelectionStyle.java` 精确 sRGB→Linear 配色与自适应粗边 3D 框线——已提交选区为青色（`0xE600FFFF` 描边 / `0x3300FFFF` 填充，超限时警示红 `0xF0FF2222`），拖拽 Gizmo 时保留青色原框并同步绘制亮绿色预览框（`0xE600FF00`），框选新建时为翠绿（`0xFF00FF55`）并标注起止角点。
  - **Yefira 风格三轴 3D 箭头 Gizmo**：在 `Pos1`、`Pos2` 与 `Center` 绘制红（`0xFFFF3333`）/绿（`0xFF33FF33`）/蓝（`0xFF3388FF`）实体 3D 箭杆 + 圆锥箭头与金色中心块（`0xFFFFCC00`，悬停亮黄 `0xFFFFFF55`，始终置顶），1 格整数吸附调角点或整体平移。
  - **精确微调**：HUD 侧栏支持直接输入/拖动 `Min (X, Y, Z)`、`Max (X, Y, Z)`、清空（`X`）、生成 `16³` 预设（`C`）及切换维度；底部左下角同步显示 Yefira 风格实时选区/拖拽状态条。
- **操作回退（`SelectionHistory`）**：
  - 每次原子修改（新建、清空、预设、Gizmo 拖拽松手、坐标栏提交、维度切换、读取 Yefira 选区）压入历史栈，支持 `Ctrl/Cmd+Z` 撤回、`Ctrl/Cmd+Shift+Z` / `Ctrl+Y` 重做与 `Reset` 恢复初始状态。

### 3.4 多级 LOD 轻量化体素渲染与严格视锥流式加载
- **并行容错存档流式解码**：
  - `mtk-save::SaveBoxStreamLoader::load_chunk_sections_only` 跳过实体 `.mca` 与地图文件、按 `.mca` 文件分组读取原始压缩块后由 Rayon 并行解压与 NBT 解析，且单区块故障严格隔离，杜绝单块异常导致相邻区块出现空洞。
- **全自动四级 LOD 渲染管线（参考 Distant Horizons / Horizon-Rust）**：
  - **LOD 0（近景精细，自动 `16` 区块 / `256` 格）**：完整 `BakedModelDatabase` 实体模型 + Albedo/Overlay 图集渲染（不透明/Cutout 前向排序 + 4 层 Front-to-Back 深度剥离 OIT 半透明层）。
  - **LOD 1（中景，`16..32` 区块，`1×1×1` 标准 6 面体 + `.mtkcache` `average_color` 贪心合并）**：无复杂模型与图集采样，20 字节紧凑顶点 + 生物群系染色，单 Draw Call 绘制，与 LOD 0 共享相同方向光影。
  - **LOD 2 / LOD 3（远景 `32..64` 区块 `2×2×2` / 超远 `> 64` 区块 `4×4×4` 降采样 6 面体 + `average_color` 贪心合并）**：视口范围随相机缩放自动扩展至整个窗口（直至 `z_far = 8192` 远裁剪面），GPU 驱逐永不裁切视锥内可见瓦片，消除全景俯瞰时的圆形截断。
- **严格视锥加载与迟滞 LRU 缓存**：
  - **加载**：严格仅排队与当前相机视锥相交的区块（绝不加载相机背后或视野外隐藏环），先快速填充 LOD 1/2 铺满视野，再就近无缝升级为 LOD 0。
  - **卸载**：采用距离迟滞 + LRU 显存上限（不会因轻微转头立即销毁已加载区块），远去的 LOD 0 平滑降级回已缓存的 LOD 1（零闪白、零空洞）。
- **未知方块处理**：
  - 绝不中断加载或弹窗阻断预览。
  - 区块加载器同步调用 `mtk_voxel::scan_unknown_blocks_in_sections` 汇总已加载区域内的未知方块状态。
  - 一旦存在未知方块，底部状态栏立即显示**红色警示胶囊**（使用主题 `error` 红色，文案如 `⚠ 12 unknown blocks`），点击/悬停可展开缺失方块列表。

### 3.5 主题透传与 IPC 通信协议
- **启动输入（`SessionConfig` JSON）**：
  - 通过 `--session-file <path>` 或 `--session-stdin` 传入，也可通过独立 CLI 参数 `--world <dir> --cache <path>` 直接运行。
  - 包含：`world_dir`, `cache_path`, `skin_cache_dir`, `dimension`, `initial_selection` (`Option<[i32; 6]>`), `ipc_url` (`Option<String>`，`ipc://...` 本地 UDS / Windows Named Pipe 端点), `translation_file` (`Option<PathBuf>`), `ui_scale`, `theme` (`ThemePalette`), `meshing_options` (`MeshingOptions`), `targets` (`Vec<TargetContainer>`), `active_target_id`。
- **IPC 消息（零网络 OS 本地 IPC：`mtk-ipc` 长度前缀 UTF-8 JSON 帧，macOS/Linux UDS + Windows Named Pipe）**：
  - Selector → Host：
    - `{"type":"draft_updated","revision":1,"target_id":null|"<save_uuid>","dimension":"overworld","min":[...],"max":[...],"meshing_options":{...},"anchor":{...}}`（实时双向同步网格/着色设置、选区草稿与锚点状态回宿主面板，不触发 `.mca` 重建）
    - `{"type":"target_selected","target_id":null|"<save_uuid>"}`（在 3D Selector 中切换绑定目标容器）
    - `{"type":"commit_anchor","target_id":"<save_uuid>","anchor_mc":[x,y,z],"compensate_in_place":true}`（将新世界锚点即时应用为容器本地原点，零 `.mca` 重建）
    - `{"type":"apply","target_id":null|"<save_uuid>","dimension":"overworld","min":[...],"max":[...],"meshing_options":{...}}`（`target_id = null` 时新建容器并自动绑定；`Some(uuid)` 时原地更新对应容器的选区边界与网格/着色参数，窗口保持开启）
    - `{"type":"apply_and_close","target_id":null|"<save_uuid>","dimension":"overworld","min":[...],"max":[...],"meshing_options":{...}}`（新建或更新容器并关闭窗口）
    - `{"type":"cancel"}`（用户取消，无副作用关闭）
  - Host → Selector（双向实时状态同步）：
    - `{"type":"sync_status","busy":true|false,"message":"..."}`（用于同步期间在主按钮上显示状态反馈）
    - `{"type":"state_sync","revision":1,"targets":[...],"active_target_id":null|"<save_uuid>"}`（Blender 场景内同存档容器增/删/改名、面板参数/边界修改或锚点 Helper 变化后实时事件推送，带单调修订号防回声；每个容器携带独立 `meshing_options` 与 `anchor` 状态，已绑定容器立即同步至侧栏与 3D 视口，其他同维度容器在视口中显示为灰色参考框）
    - `{"type":"close"}`（宿主请求优雅退出）

---

## 4. Blender 插件侧集成规约（`../MoziToolKit`）

1. **全局偏好设置（`ui/preferences.py`）**：
   - 新增 `use_3d_selector_ui: BoolProperty(default=True)`（默认开启 3D 选区器）。
2. **导入存档对话框（`operators/save/op_import_save.py`）**：
   - 新增 `use_selector_ui: BoolProperty`（`invoke()` 时默认继承全局偏好设置）。
   - 勾选时隐藏手动坐标输入与「网格生成与着色选项」，统一交由 3D 选区器按容器粒度实时预览与调整；点击确认后启动 `mtk-selector` 并在 Blender 注册非阻塞 `bpy.app.timers` 监听 IPC `Apply` / `ApplyAndClose`。
   - 取消勾选时显示原有手动 `Dimension` / `Min Coordinate` / `Max Coordinate` 与「网格生成与着色选项」，走直接导入流程。
3. **存档容器面板（`ui/panel_save.py`）**：
   - 在 `MOZI_PT_save_container_*` 及侧边栏 `MOZI_PT_view3d_save_container` 提供 **`Open 3D Selector`** 按钮，传入当前容器的 `world_dir`、`dimension`、`min_coord`、`max_coord` 与 `save_uuid`；收到 `Apply` 后原地刷新对应容器网格。

---

## 5. 目录结构与无头测试隔离

```text
crates/mtk-selector/
├── Cargo.toml
└── src/
    ├── main.rs            # CLI / stdin JSON 解析与运行入口
    ├── protocol.rs        # SessionConfig、ThemePalette、基于 mtk-ipc 的双向控制面协议
    ├── state/
    │   ├── mod.rs         # SelectorAppState（选区、维度、视图模式、未知方块统计）
    │   ├── history.rs     # SelectionHistory (Undo / Redo / Reset)
    │   └── gizmo.rs       # 选区 6 面/角点/中心轴拾取与 1 格吸附推拉
    ├── camera.rs          # Blender 导航相机 + 透视/正交顶视切换
    ├── chunk_stream.rs    # 后台 .mca 流式加载 + 轻量网格化 + 未知方块聚合
    ├── render/
    │   ├── mod.rs         # wgpu 上下文、Swapchain、Atlas 纹理上传
    │   ├── voxel_pass.rs  # 体素不透明/半透明管线 & WGSL
    │   ├── gizmo_pass.rs  # 3D 选区框、面高亮、网格线、坐标轴
    │   └── shaders/
    │       ├── voxel.wgsl
    │       └── gizmo.wgsl
    └── ui/
        ├── mod.rs         # egui-wgpu 集成与事件路由
        ├── theme.rs       # ThemePalette → egui::Visuals 映射
        ├── hud.rs         # 顶部视图/剖切条、右侧选区/Undo/Apply 悬浮面板
        └── status_bar.rs  # 底部状态栏与红色未知方块警示徽章
```

- 纯逻辑模块（`protocol`, `state`, `camera`, `ui/theme`）零 GPU 依赖，在无头 CI 环境下执行 `cargo test -p mtk-selector` 全量通过。
- **Wheel 打包与分发（`libmtk_selector`）**：
  - Python 宿主无关封装位于 `crates/mtk-selector/python/libmtk_selector/`，产出 `py3-none-<platform>` 平台 wheel（将原生 `mtk-selector[.exe]` 内嵌在 `libmtk_selector/_bin/` 内，自动处理 Unix `+x` 权限自愈、Windows `CREATE_NO_WINDOW`、stderr 环形排空防死锁，并通过 `libmtk_py.LocalIpcServer` 走零网络 OS 本地 IPC 通信）。
  - 统一由 `python3 tools/build_wheels.py`（或 `--selector-only`）与 6 平台发布矩阵（`.github/workflows/wheels-release.yml`）同步打标发布，随 `libmtk_py`、`libmtk_blender_dna` 一并打入 Blender Extension 各平台包并由 `build_info.json` 锁定版本。
  - 日常开发态通过 `cargo build-selector` 编译并由 `../MoziToolKit/dev/loader.py` 直挂 `crates/mtk-selector/python/` 与 `../MoziToolKit/dev/bin/mtk-selector` 软链，即改即测。
