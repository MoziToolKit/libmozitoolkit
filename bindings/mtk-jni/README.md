# `mtk-jni` (Java Native Interface Bindings for libmtk)

[![Rust](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](https://www.rust-lang.org/)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/License-GPL--3.0--or--later-blue.svg)](https://www.gnu.org/licenses/gpl-3.0.html)

**`mtk-jni`** 是 `libmozitoolkit` 原生核心的高性能 Java Native Interface (JNI) 绑定 Crate。
作为专为 Minecraft 服务端伴生模组（[`yefira`](https://github.com/MoziToolKit/yefira)）与 JVM 数据管道量身打造的跨平台底层扩展，它将 Protocol v5（`0x05`）二进制流式封包、xxHash64 权威指纹计算、静态实体原版 NBT 统一解码与多线程异步 WebSocket/IPC 服务端（`LiveSyncServer`）全量下沉至 Rust 原生层，消除 JVM 垃圾回收（GC）暂停与低效对象分配。

---

## 1. 核心架构与设计原则

```
┌────────────────────────────────────────────────────────┐
│             Minecraft (Yefira Mod / JVM)               │
│     CanonicalVoxelScanner  │  BlockEntitySerializer    │
│             ▲                        ▲                 │
│             │ JNI Primitive Arrays   │ String Arrays   │
│             ▼                        ▼                 │
│         NativeSync.java (JNI Bridge Interface)         │
└───────────────────────────┬────────────────────────────┘
                            │ JNI Call (C-ABI / Opaque Handle IDs)
                            ▼
┌────────────────────────────────────────────────────────┐
│                   libmtk_jni (Rust)                    │
│  ┌───────────────────┐    ┌─────────────────────────┐  │
│  │ nativeXxHash64    │    │ nativeServer*           │  │
│  └───────────────────┘    └────────────┬────────────┘  │
│                                        ▼               │
│                          HandleTable<LiveSyncServer>   │
│                          LiveSyncServer (mtk-sync)     │
│                            - Multi-client WebSocket    │
│                            - Zstd Chunk Streaming      │
│                            - Delta Batch & BlockEntity │
└────────────────────────────────────────────────────────┘
```

- **零拷贝原生数据摄取 (Zero-Copy Ingestion)**：直接消费 Java 原始基本类型数组（`int[]`, `byte[]`）与字符串数组，无需在 JVM 堆上反复构建昂贵的数据包 DTO。
- **句柄表生命周期安全 (HandleTable Safety)**：通过单调递增不透明句柄 ID 索引 `Arc<LiveSyncServer>`，避免跨线程轮询与停服时的悬垂指针解引用；停服后旧句柄自动失效并安全返回空/未运行状态。
- **单一事实源指纹 (SSOT State Hash)**：由 Rust 原生执行 100% 字节级一致的 xxHash64 稀疏指纹计算，确保三端自愈校验严格对齐。
- **纯原生多线程网络服务**：内置独立的多线程 WebSocket 服务端（基于 `tungstenite` 与线程安全代际控制），绝不阻塞 Minecraft 游戏主刻时钟（Server Tick Loop）。
- **极简紧凑体积**：通过 Cargo 特性隔离裁剪客户端与网格化模块，产出体积小于 2MB 的纯净轻量动态链接库。

---

## 2. Java 映射契约 (`NativeSync.java`)

Java 端对应类路径为 `com.mozi1924.yefira.encoder.NativeSync`。

### 2.1 基础、ABI 握手与哈希运算
```java
// JNI ABI 签名握手（加载后立即校验，不匹配即拒绝加载避免 JVM SIGSEGV）
public static native String nativeGetAbiSignature();

// 权威 xxHash64 计算
public static native long nativeXxHash64(byte[] data, long seed);
```

### 2.2 服务端生命周期控制
```java
// 启动 LiveSyncServer 实例（支持本地 IPC 与可选 WebSocket 监听），返回不透明句柄 ID（失败返回 0）
public static native long nativeServerStart(
    boolean enableIpc, String worldName, String mcVersion, String loader, String dimension,
    boolean requireTokenOnIpc,
    boolean enableWs, String host, int port, String token, boolean allowLoopback
);

// 查询本地 IPC URL 与更新实例发现元数据
public static native String nativeServerGetIpcUrl(long handle);
public static native void nativeServerUpdateMetadata(
    long handle, String worldName, String mcVersion, String loader, String dimension
);

// 停止服务端实例并注销句柄（安全释放底层 TCP 端口、IPC 端点与工作线程）
public static native void nativeServerStop(long handle);

// 动态启停 WebSocket 监听与热更新鉴权配置（保持本地 IPC 连接不中断）
public static native boolean nativeServerStartWs(long handle, String host, int port);
public static native void nativeServerStopWs(long handle);
public static native void nativeServerUpdateAuth(
    long handle, String token, boolean allowLoopback, boolean requireTokenOnIpc
);

// 运行状态、传输通道状态与端口/连接数查询
public static native boolean nativeServerIsRunning(long handle);
public static native boolean nativeServerIsIpcRunning(long handle);
public static native boolean nativeServerIsWsRunning(long handle);
public static native int nativeServerGetPort(long handle);
public static native int nativeServerGetClientCount(long handle);
public static native int nativeServerGetIpcClientCount(long handle);
public static native int nativeServerGetWsClientCount(long handle);
```

### 2.3 选区与数据流式提交
```java
// 设置选区包围盒与维度
public static native void nativeServerSetSelection(
    long handle, int minX, int minY, int minZ, int sizeX, int sizeY, int sizeZ, String dimension
);

// 清空当前选区
public static native void nativeServerClearSelection(long handle);

// 全量基线流式推送（自动计算 state_hash、Zstd 分块编码与下发；包含方块实体原生 NBT 载荷）
public static native boolean nativeServerSubmitBaseline(
    long handle, long clientId,
    int minX, int minY, int minZ, int sizeX, int sizeY, int sizeZ,
    String dimension,
    int[] rawStates, String[] statePalette,
    int[] rawBiomes, String[] biomePalette,
    int[] entityCoords, byte[][] entityPayloads,
    String[] staticEntityUuids, byte[][] staticEntityNbts
);

// 增量变动批量广播（自动注册调色板并下发 DeltaOp / DeltaBlockEntity 原生 NBT 载荷）
public static native void nativeServerSubmitDeltas(
    long handle,
    int[] relCoords, String[] stateStrings,
    int[] entityCoords, byte[][] entityPayloads
);

// 广播预编码的原始协议帧
public static native void nativeServerBroadcastPacket(long handle, byte[] data);
```

### 2.4 Protocol v5–v7 静态实体与实体方块能力协商与流式推送
```java
// 查询所有已连接客户端在 Hello 握手中声明的静态实体类型并集（如 minecraft:painting, minecraft:item_frame）
public static native String[] nativeServerGetSubscribedEntities(long handle);

// 查询所有已连接客户端在 Hello 握手中声明的实体方块类型并集（如 minecraft:banner, yuushya:showblockentity）
public static native String[] nativeServerGetSubscribedBlockEntities(long handle);

// 增量推送静态实体新增/更新（原版 NBT）与 UUID 删除（0x14），并自动失效服务端 state_hash
public static native boolean nativeServerPushStaticEntityDelta(
    long handle, String[] upsertUuids, byte[][] upsertNbtPayloads, String[] removalUuids
);

// 显式失效服务端缓存的 state_hash（用于无客户端连接期间的离线编辑防护）与查询状态
public static native void nativeServerInvalidateStateHash(long handle);
public static native boolean nativeServerHasValidStateHash(long handle);
```

### 2.5 Protocol v5 事件轮询
```java
// 原生事件轮询 (client_connected=1, client_disconnected=2, baseline_requested=3, client_resync=4, warning=5)
public static native ServerEvent[] nativeServerPollEvents(long handle);
```

---

## 3. 跨平台打包与发布矩阵

动态链接库由 GitHub Actions CI 自动交叉编译并预先打包进 `yefira` 模组 Jar 内的 `/natives/<platform>/` 资源目录：

| 平台目录 | 目标架构 | 编译产物名称 |
| :--- | :--- | :--- |
| `natives/macos-arm64/` | macOS Apple Silicon (ARM64) | `libmtk_jni.dylib` |
| `natives/macos-x64/` | macOS Intel (x86_64) | `libmtk_jni.dylib` |
| `natives/linux-x64/` | Linux glibc (x86_64) | `libmtk_jni.so` |
| `natives/linux-arm64/` | Linux glibc (AArch64) | `libmtk_jni.so` |
| `natives/windows-x64/` | Windows (x86_64) | `mtk_jni.dll` |
| `natives/windows-arm64/` | Windows (ARM64) | `mtk_jni.dll` |

`NativeSync` 在模组启动时，按以下优先级定位动态库，并在加载后立即调用 `nativeGetAbiSignature()` 校验 ABI 一致性（若缺失符号或签名不匹配则拒绝启用并记录明确错误，防止跨版本签名错配导致 JVM `SIGSEGV`）：
1. 系统显式属性指定：`-Dmtk.jni.path=/path/to/libmtk_jni.dylib`（Gradle 开发测试与服务端运行任务会自动注入兄弟工作区产物；缺失或 ABI 错配时立即失败）
2. 显式开发覆盖：`-Dyefira.useDevNative=true` 时探测工作区相对路径 `target/release/`
3. 模组 Jar 内部嵌套资源 `/natives/<platform>/<lib>` 解压至临时目录加载（确保打包产物优先使用自身匹配的原生库）
4. 本地开发工作区相对路径回退（仅当 Jar 未内置 `/natives/` 时启用）
5. 回退 `java.library.path` (`System.loadLibrary("mtk_jni")`)

---

## 4. 本地构建与测试

```bash
# 编译 Release 动态库
cargo build --release -p mtk-jni

# 运行 mtk-jni 单元测试
cargo test -p mtk-jni
```
