# macOS ARM64 支持现状与优化计划

> 日期：2026-12-26
> 目标平台：macOS 14+ / Apple Silicon（`aarch64-apple-darwin`），以 DMG 安装可用为准，不做正式平台发布（暂不要求签名/公证）。
>
> **实施状态（2026-12-26 更新）**：P0/P1/P2 代码均已落地。P1 已完成 OCR（Vision）、剪贴板历史（NSPasteboard.changeCount）、贴图光标位置（CGEvent）、窗口元素 AX 吸附、快捷键录制（NSEvent 本地监听 + Cmd/Meta/Enter）、蒙层刷新排除自身窗口（SCContentFilter）、MP4 视频录制（AVAssetWriter）、录屏音频（ScreenCaptureKit 系统声 + AVCapture 麦克风，写入独立音轨）。P2 已完成蒙层层级与隐藏光标、多显示器混合缩放统一布局、二次启动唤起与提示、macOS ⌘/⌥/⇧ 快捷键显示与 Cmd 默认主修饰键、设置页权限状态面板（屏幕录制/辅助功能/麦克风与设置入口）；鼠标侧键全局热键已决定不做。`cargo check --workspace` 与 `cargo test --workspace` 通过（39 个测试）；已重新打包 `dist/RustShot-macos-arm64.dmg`（v0.5.4），**仍待真实 GUI 验收**（权限授权、热键录制与触发、托盘菜单、AX 吸附授权、MP4 播放与音轨、多屏混合缩放与蒙层跨 Space/全屏表现）。

## 1. 决策记录

| 事项 | 决定 |
|---|---|
| 发布形态 | 直接发 DMG 安装可用即可，不做正式平台发布（不强制签名/公证/App Store） |
| 最低系统版本 | macOS 14（Info.plist 从 11.0 调整为 14.0） |
| 新增依赖 | 允许（objc2 系列、ScreenCaptureKit、Vision、AVFoundation 等） |
| 录屏方案 | 纯原生 ScreenCaptureKit + AVAssetWriter，自行实现 MP4 与音频（不走 ffmpeg 子进程） |
| OCR 路线 | 优先接 macOS 系统 Vision（`VNRecognizeTextRequest`），`pp_ocr`/AI OCR 保留 |
| 托盘交互 | 菜单结构与行为按 Windows 原样移植 |
| 推进顺序 | 先做 P0（让 macOS 版可用），再做 P1/P2 功能与优化 |
| 鼠标侧键全局热键 | 取消，不做 |

## 2. macOS ARM64 现状盘点（迁移前历史背景，当前实现状态见第 3 节与实施状态）

### 2.1 已具备

- **构建/打包**：`aarch64-apple-darwin` 可编译；`scripts/package-macos.sh` 产出 `dist/macos/RustShot.app` 与 arm64 DMG；`LSUIElement=true`（菜单栏 App，无 Dock 图标）；`~/Library/LaunchAgents` 开机自启；`flock` 单实例；更新有 `rustshot-macos-arm64` 资产分支。
- **截图基础链路**：`xcap 0.9.11` 抓全屏/区域；Slint `OverlayWindow` 池化无边框置顶窗口承载选区与标注（`crates/rustshot-app/src/settings_ui/overlay_slint.rs`）；延时/全屏/长截图/选区逻辑跨平台复用。
- **贴图**：Slint `PinWindow`（透明外发光、置顶、缩放、右键菜单）。
- **跨平台功能**：图片/文字写剪贴板、原生保存/打开对话框、AI OCR（ureq）、二维码识别、深色主题/代理/本地时区等。

### 2.2 关键断点（P0 依据）

