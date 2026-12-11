# `mtk-selector` 3D 存档选区器架构与设计规范

## 1. 定位与目标

`mtk-selector` 是 `libmozitoolkit` 工作区内的独立原生 3D 体素选区桌面应用（Layer 3 工具 crate，产出独立二进制 `mtk-selector`），用于**脱离 Minecraft 游戏客户端直接打开本地 Java 版存档，在高性能轻量 3D 视口中可视化导航并框选三维导入区域**，再通过显式提交（`Apply` / `Apply & Close`）将选区同步回宿主（Blender / `MoziToolKit`）。

### 核心设计原则
1. **独立 Sidecar 进程**：绝不嵌入 Blender 进程内弹窗（规避 macOS `AppKit` 主线程限制与跨图形上下文冲突），通过本地 IPC 与宿主通信，同时支持脱离 Blender 独立 CLI 启动。
2. **宿主视觉融合**：Blender 拉起前提取当前激活主题（`preferences.themes[0]`）、`ui_scale` 与界面语言，通过 session JSON 透传给 `mtk-selector`，实时映射到 `egui::Visuals` 与 3D 视口配色（独立启动时回退到内置 Blender Dark 主题）。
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
    Bridge <-- "本地 TCP/IPC JSONL (Apply / Confirm / Cancel)" --> Proto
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
- **Blender 风格导航**：
  - `MMB` 轨道旋转（Orbit）；
  - `Shift + MMB` 平移（Pan）；
  - 滚轮缩放（向鼠标悬停/焦点平滑缩放）；
  - 右键按住 + `WASD / Q / E` 飞行漫游（可选高速移动 `Shift`）；
  - `Numpad 7` / `T`：一键在 **3D 透视视图** 与 **正交顶面视图（Top-Down Ortho）** 间切换；
  - `Numpad 5` / `O`：切换透视 / 正交投影；
  - `Home` / `F`：聚焦当前选区或玩家位置。
- **纯顶面平面视图与 Y 轴剖切**：
  - 正交顶面视图与 3D 视图共享同一体素世界，正交顶视下仅渲染 `+Y` 朝向面（剔除侧面与底面），获得清爽直观的平面地图视野。
  - 配有 **Y 轴顶部剖切滑块（Y-Clip / Ceiling Cut）**，自动剔除高于截断高度 `clip_y` 的几何，解决下界基岩顶、地下矿洞与室内建筑遮挡问题。

### 3.3 三维选区与 Undo/Redo 历史栈
- **选区操作**：
  - **框选新建**：`Shift + 左键` 射线拾取地面/方块表面（悬停时带青色高亮方块框），拖拽创建三维包围盒。
  - **Yefira 风格三轴 3D 箭头 Gizmo**：在 `Pos1`（最小角点）、`Pos2`（最大角点）与 `Center`（选区中心）各绘制红/绿/蓝实体 3D 圆柱箭杆 + 圆锥箭头与金色中心块（始终置顶，不被地形遮挡），采用屏幕空间 2D 线段拾取与悬停亮黄高亮，拖拽按 **1 格整数吸附**调角点或整体沿 X/Y/Z/XZ 平移。
  - **精确微调**：HUD 侧栏支持直接输入/拖动 `Min (X, Y, Z)`、`Max (X, Y, Z)` 以及切换维度。
- **操作回退（`SelectionHistory`）**：
  - 每次用户完成一次原子修改（鼠标拖拽松手、Gizmo 推拉松手、坐标栏提交、维度切换、读取 Yefira 选区），压入历史栈。
  - 支持 `Ctrl/Cmd+Z` 撤回、`Ctrl/Cmd+Shift+Z` / `Ctrl+Y` 重做、以及 `Reset` 一键恢复打开时的初始选区。

