# `mtk-selector`

独立原生 3D Minecraft 存档选区器（`winit` + `wgpu` + `egui`），隶属 `libmozitoolkit` Layer 3 桌面工具。

## 核心能力
- 脱离 Minecraft 游戏客户端直接打开本地 Java 版存档，自动定位至玩家上次所在位置（`Data.Player` / `playerdata/*.dat`）或世界出生点。
- 直读 `.mtkcache` Albedo/Overlay 图集与烘焙模型库，采用**不透明 + 半透明双 Pass 渲染**（水/染色玻璃按远近排序正确混合）与 **视锥体优先流式加载 / 视野外自动卸载**；无未知方块门禁拦截，统一以 `mozi:fallback` 棋盘格占位显示并在状态栏弹出红色警示徽章。
- Blender 风格导航（`MMB` 轨道、`Shift+MMB` 平移、`Ctrl+MMB`/滚轮缩放、`RMB+WASD/QE` 飞行）与 **3D 透视 ↔ 正交顶面（+Y 表面剔除）** 一键切换（`T` / `Numpad 7`）+ **Y 轴顶部剖切（Y-Clip）**。
- 对齐 `Yefira` 模组端的 **`Pos1` / `Pos2` / `Center` 三轴 3D 实体箭头 Gizmo**（屏幕空间 2D 线段拾取、始终置顶、1 格整数吸附）、`Shift+左键` 重绘选区（带青色悬停方块提示）、`Ctrl/Cmd+Z` 撤回与重做历史栈。
- 支持从 Blender 宿主通过 `--session-stdin` 透传当前激活主题配色、`ui_scale` 与界面语言，并通过本地 JSONL IPC 执行显式 **`Apply`** / **`Apply & Close`** / **`Cancel`** 同步。

## 构建与独立运行

```bash
# Release 构建并软链至 MoziToolKit 开发态目录
cargo build-selector
mkdir -p ../MoziToolKit/dev/bin
ln -sf "$(pwd)/target/release/mtk-selector" ../MoziToolKit/dev/bin/mtk-selector

# 独立命令行启动测试
./target/release/mtk-selector --world ../mtk-save-world --cache /path/to/active.mtkcache
```

详细架构与 IPC 协议参见 [`docs/SELECTOR_DESIGN.md`](../../docs/SELECTOR_DESIGN.md)。