1. **全局热键事件无消费者**：只有 Windows `WndProc` 发送 `ControllerMsg::HotkeyPressed`（`crates/rustshot-app/src/main.rs:961`）；全仓库没有消费 `GlobalHotKeyEvent::receiver()` 的代码。热键注册成功但按下无反应。注意事件 `id` 是 `HotKey::id()`（u32），不是自定义 `i32` id，需要映射。
2. **托盘无菜单、无事件、无图标**：`crates/rustshot-platform/src/platform/macos/tray.rs:35-52` 仅创建图标；`show_context_menu` 为空；未处理 `TrayIconEvent`/`MenuEvent`；未调用 `with_icon`/`set_icon_as_template`。启动后无法打开设置或触发截图；二次启动仅 `warn!("already running")` 退出（`main.rs:1084-1090`）。
3. **抓屏 API 已废弃**：`xcap 0.9.11` 的 macOS 实现位于 `src/macos/capture.rs:15`，调用 `CGWindowListCreateImage`（macOS 14 标记 deprecated、15 起 obsoleted）。需迁移到 ScreenCaptureKit。
4. **屏幕录制权限缺失引导**：`Info.plist` 缺 `NSScreenCaptureUsageDescription`；`impl_window.rs:163` 仅 `CGPreflightScreenCaptureAccess()` 打 warning，不引导授权；未授权时抓到黑图/壁纸，用户无感知。
5. **系统通知恒失败**：`tray.rs:48` 固定返回 `false`，启动日志报 warning。

### 2.3 其它已知问题（P1/P2）

- **剪贴板历史不可用**：`ClipboardListener::start` 返回 `Unsupported`（应改为 `NSPasteboard.changeCount` 轮询）。
- **录屏仅 GIF**：非 Windows `Mp4Recorder` 返回错误并自动回退 GIF（15fps、无音频）。
- **OCR 缺本地引擎**：Windows OCR / MMMojo / 本地 OCR 不可用；`pp_ocr` 仅探测 `libonnxruntime.dylib`，需手动外挂运行时与模型。
- **窗口元素吸附为空**：`collect_window_elements` 返回空 Vec（建议接 Accessibility API）。
- **贴图位置固定**：非 Windows `pin.rs` 的 `cursor_position()` 恒返回 `(320, 220)`。
- **设置页热键录制为空占位**：`HotkeyCaptureGuard::start` 非 Windows 无事件回调；全局 Esc 守卫同为空占位。
- **蒙层刷新开销/闪烁**：`overlay_slint.rs:340-384` 每 120ms 先 hide 全部蒙层再整桌面抓图再 show，Retina 全桌面帧拷贝开销大。
- **窗口层级/多屏坐标**：Slint `always-on-top` 未必能覆盖菜单栏/全屏 App/Space；混合缩放多屏的 CG 坐标语义需实测。
- **CI 仅 Windows**：缺少 `aarch64-apple-darwin` 的 check/clippy 任务。
- **未签名 DMG**：Gatekeeper 会拦截，需在 README/安装说明中注明右键打开或 `xattr` 处理（决策为不正式发布，故仅做说明与 ad-hoc 处理）。

## 3. P0 实施清单（先做）

### P0-1 全局热键事件接通（代码已完成，待 GUI 验收）
- 在 `GlobalHotkeySet`（`crates/rustshot-app/src/main.rs:63`）保存 `HotKey::id()` → 自定义 i32 的映射。
- 主线程启动 Slint `Timer`（或在 `controller_bus` waker 流程内）轮询 `global_hotkey::GlobalHotKeyEvent::receiver().try_recv()`，映射后发送 `ControllerMsg::HotkeyPressed(id)`。
- 同步检查：`MacosHotKey::register` 的 `id()` 返回值在事件映射中的一致性。
- 验收：按默认截图/贴图/录屏热键能触发对应流程。
- 状态：`MacosHotKey` 维护 `native HotKey::id() → 应用 id` 映射；`poll_runtime_events` 轮询 `GlobalHotKeyEvent`，app 主线程 50ms Slint Timer 转发 `ControllerMsg::HotkeyPressed(id)`。

### P0-2 托盘菜单与事件（按 Windows 原样移植，代码已完成，待 GUI 验收）
- 使用 `muda::Menu` 按 Windows 菜单结构构建 macOS 托盘菜单，挂到 `tray-icon`；设置单色模板图标（`set_icon_as_template`）。
- 主线程轮询 `MenuEvent::receiver()` → `app_events::tray_command_to_event` → `controller_bus`。
- 处理 `TrayIconEvent`（左键行为与 Windows 保持一致：打开设置/菜单）。
- 菜单状态刷新（快捷键显示、贴图是否隐藏、最近颜色、更新提示）沿用 `TrayMenuState` 与 Windows 逻辑。
- 验收：菜单项（截图/延时/全屏/录屏/贴图/历史/设置/退出等）与 Windows 一致可用。
- 状态：`platform/macos/tray.rs` 用 `muda` 菜单 + `tray-icon` 256px 图标实现右键菜单与 `MenuEvent` 转发；左键点击通过 `TrayIconEvent` 转发截图。图标使用 `with_icon_templated` 模板图标，自动适配深浅色菜单栏。

