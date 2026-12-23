# FloatDo

> 极致轻量的 Windows 桌面悬浮球待办工具 — 纯 Rust + Win32 API，无 GUI 框架。

当前 release 产物 **约 410 KB**（419,840 字节），空闲内存实测 **约 16 MB**（Working Set）/ **约 4.7 MB**（Private，随任务数量与系统环境略有浮动）。
支持高 DPI（PerMonitorV2），在 125% / 150% / 200% 缩放下由程序按 DPI 原生绘制，不做位图拉伸。

## 特性

- 🟣 **悬浮球** — 分层窗口逐像素 GDI 自绘，呼吸光晕与点击回弹；拖拽后停在放下的位置并记住坐标，不做贴边吸附；隐藏时停止定时刷新
- 📋 **任务窗口** — 全自绘列表（无 Edit / ListBox 控件），圆角卡片 + 复选 + 删除 + 滚轮 / 滚动条；记住窗口位置（外接屏拔掉后自动回退到可见区域）
- 🗓 **任务管理** — 标题、日期（自绘日历弹层：今天 / 不设日期）、重要性（默认 / 重要 / 非常重要）、点击卡片编辑、完成与删除
- ↕️ **排序规则** — 未完成排已完成之上；非常重要置顶；其余按日期升序，同一天「重要」在「默认」之前，同级按添加先后；未设日期按今天参与排序
- ⌨️ **行内输入框** — 长标题水平滚动跟随光标；接入 TSF 文本服务，拼音内嵌显示在输入框内；支持选区、复制 / 粘贴 / 剪切、输入缓冲撤销重做（`Ctrl+Z` / `Ctrl+Y` / `Ctrl+Shift+Z`）、`Ctrl+Backspace` 按词删除、`Shift+方向键 / Home / End` 选区、双击选词
- ↩️ **任务撤销 / 重做** — 输入框收起时 `Ctrl+Z` / `Ctrl+Y` 撤销或重做任务的添加、完成、编辑与删除
- 🔔 **系统托盘** — v4 通知格式；左键打开任务窗口；右键菜单「显示悬浮球」「开机自启」「退出」；资源管理器重启后自动重建托盘图标
- 💾 **数据持久化** — JSON 格式，存于 `%APPDATA%\FloatDo\tasks.json`；原子写入（临时文件 + 重命名）、`.bak` 备份、损坏文件保留现场并自动从备份恢复、兼容 UTF-8 BOM；首次启动自动迁移 exe 同目录旧版 `tasks.txt`
- 🖥 **单实例与容错** — 重复启动只唤醒已有窗口，不会双开覆盖数据；保存失败弹窗提示；panic 写入 `%LOCALAPPDATA%\FloatDo\crash.log` 并弹窗告知
- 🔐 **隐私** — release 构建不产生输入法调试日志，启动时清理旧版遗留的 `%TEMP%\floatdo_ime.log`
- ⚡ **零依赖运行** — 单 exe，无运行时、无框架、无 DLL

## 技术栈

| 组件 | 选择 | 说明 |
|------|------|------|
| 语言 | Rust 1.98.0 | 系统级安全 + 零运行时（`rust-toolchain.toml` 固定版本） |
| GUI | Win32 API + GDI | 直接调用 `user32` / `gdi32`，声明 PerMonitorV2 DPI 感知 |
| Win32 绑定 | `windows` crate 0.58 | 微软官方维护 |
| 序列化 | `serde` + `serde_json` | 任务数据与设置 JSON 存储 |
| 时间 | `chrono` | 创建时间戳与日期计算 |
| 构建工具 | `winres` | 嵌入 .ico 图标、版本信息与 DPI 清单 |

## 构建

### 前置要求

