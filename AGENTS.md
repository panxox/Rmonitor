# Rmonitor — Agent Engineering Guidelines & Boundaries (`AGENTS.md`)

> 本文件用于约束所有在本仓库工作的 AI Agent，明确项目范围、技术红线、质量门禁与迭代审查流程，防止越界修改、引入不安全依赖或陷入无限审查循环。

---

## 1. 项目定位与范围边界 (Scope & Non-Goals)

### 核心目标 (In-Scope)
- 使用 **Rust** 编写一个轻量级 **Windows 10/11** 系统监控工具，**仅在任务栏显示**，不创建常规桌面窗口，不出现在 `Alt+Tab` 列表或任务栏应用按钮中。
- 实时监控 5 项核心信息：
  1. **网络速度**（实时上传 / 下载，单位自适应 `B/s` ~ `G/s`）
  2. **CPU 占用率**（%）
  3. **GPU 占用率**（%，跨 NVIDIA / AMD / Intel 通用）
  4. **内存占用率**（%，标签显示为简约中文 `内存`）
  5. **当前天气**（城市名 + 当前气温 °C，基于 WinHTTP 零依赖异步拉取，无网络时优雅降级显示 `--°C`）
- **交互与配置**：
  - 任务栏右键菜单保持极简：仅展示 **今日流量总记录**（上传/下载/合计，按日持久化）、**设置主界面**、**开机自启动** 与 **退出**。
  - 点击“设置主界面”按需弹出原生轻量 Win32 设置面板（关闭后不常驻桌面），集中管理显示项开关、本机全部已安装字体下拉选择（`EnumFontFamiliesExW`）、字号、外观主题、刷新频率、水平位置微调、天气城市与手动刷新、今日流量清零，所有配置持久化为本地 JSON。
- **视觉标准（简约美观）**：
  - 适配 Windows 11 标准 48px 任务栏高度，双行紧凑排版。
  - 等宽数字（`Cascadia Mono` / `Consolas`）防止数值变化时横向抖动。
  - 自动跟随系统浅色 / 深色任务栏主题（`SystemUsesLightTheme`）。
  - 启用 `Per-Monitor V2` DPI 感知与离屏双缓冲绘制，杜绝闪烁与模糊。

### 明确禁止事项 (Non-Goals & Hard Red Lines)
- ❌ **严禁捆绑或加载任何内核驱动**（如 `WinRing0.sys`、`PawnIO` 等），保持软件 100% 纯用户态绿色安全。
- ❌ **严禁强制 UAC 提权**（软件必须在普通用户权限下可正常启动和运行）。
- ❌ **严禁引入重型 GUI 运行时**（禁止 Electron、WebView2、Tauri、CEF 或高显存占用的 3D 引擎）。
- ❌ **严禁仅支持单一显卡厂商**（禁止强依赖 NVIDIA 专属 NVML 作为唯一 GPU 数据源）。
- ❌ **严禁使用 Windows 11 已废弃的 COM DeskBand** 机制。
- ❌ **严禁在 `x86_64-pc-windows-gnu` 工具链下引入仅支持 MSVC 的 C/C++ 绑定**。

---

## 2. 强制开发工作流 (Strict Plan → Code → Review Loop)

每次功能迭代必须严格遵守以下四阶段纪律，不得跳步：

1. **阶段 A：编码前规划 (Plan)**
   - 动手写代码前，必须先列出本轮的目标、涉及文件、吸收的上一轮审查意见、技术方案与验收标准，并记录到开发日志中。
2. **阶段 B：编码与自验 (Code & Verify)**
   - 按规划实现代码并修复上一轮审查中确认的问题。
   - 必须通过 `cargo check` 与 `cargo test`（确保无编译错误、测试全绿）。
3. **阶段 C：只读代码审查 (Read-Only Code Review)**
   - **绝对红线：审查阶段严禁修改任何源代码文件！**
   - 审查必须按严重程度分级给出可执行建议：
     - `[P0 严重]`：内存安全 / `unsafe` UB / 崩溃 / 死锁 / 资源泄漏
     - `[P1 重要]`：功能缺陷 / 兼容性问题 / 明显性能瓶颈
     - `[P2 优化]`：代码整洁度 / 细节打磨 / 未来扩展建议