### P0-3 ScreenCaptureKit 抓屏迁移（代码已完成，待 GUI 验收）
- 新增 macOS 抓屏实现：`SCShareableContent` 枚举显示器/窗口，`SCContentFilter` 过滤，`SCScreenshotManager.captureImage`（macOS 14+）或 `SCStream` 单帧抓取。
- 对齐现有 `rustshot_capture` 接口：`capture_desktop`、`capture_region`、`RecordingCapturer`（预留后续 SCStream 录制）、窗口枚举。
- [x] 移除对 `xcap` macOS 路径的依赖（平台层窗口列表同步迁移）。
- 处理多显示器、混合 Retina 缩放、坐标转换（CG 原点/负坐标）。
- 验收：macOS 26 上选区截图、全屏截图、长截图、窗口列表/吸附高亮正常，无废弃 API 依赖。
- 状态：`rustshot-capture/src/macos.rs` 用 `SCShareableContent` + `SCScreenshotManager` 抓屏并按物理像素裁剪拼接，`rustshot-capture` 在 macOS 已移除 `xcap` 依赖；`rustshot-platform` 显示器枚举改用 CoreGraphics。macOS 平台层窗口枚举与 AX PID 映射改用原生 CoreGraphics `CGWindowListCopyWindowInfo`（按统一物理像素布局换算窗口边界），`rustshot-platform` 也已移除 macOS `xcap` 依赖，xcap 仅保留在非 macOS 路径。窗口列表/吸附与长截图/录屏仍待真实 GUI 验收。

### P0-4 屏幕录制权限与首启引导（代码已完成，待 GUI 验收）
- `dist/macos/RustShot.app/Contents/Info.plist`：`LSMinimumSystemVersion` → `14.0`；新增 `NSScreenCaptureUsageDescription`（及所需 `NSAppleEventsUsageDescription`）。
- 首启或首次截图前检查 `CGPreflightScreenCaptureAccess()`；未授权时展示引导（弹窗/设置页提示），调用 `CGRequestScreenCaptureAccess()` 并一键跳转 `x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture`。
- 权限变更后提示重启生效。
- 通知：最小可用方案（`osascript` 或 `UNUserNotificationCenter`），修复启动时 warning。
- 验收：全新环境首次启动能按引导完成授权并正常截图。
- 状态：启动时 `screen_capture_request()` + 可点击 Toast（直达隐私设置页，15s 停留）；截图/全屏/延迟/录屏入口在无权限时拦截并引导；`package-macos.sh` 的 `LSMinimumSystemVersion` 调整为 `14.0` 并补 `NSScreenCaptureUsageDescription` / `NSAppleEventsUsageDescription`；通知改由 `osascript` 发送。DMG 已重新生成。

### P0-5 发布与文档（文档/CI/DMG 已完成，待安装验收）
- 更新 macOS 安装说明：DMG 使用方式、Gatekeeper 首次放行、所需权限。
- 更新 macOS 打包脚本（最低版本 14、plist 字段）。
- 补一个 `aarch64-apple-darwin` 的 `cargo check`/clippy CI 任务（可非阻塞起步）。
- [x] 产出新的 arm64 DMG；安装与冷启动验收待真实机器完成。
- 状态：README 已补 macOS 安装/权限/Gatekeeper 说明；CI 新增非阻塞 `macos-check` 任务（`cargo check --workspace --target aarch64-apple-darwin`）。已重新打包 `dist/RustShot-macos-arm64.dmg`（v0.5.4，`LSMinimumSystemVersion=14.0`，含权限描述），待安装后做冷启动与 GUI 验收。

## 4. P1 / P2 排期（P0 后）