- [Rust 工具链](https://rustup.rs)（1.98.0，MSVC target，含 rustfmt / clippy）
- Windows 10+

### 编译

```powershell
cd FloatDo_native
.\build.ps1
# 或直接
cargo build --release
```

产物：`target/release/floatdo_native.exe`（约 410 KB）

### 质量检查

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

CI（`.github/workflows/rust.yml`）在 windows-latest 上依次执行格式检查、Clippy、单元测试与 release 构建。

### Release 优化

```toml
[profile.release]
opt-level = "z"       # 最小体积
lto = true            # 全量链接优化
codegen-units = 1     # 单编译单元
strip = true          # 剥离调试符号
panic = "abort"       # 禁用 unwind（panic 钩子会先写日志并弹窗）
```

## 项目结构

```
src/
├── main.rs       # 入口：panic 钩子 + 单实例互斥 + 托盘初始化 + 消息循环
├── ball.rs       # 悬浮球窗口（分层窗口 + 逐像素渲染 + DPI 缩放 + 拖拽 + 位置记忆）
├── taskwin.rs    # 任务窗口（自绘列表 + 输入框 + 日历弹层 + 滚轮 / 滚动条）
├── tsf.rs        # 最小 TSF 文本服务（拼音内嵌组字）
├── gdi.rs        # GDI 辅助（字体 / 圆角 / 椭圆 / 分层推送 / 托盘图标）
├── store.rs      # 数据层（JSON 原子读写 + 备份 / 损坏恢复 + 撤销重做）
├── settings.rs   # 数据目录、窗口位置记忆与显示器范围校验
├── startup.rs    # 开机自启（HKCU Run 注册表）
├── tray.rs       # 托盘右键菜单
└── emoji.rs      # ➕ emoji BGRA 像素（twemoji）
```

## 数据格式

任务存储在 `%APPDATA%\FloatDo\tasks.json`（UTF-8 JSON 数组，两空格缩进）：

```json
[
  {
    "id": "20260815143000000123",
    "title": "完成项目文档",
    "completed": false,
    "created_at": "2026-08-15 14:30:00",
    "due_date": "2026-12-31",
    "priority": 2
  }
]
```

- `due_date`（YYYY-MM-DD）与 `priority`（0 默认 / 1 重要 / 2 非常重要）为可选字段，默认值不写入文件。
- 同目录还会出现：`tasks.json.bak`（上一次有效文件备份，主文件损坏时自动恢复）、`tasks.corrupt-<时间戳>.json`（损坏现场）、`tasks.json.tmp`（写入过程中的临时文件，完成后即重命名）、`settings.json`（`ball_pos` / `taskwin_pos` 窗口位置）。
- 老版本 exe 同目录的 `tasks.txt` 会在首次启动时自动读取并复制到新位置，旧文件保留。

## 使用

1. 双击 `floatdo_native.exe` 运行（已有实例运行时只会唤醒其任务窗口）
2. 桌面出现紫色悬浮球
3. **左键点击**悬浮球 → 打开任务窗口；**拖拽**悬浮球 → 移到任意位置（松手停在原地并记住位置）；**右键点击**悬浮球 → 隐藏悬浮球 / 退出程序
4. 任务窗口右上角 **➕** → 打开输入框，输入新任务后回车添加（`Esc` 取消）
5. 输入框右侧：**!** 按钮循环切换重要性；日期胶囊打开日历，可选日期 / 今天 / 不设日期
6. 输入框内支持中文输入法内嵌组字、长文本水平滚动、复制 / 粘贴 / 剪切、撤销重做、`Ctrl+Backspace` 按词删除、`Shift+方向键 / Home / End` 选区、双击选词
7. 任务卡片 **圆圈** → 切换完成状态；**×** → 删除任务；点击卡片其余区域 → 载入输入框编辑
8. 输入框收起时 `Ctrl+Z` / `Ctrl+Y` → 撤销 / 重做任务改动
9. 系统托盘：左键 → 打开任务窗口；右键 → 显示悬浮球（勾选态）/ 开机自启（勾选态，读写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的 `FloatDo` 值）/ 退出

## 日志

- 崩溃日志：`%LOCALAPPDATA%\FloatDo\crash.log`（时间、位置、错误信息）
- 输入法调试日志：仅 debug 构建且设置环境变量 `FLOATDO_IME_LOG=1` 时写入 `%TEMP%\floatdo_ime.log`，只记录事件与长度；release 构建不写入并会在启动时清理旧日志

## License

MIT