### 3.4 轻量化体素渲染与未知方块状态栏提示
- **渲染管线（`wgpu`）**：
  - 仅加载 `.mtkcache` 中的 Albedo / Overlay Atlas（动画取第 0 帧）与 Biome 调色板，采用**双 Pass 分离渲染**：Pass 1A（不透明 + Alpha-Cutout，写深度、由近及远绘制）+ Pass 1B（水/染色玻璃/冰半透明，关闭深度写入、双面、由远及近排序混合），极简 WGSL 着色器：`Albedo * BiomeTint * DirectionalLambert * BakedAO`。
  - 后台线程池按 **视锥体优先（Frustum-First）** 顺序流式加载可见区块，GPU 侧自动卸载视野外远距离 Tile 并同步回传给加载线程清理缓存，确保移出再移回始终可重新加载。
- **未知方块处理**：
  - 绝不中断加载或弹窗阻断预览。
  - 区块加载器同步调用 `mtk_voxel::scan_unknown_blocks_in_sections` 汇总已加载区域内的未知方块状态。
  - 一旦存在未知方块，底部状态栏立即显示**红色警示胶囊**（使用主题 `error` 红色，文案如 `⚠ 12 unknown blocks`），点击/悬停可展开缺失方块列表。

### 3.5 主题透传与 IPC 通信协议
- **启动输入（`SessionConfig` JSON）**：
  - 通过 `--session-file <path>` 或 `--session-stdin` 传入，也可通过独立 CLI 参数 `--world <dir> --cache <path>` 直接运行。
  - 包含：`world_dir`, `cache_path`, `dimension`, `initial_selection` (`Option<[i32; 6]>`), `ipc_addr` (`Option<String>`), `language`, `ui_scale`, `theme` (`Option<ThemePalette>`)。
- **IPC 消息（JSON Lines over Localhost TCP）**：
  - Selector → Host：
    - `{"type":"apply","dimension":"overworld","min":[...],"max":[...]}`（触发 Blender 导入/刷新，窗口保持开启）
    - `{"type":"apply_and_close","dimension":"overworld","min":[...],"max":[...]}`（触发导入/刷新并关闭窗口）
    - `{"type":"cancel"}`（用户取消，无副作用关闭）
  - Host → Selector（可选反馈）：
    - `{"type":"sync_status","busy":true|false,"message":"..."}`（用于同步期间在 Apply 按钮上显示状态反馈）

---

## 4. Blender 插件侧集成规约（`../MoziToolKit`）

1. **全局偏好设置（`ui/preferences.py`）**：
   - 新增 `use_3d_selector_ui: BoolProperty(default=True)`（默认开启 3D 选区器）。
2. **导入存档对话框（`operators/save/op_import_save.py`）**：
   - 新增 `use_selector_ui: BoolProperty`（`invoke()` 时默认继承全局偏好设置）。
   - 勾选时隐藏手动坐标输入控件，点击确认后启动 `mtk-selector` 并在 Blender 注册非阻塞 `bpy.app.timers` 监听 IPC `Apply` / `ApplyAndClose`。
   - 取消勾选时显示原有手动 `Dimension` / `Min Coordinate` / `Max Coordinate` 输入控件，走直接导入流程。
3. **存档容器面板（`ui/panel_save.py`）**：
   - 在 `MOZI_PT_save_container_*` 及侧边栏 `MOZI_PT_view3d_save_container` 提供 **`Open 3D Selector`** 按钮，传入当前容器的 `world_dir`、`dimension`、`min_coord`、`max_coord` 与 `save_uuid`；收到 `Apply` 后原地刷新对应容器网格。

---

## 5. 目录结构与无头测试隔离

```text
crates/mtk-selector/
├── Cargo.toml
└── src/
    ├── main.rs            # CLI / stdin JSON 解析与运行入口
    ├── protocol.rs        # SessionConfig、ThemePalette、IPC JSONL 协议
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
- 构建产物通过 `.cargo/config.toml` 别名 `cargo build-selector` 编译并软链至 `../MoziToolKit/dev/bin/mtk-selector`。