### P1（核心功能对齐，状态更新 2026-12-26）
- [x] **OCR**：接入 Vision `VNRecognizeTextRequest` 作为 macOS 首选本地引擎，保留 `pp_ocr`/AI OCR 回退。
- [x] **录屏**：AVAssetWriter 实现 MP4（BGRA 帧直写 H.264，单测验证可生成文件）；系统声音经 ScreenCaptureKit 音频输出、麦克风经 AVCapture 采集，两条独立 AAC 音轨（48kHz 双声道）写入 MP4；macOS 录屏工具栏恢复系统声/麦克风开关；GIF 路径沿用原有实现（无音频）。首次使用麦克风会请求系统权限。
- [x] **剪贴板历史**：`NSPasteboard.general.changeCount` 轮询实现 `ClipboardListener`。
- [x] **贴上位置**：`CGEvent` 光标位置替换固定 `(320,220)`。
- [x] **窗口元素吸附**：Accessibility API（`AXUIElement`，含深度/数量/耗时预算）+ 权限检测与授权提示；实际吸附效果待 GUI 验收。
- [x] **热键录制/全局 Esc**：macOS 用 NSEvent local monitor 录制全局/系统热键（含 Cmd/Meta、Enter、功能键）；Esc 用 `CGEventSourceKeyState` 轮询。注意仅录制焦点窗口内按键。
- [x] **按需刷新蒙层**：macOS 用 `SCContentFilter` 排除自身进程窗口抓图，不再 hide/show；刷新仅选区交互期间以 120ms 进行。

### P2（体验与性能，代码已完成，待 GUI 验收）
- [x] **蒙层窗口层级与隐藏光标**：`configure_overlay_window` 将 Slint 蒙层及镂空选区边框提升到 `NSScreenSaverWindowLevel`，并设置 `CanJoinAllSpaces | Stationary | IgnoresCycle | FullScreenAuxiliary`、禁用窗口阴影与失活隐藏；镂空边框额外透传鼠标事件。`OverlayCursor::Hidden`（橡皮擦等）通过 `NSCursor hide/unhide` 幂等配对隐藏系统指针，蒙层回收时恢复。非 Windows 路径统一走 Slint 原生命句柄配置。
- [x] **多显示器混合缩放**：`rustshot-core::geometry::layout_displays` 按系统逻辑坐标的左右/上下相邻关系与各自像素尺寸，从主屏推导不重叠的物理像素布局；`point_to_physical`、`enumerate_monitors`、抓屏 `list_displays` 共用同一布局与坐标映射，修正 Retina 主屏搭配不同缩放外接屏时的重叠/偏移；补充布局与映射单测。
- [x] **二次启动行为**：macOS 单实例锁文件写入运行进程 PID；二次启动时通过 `NSRunningApplication` 唤起/取消隐藏现有实例，并弹出“已在运行”提示。
- [x] **快捷键平台化显示**：macOS 界面统一显示 ⌘/⌥/⇧/⌃ 符号（托盘菜单、截图工具栏、图片编辑器提示、像素标尺等）；macOS 默认系统快捷键主修饰键改为 Cmd，并在匹配与冲突检测中与 Slint 合并的 control/meta 语义统一（全局热键仍保留物理修饰键语义）。
- [x] **设置页权限状态面板**：macOS 系统设置页展示屏幕录制、辅助功能、麦克风权限状态与操作按钮（打开对应系统设置页/申请麦克风权限/立即刷新），面板每 2 秒自动刷新，授权变更后提示重启。

## 5. 风险与备注

- macOS 抓屏、窗口列表与 AX PID 映射已移除 `xcap` 依赖（xcap 仅保留非 macOS 路径）；相关原生 API 行为仍待真实 GUI 验收，尤其 macOS 26。
- 未签名/未公证的 DMG 首次打开会被 Gatekeeper 拦截，属已接受范围，需在安装说明中写清处理方式。
- 本计划基于代码与依赖源码静态核对；`cargo test --workspace` 已通过，但 GUI 运行时行为尚未逐项验证。多屏混合缩放采用“逻辑坐标相邻关系 → 物理像素布局”算法，极端摆位（非贴边、旋转屏或负坐标孤立屏）需真实设备实测确认。