4. **阶段 D：迭代收敛、终止条件与自动推送 (Termination Gate & Auto-Push)**
   - 将本轮审查的 `P0`/`P1` 建议带入**下一次**编码任务修复。
   - **终止条件**：当全部核心功能完成、构建与测试通过，且最终审查中 **`P0 = 0` 且 `P1 = 0`** 时，结束迭代并交付（`P2` 建议仅记录为后续优化项，避免无限循环）。
   - **自动提交与推送（已获用户永久授权）**：每轮迭代满足终止条件且验证通过后，自动检查 `git status`（严禁提交密钥、临时文件或 `/target` 产物），使用规范的 Conventional Commit 信息提交变更，并自动执行 `git -c http.version=HTTP/1.1 push origin main` 推送至远程仓库（如遇瞬时网络重置可重试一次），无需用户每次手动提醒。

---

## 3. 代码安全与 Rust / Win32 工程规范

1. **`unsafe` 最小化与对齐保证**：
   - 所有 Win32 FFI 调用必须封装在最小作用域内。
   - 禁止将低对齐缓冲区（如 `Vec<u8>`）强转为高对齐结构体指针（如含 `f64`/指针的 PDH 结构）；必须使用满足对齐要求的类型（如 `Vec<u64>` 或 `MaybeUninit<T>`）。
2. **句柄与 GDI 资源零泄漏**：
   - 所有 `PDH_HQUERY`、`HFONT`、`HBITMAP`、`HDC`、`HBRUSH`、`HMENU`、`HWND`、`HANDLE` 必须通过 RAII (`Drop`) 或明确的成对释放逻辑管理，禁止在 `WM_PAINT` 中反复创建却不销毁 GDI 对象。
3. **线程模型与响应性**：
   - 所有可能阻塞的采样（PDH、WMI、IP Helper）必须在**后台采集线程**运行，严禁在 Win32 UI 主消息循环中直接执行同步 WMI/PDH 查询。
   - 主线程与采集线程通过 `Arc<Mutex<SystemSnapshot>>` + `PostMessageW` 异步通信。
4. **健壮性与异常恢复**：
   - 必须通过命名互斥锁（`CreateMutexW`）保证单实例运行。
   - 必须监听 `TaskbarCreated` 广播消息，在 `explorer.exe` 重启后自动重新挂载任务栏窗口。
   - 必须监听 `WM_SETTINGCHANGE` / `WM_DPICHANGED`（或定时检测主题/任务栏几何变化），动态适应主题切换与任务栏布局变化。
5. **优雅降级**：
   - 任意单项传感器（GPU、CPU 温度、网卡）读取失败时，不得 `panic!`，必须安全返回 `None` 或 `0` 并在界面优雅展示（如 `--°C`、`--%`）。

---

## 4. 目录与模块边界

```text
src/
├── main.rs         # 入口、单实例锁、DPI 感知、线程协调与 Win32 消息循环
├── config.rs       # 配置结构、默认值与 JSON 持久化、开机自启注册表管理
├── metrics/        # 纯数据采集层（不得依赖任何 UI/HWND 代码）
│   ├── mod.rs      # SystemSnapshot、格式化工具、MetricsCollector
│   ├── cpu.rs      # GetSystemTimes
│   ├── memory.rs   # GlobalMemoryStatusEx
│   ├── network.rs  # GetIfTable2
│   ├── gpu.rs      # PDH GPU Engine
│   └── weather.rs  # WinHTTP 异步 IP 城市定位 + 实时气温采集
├── taskbar.rs      # Win11/Win10 任务栏查找、安全停靠矩形计算、全屏自动隐藏、主题探测
├── renderer.rs     # 离屏 32-bit 双缓冲渲染、字体缓存、自适应配色与排版
├── settings.rs     # 按需弹出的原生轻量 Win32 设置主面板（含本机全部字体下拉枚举）
└── tray.rs         # 系统托盘图标、Tooltip、极简右键菜单交互
```

**依赖方向约束**：
- `metrics` → 仅依赖 `windows-sys` / `wmi` / `serde`，**禁止反向依赖 `taskbar`、`renderer`、`tray`**。
- `renderer` → 仅依赖 `metrics::SystemSnapshot`、`config` 与 `windows-sys` GDI，不直接操作托盘或采样线程。
- `config` → 纯数据与持久化模块，无 UI 依赖。

---

## 5. 验证清单 (Verification Checklist)

每次提交/交付前必须验证：
- [ ] `cargo check` 通过且无错误
- [ ] `cargo test` 全部单元测试通过
- [ ] `cargo build --release` 成功生成无控制台黑窗（`#![windows_subsystem = "windows"]`）的可执行文件
- [ ] 所有新增 `unsafe` 块均已核查空指针、缓冲区长度与内存对齐
- [ ] 审查阶段未触碰任何代码文件
- [ ] 迭代通过且 `P0 = 0, P1 = 0` 后，已自动 `git commit` 并推送至 `origin main`
