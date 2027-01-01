# Rmonitor

> 一款使用 **Rust** 编写的超轻量、原生简约风格 **Windows 10/11 任务栏系统监控工具**。  
> 单文件仅约 **455 KB**，零内核驱动、零外部运行时、无需管理员权限，原生融入 Windows 11 任务栏。

---

## 核心特性

- **仅在任务栏显示**：采用顶层非激活透明浮层精准停靠在系统通知区左侧，不出现在 `Alt+Tab` 或任务栏应用栏，支持全屏游戏/视频自动隐藏与 `explorer.exe` 重启自恢复。
- **五项实时监控信息**：
  - **实时网速**：上传 / 下载速率（`B/s` ~ `G/s` 自适应单位），支持在设置中切换 **完整显示 (`K/s`) / 不显示 `/s` (`K`) / 不显示单位** 并自动收紧列宽，自动过滤回环与虚拟过滤驱动。
  - **CPU 占用率**：基于 Win32 `GetSystemTimes`，与任务管理器一致。
  - **内存占用率**：基于 `GlobalMemoryStatusEx`，简约中文标签 `内存`。
  - **GPU 占用率**：基于 Windows PDH `\GPU Engine(*)\Utilization Percentage`，原生兼容 **NVIDIA / AMD / Intel** 全厂商显卡。
  - **当前天气**：显示城市与当前气温（`°C`），基于系统原生 `WinHTTP` 后台异步拉取（免 API Key、无第三方网络库），支持 IP 自动定位或手动指定省市，断网自动优雅降级。
- **今日流量总记录**：自动按日累计上传、下载与总流量，持久化至本地 JSON，跨零点自动归零，右键菜单与设置面板均可随时查看与清零。
- **Windows 11 原生视觉美学**：
  - 自动跟随系统浅色 / 深色任务栏主题（`SystemUsesLightTheme`），背景透明融合任务栏磨砂质感。
  - 支持 `Per-Monitor V2` 高 DPI 缩放与缓存 32-bit 离屏双缓冲，零闪烁、零模糊。
- **极简右键菜单 + 按需弹出原生设置主面板**：
  - **右键菜单**仅保留 4 项：今日流量总记录、设置主界面、开机自启动、退出。
  - **设置主面板**（关闭后不常驻桌面）：支持显示项开关、**直接下拉选择电脑已安装的全部字体**（`EnumFontFamiliesExW`）、字号（10–16px）、主题模式、刷新频率（0.5s / 1.0s / 2.0s）、水平位置微调、自定义天气城市与今日流量清零，修改即时生效。
- **100% 纯用户态绿色安全**：不捆绑任何内核驱动（如 `WinRing0`），不强制 UAC 提权，无控制台黑窗。

---

## 目录结构

```text
src/
├── main.rs         # 程序入口、单实例锁、DPI 感知、后台采集/天气线程与 Win32 消息循环
├── config.rs       # 配置结构、JSON 持久化、今日流量记录、开机自启注册表管理
├── metrics/
│   ├── mod.rs      # SystemSnapshot、速度与字节格式化工具、MetricsCollector
│   ├── cpu.rs      # CPU 占用率采集 (GetSystemTimes)
│   ├── memory.rs   # 内存占用率采集 (GlobalMemoryStatusEx)
│   ├── network.rs  # 网卡实时网速与流量增量采集 (GetIfTable2)
│   ├── gpu.rs      # 跨厂商 GPU 占用率采集 (PDH GPU Engine)
│   └── weather.rs  # WinHTTP 异步 IP 城市定位与实时气温采集
├── taskbar.rs      # Win10/11 任务栏定位、安全停靠计算、全屏自动隐藏、Z 序防闪烁守护
├── renderer.rs     # 缓存 32-bit DIB 双缓冲渲染、字体缓存与 Win11 原生排版
├── settings.rs     # 原生轻量 Win32 设置主面板（含本机全部字体下拉枚举）
└── tray.rs         # 系统托盘图标、动态 Tooltip 与极简右键菜单
```

---

## 构建与运行

### 环境要求
- Windows 10 / Windows 11（64 位）
- Rust 工具链（支持 `x86_64-pc-windows-gnu` 与 `x86_64-pc-windows-msvc`）

### 编译与测试

```bash
# 静态检查
cargo check

# 运行单元测试
cargo test

# 编译 Release 单文件（无控制台黑窗）
cargo build --release
```

编译产物位于 `target/release/rmonitor.exe`，直接双击即可运行。

---

## 配置文件说明

软件配置与当日流量记录自动保存在 `%APPDATA%\Rmonitor\` 目录下：
- `config.json`：显示项、字体名称与字号、外观主题、刷新频率、水平位置偏移、自定义天气省市（留空则自动按 IP 定位）。
- `traffic.json`：当日上传/下载累计字节数（按本地日期自动重置）。

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
