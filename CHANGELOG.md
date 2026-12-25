# 更新日志

## [v0.5.0-preview.2] - 2026-12-25 — macOS arm64 安装包与跨平台发布流水线

### 工程与构建
- Release 流水线新增 macOS arm64 构建任务：在 `macos-latest`（Apple Silicon）上编译 `aarch64-apple-darwin`，生成 `RustPin.app`（包含 `.icns` 图标与 `Info.plist`）并打包为可拖拽安装的 DMG（预览版为 `RustPin-dev-macos-arm64.dmg`，正式版为 `RustPin-macos-arm64.dmg`）。
- 同步上传 `rustpin-macos-arm64` 裸 Mach-O 与 `.sha256`，与现有 macOS 应用内更新校验/替换流程兼容；`publish` 门禁现在会等待 Windows 与 macOS 两端构建均完成后再发布 Release。
- 新增 `scripts/package-macos.sh`，可在 macOS 上本地生成 `.app`、DMG、校验文件与更新器裸可执行文件。
- 发布与打包仅覆盖 Windows 与 macOS；移除 Linux 更新资产名与未启用的 Linux CI 检查预留。
- 当前 macOS 安装包尚未进行 Apple Developer ID 签名与公证，首次打开需按 README 指引放行。

### 下载与校验
- **GitHub Releases**：https://github.com/xstar-ovo/RustPin/releases/tag/v0.5.0-preview.2
- **发布文件**：`rustpin-dev.exe`（Windows x64 单文件便携预览版）、`rustpin-dev.exe.sha256`、`RustPin-dev-windows-x64.zip`、`RustPin-dev-macos-arm64.dmg` / `.sha256`（macOS Apple Silicon 安装包）、`rustpin-macos-arm64` / `.sha256`（应用内更新用裸可执行文件）

## [v0.5.0-preview.1] - 2026-12-25 — Slint 设置中心、跨平台迁移与截图体验全面升级

### 新增功能
- **设置中心与提示浮窗迁移 Slint**：重做设置中心、侧边栏、关于页与提示浮窗，支持深浅色主题与主题配色，并新增七类翻译服务分组配置、独立翻译菜单及提示图标定位箭头。
- **截图与标注编辑增强**：支持选区坐标与宽高全选内联输入、尺寸徽标弹窗精确编辑、形状/箭头/折线二次点选与直线拖拽变曲线、马赛克引导框与二次调整、ClearType 原生清晰文本与中文 IME 候选框定位。
- **快捷截图流**：一键框选复制默认绑定 F4 并支持松手直拷、独立一键截图到剪贴板热键、延迟截图进度条与倒计时、圆角截图及按住刷新。
- **OCR 与二维码**：接入进程内 PP-OCRv6 ONNX 推理并支持模型档位切换，截图选区与贴图均支持二维码自动识别。
- **录屏与贴图**：录制结果窗、3-2-1 倒计时与格式/帧率记忆；贴图新增不透明度调节与图像处理菜单。

### 优化与性能
- **录屏管线重构**：采用 DXGI 持久会话采集与采集/编码线程分离，GIF 支持帧差编码、并行 LZW 与自适应调色板。
- **跨平台与主循环**：完成平台层抽象与 Slint 主循环迁移，`macos-check` 纳入应用 crate 编译与单测，并修复长截图工具栏在远程抓屏与副屏下的定位问题。
- **F1 毫秒级响应**：引入 `OverlayWindow` 复用池、零拷贝 `SharedPixelBuffer` 与常驻 ParleyEngine，优化高频截图与标注热路径性能。

### 问题修复
- 修复 F1 启动与 Esc 退出时的黑屏卡帧、马赛克擦除异常、贴图/通知样式与资源引用问题。
- 修复非 Windows 平台 OCR 探测提示及 `rustpin-recorder` 的 macOS 编译错误与平台警告。
- 修复通知与贴图菜单交互、设置页过渡动效及录屏结果窗关闭后的瞬态内存回收问题。

### 升级与兼容提示
- **应用身份切换为 RustShot**：配置与数据目录由旧版 `%APPDATA%\RustPin` 切换为 `%APPDATA%\RustShot`，数据目录环境变量改为 `RUSTSHOT_DATA_DIR`，单实例与开机自启标识同步隔离；旧数据不会自动迁移，请按需手动复制 `config.toml`、`pictures` 等文件。
- **预览构建**：本版本为预发布通道构建（`v0.5.0-preview.1`），不会推送至正式版自动更新通道；此前基于 CNB 更新源的旧版本需手动下载安装，后续版本统一从 GitHub Releases 检查更新。

### 工程与构建
- 更新通道统一为 GitHub Releases（`xstar-ovo/RustPin`）并移除 CNB 发布流程及设置页更新源切换。
- 发布流水线拆分为 CI 与 Release 双工作流，支持预发布/正式双通道；默认分支切换为 `uat`，`dev` 仅用于同步上游。
- 本预览版资产命名为 `rustpin-dev.exe`、`rustpin-dev.exe.sha256` 与 `RustPin-dev-windows-x64.zip`。

---

### 下载与校验
- **GitHub Releases**：https://github.com/xstar-ovo/RustPin/releases/tag/v0.5.0-preview.1
- **发布文件**：`rustpin-dev.exe`（Windows x64 单文件便携预览版）、`rustpin-dev.exe.sha256`（SHA-256 校验值）、`RustPin-dev-windows-x64.zip`

## [v0.4.1] - 2026-12-15 — 快捷键录制、长截图流畅度与图标细节修复

### 优化与性能
- **图像编辑器拖拽流畅度大幅提升**：引入持久化 GDI 双缓冲位图、`CanvasOnly` 增量重绘与视口滚动像素复用，消除长截图平移、条带裁切与框选裁剪拖动时的掉帧卡顿。
- **长截图悬浮工具栏拖动防卡顿**：拖动长截图悬浮工具栏期间自动暂停 80ms 同步 GDI 抓屏定时器，避免抓屏阻塞拖拽消息循环。

### 问题修复
- **支持录制 `PrintScreen` 快捷键**：修复 Windows 下 `PrintScreen`（`VK_SNAPSHOT`）仅触发 `WM_KEYUP` / `WM_SYSKEYUP` 导致设置页无法录制该按键的问题。
- **统一图像编辑器标题栏图标**：将图像编辑器左上角图标替换为真实的 RustPin 应用图标，与调色板及任务栏保持一致。

### 下载与校验
- GitHub Releases：`https://github.com/xstar-ovo/RustPin/releases/tag/v0.4.1`
- 产物清单：`rustpin.exe`（Windows x64 单文件便携版）与 `rustpin.exe.sha256`（SHA-256 校验文件）
