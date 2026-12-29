# 更新日志

## [v0.7.0] - 2026-12-29 — 保存目录独立配置、历史记录增强与配置写入可靠性提升

### 新增功能
- **截图与录屏保存目录独立配置**：设置中心新增「录屏保存目录」，截图与录屏分别保存；默认分别使用系统图片目录（Windows `Pictures`、macOS `~/Pictures`）与系统视频目录（Windows `Videos`、macOS `~/Movies`）。
- **历史记录保留天数**：设置中心历史页面支持设置保留天数（1–999 天，默认 7 天），到期条目及受管图片、缩略图自动清理。
- **历史记录分类内去重**：截图、贴图、剪贴板图片、剪贴板文本各自只与同分类比对内容，命中后刷新时间并置顶复用，避免重复堆积。
- **历史缩略图按需加载**：历史列表仅按可视区域增量加载缩略图，移出视野释放引用，缓存限制 32MB 并按预算淘汰。

### 优化与性能
- **配置保存可靠性**：设置项、窗口位置、标注偏好、录屏偏好与更新调度等写入统一改为增量补丁并在写锁内与磁盘最新配置合并后原子落盘，避免多处同时保存互相覆盖。
- **历史索引 v2**：路径与缩略图字段统一转义并支持旧索引自动迁移；多实例读写通过全局锁串行化，减少主程序与设置页历史数据互相覆盖。
- **快捷键与公共逻辑整理**：设置页快捷键列表统一由配置元数据生成；颜色解析/序列化、时间与大小格式化、图像转换复用公共实现。

### 问题修复
- **截图自动保存位置**：自动保存与打开保存目录改用配置解析的截图保存目录，不再固定写入数据目录。
- **历史索引异常保护**：索引读取失败或存在坏行时保留原文件，不再以空记录覆盖；写入失败回滚新条目，清理过期/缺失条目时仅删除受管文件，避免误删其他文件。
- **剪贴板历史回环**：识别并忽略 RustShot 自身写入剪贴板产生的事件，避免截图/贴图复制后重复触发剪贴板历史。
- **渲染与交互小问题**：修正文字图层绘制顺序导致的背景覆盖问题；在工具栏与样式条等界面控件上隐藏像素放大镜；历史保留天数输入非法时不再误保存。

### 升级与兼容提示
- **默认保存目录变化**：首次生成配置时截图目录改为系统图片目录；已有配置中的自定义 `save_dir` 保持不变。新增的 `record_save_dir` 默认为空，自动回退系统视频目录（不可用时回退截图目录）。
- **历史索引自动升级**：旧版无头索引首次读取时自动迁移为 v2，并兼容旧「剪切板」分类文案；旧版 RustShot 可能无法读取 v2 转义路径，降级前请备份历史数据。

### 下载与校验
- **GitHub Releases**：https://github.com/xstar-ovo/RustPin/releases/tag/v0.7.0
- **发布文件**：`rustshot.exe`（Windows x64 单文件便携版）、`rustshot.exe.sha256`、`RustShot-windows-x64.zip`（macOS 产物由本机打包上传）

## [v0.6.0] - 2026-12-29 — RustShot 品牌升级、应用内卸载与跨平台体验完善

### 新增功能
- **应用内卸载**：设置中心「系统 → 卸载」新增卸载入口，二次确认后停止应用并清理应用本体、开机自启项、配置、历史记录、离线 OCR 模型、日志与更新缓存残留；不会删除手动保存到其他目录的文件。
- **AI 视觉 OCR 系统代理支持**：AI OCR 识别与连接测试统一读取系统代理配置并注入请求层，代理可用时自动经代理访问，不可用时回退直连。

### 优化与性能
- **历史记录分类精简**：移除「全部历史」分类并默认展示截图，分类固定为截图/录屏/贴图/剪切板；清空操作仅作用于当前分类，同步修正设置页签索引与分类清空回调。
- **配置与数据写入可靠性**：Windows、macOS 与 stub 平台统一三端原子写入实现，通过同目录临时文件、同步落盘与原子替换降低异常退出时的文件损坏风险。

### 问题修复
- **macOS 抓屏与缩放偏差**：修复 Retina 显示器上蒙层窗口缩小到左上角的问题，改用逻辑点设置窗口并按实际缩放比映射指针与 IME 坐标；保留显示器精确缩放比，消除非整数缩放误差。
- **事件唤醒潜在死锁**：修复主循环唤醒回调在持锁期间执行、重入时可能触发死锁的问题。
- **卸载残留清理**：Windows 自删脚本仅删除空目录，避免误删安装包所在的共享目录。

### 升级与兼容提示
- **应用身份更名为 RustShot**：7 个 crate、可执行文件、配置与日志目录、单实例锁、开机自启项、macOS LaunchAgent 与更新资产均迁移为 RustShot；旧版 RustPin 的配置与历史数据不会自动迁移，旧版自启项也不再自动清理。
- **手动升级提示**：0.5.5 及更早版本的更新器仍在查找 `rustpin.exe` 资产，无法自动升级到 0.6.0；请从 GitHub Releases 手动下载 `rustshot.exe` 或在 macOS 上重新安装，后续版本可恢复应用内更新。

### 工程与构建
- **CI 与打包产物更名**：CI、发布工作流、`package.ps1` 与 macOS 打包脚本统一输出 `rustshot.exe`、`RustShot-windows-x64.zip`、`RustShot-macos-arm64.dmg` 与 `rustshot-macos-arm64` 等 RustShot 命名产物。

### 下载与校验
- **GitHub Releases**：https://github.com/xstar-ovo/RustPin/releases/tag/v0.6.0
- **发布文件**：`rustshot.exe`（Windows x64 单文件便携版）、`rustshot.exe.sha256`、`RustShot-windows-x64.zip`（macOS 产物由本机打包上传）

## [v0.5.5] - 2026-12-28 — macOS Apple Silicon 原生支持与跨平台体验完善

### 新增功能
- **macOS Apple Silicon 原生支持**：新增 arm64 DMG 打包与安装说明；抓屏迁移至 ScreenCaptureKit 并支持排除自身窗口，窗口枚举与 AX 吸附改用 CoreGraphics 原生实现；接入 Vision 离线 OCR、AVFoundation MP4 录屏（含系统声与麦克风音轨）、托盘菜单与全局热键、剪贴板监听、贴图光标定位、权限状态面板与授权引导；支持二次启动唤起、⌘/⌥/⇧ 快捷键显示及默认主修饰键。
- **快捷键体系升级**：新增全局快捷键与系统快捷键双标签配置、鼠标中键/侧键/宏键绑定及录制，快捷键提示按平台原生风格展示（macOS 使用 ⌘/⌥/⇧）。
- **录屏与截图增强**：新增录屏实时标注与配置持久化，录屏结果窗、倒计时与格式/帧率记忆；新增设置中心位置记忆、托盘快捷功能与独立图片编辑器；截图与录制支持空心渐粗箭头、文本自动换行与二次编辑优化，圆角统一为 0–100 档位并支持选区圆角控点。
- **启动与历史记录**：移植无注册表双轨开机自启与管理员运行模式；历史记录支持按分类清空并联动确认弹窗。

### 优化与性能
- **多显示器混合缩放布局**：统一物理像素布局算法，修复 Retina 主屏与副屏混合缩放时的窗口与选区坐标偏差。
- **录屏与主流程性能**：降低录屏鼠标卡顿，优化覆盖层复用、截图标注热路径与主循环轮询，完善 macOS 录屏与权限相关原生链路。

### 问题修复
- **macOS 安装包修复**：打包时对应用执行 ad-hoc 签名，解决未签名 arm64 应用下载后被 Gatekeeper 提示“已损坏”的问题；同步修复 macOS 抓屏依赖特性与截图时间戳本地时区显示。
- **跨平台编译与 CI 修复**：修复 `rustpin-core` 几何代码 clippy 告警、`rustpin-capture` 跨平台宏导入、Windows 快捷键捕获接口对齐及 macOS 专用代码条件编译问题；将 macOS CI runner 从已退役的 `macos-14` 迁移到 `macos-15`。

### 升级与兼容提示
- **macOS 最低系统版本**：调整为 macOS 14.0，并在 `Info.plist` 补充屏幕录制等权限描述；当前 macOS 安装包采用 ad-hoc 签名，首次打开仍需右键放行或移除 quarantine 属性，全部原生功能仍待真实 GUI 验收。
- **依赖调整**：macOS 平台移除 `xcap` 依赖，改用 ScreenCaptureKit/CoreGraphics 原生实现；补全 `libc` 特性以支持抓屏依赖。

### 工程与构建
- **CI 与提交流程**：CI 新增非阻塞 macOS arm64 编译检查与仓库级 pre-commit 钩子，修复 cargo fmt/clippy 门禁；发布构建仅保留 Windows 单文件可执行文件与校验文件，macOS arm64 产物由本机 `scripts/release-macos.sh` 构建上传。

### 下载与校验
- **GitHub Releases**：https://github.com/xstar-ovo/RustPin/releases/tag/v0.5.5
- **发布文件**：`rustpin.exe`（Windows x64 单文件便携版）、`rustpin.exe.sha256`、`RustPin-macos-arm64.dmg` / `.sha256`（macOS Apple Silicon 安装包）、`rustpin-macos-arm64` / `.sha256`（应用内更新用裸可执行文件）

## [v0.5.4] - 2026-12-25 — 界面文字可读性提升与托盘主题修复

### 优化与性能
- **界面文字与主题可读性提升**：调整主题辅助文字色值并提高对比度，将界面正文标签字重由半粗体调整为中等字重；统一通用组件、录屏/长截图工具条、提示浮窗顶栏、贴图菜单、OCR、历史窗口与设置页的小字号至 12/13px，减轻文字过粗与偏小带来的阅读负担。

### 问题修复
- **托盘菜单跟随系统主题**：修正 Windows uxtheme 中“跟随系统”模式的映射值，使托盘菜单在跟随系统模式下按系统浅色/深色正确渲染，并补充模式映射单元测试。

### 工程与构建
- **CI 与文档**：将 macOS 检查拆分为独立的非阻塞工作流 `macos-ci.yml`，即使 macOS runner 排队超时或失败也不再阻断主 CI / `CI Gate`；同步更新发布 Skill 与跨平台路线图说明。
- **发布流水线精简**：Release 流水线仅自动构建并上传 Windows 便携版、校验文件与压缩包；macOS arm64 安装包与更新用裸可执行文件由本机运行 `scripts/release-macos.sh` 构建并上传。

### 下载与校验
- **GitHub Releases**：https://github.com/xstar-ovo/RustPin/releases/tag/v0.5.4
- **发布文件**：`rustpin.exe`（Windows x64 单文件便携版）、`rustpin.exe.sha256`、`RustPin-windows-x64.zip`、`RustPin-macos-arm64.dmg` / `.sha256`（macOS Apple Silicon 安装包）、`rustpin-macos-arm64` / `.sha256`（应用内更新用裸可执行文件）

## [v0.5.3] - 2026-12-25 — 系统代理更新支持与 OCR 界面精简

### 新增功能
- **应用内更新支持系统代理**：更新检查与安装包下载会读取系统代理配置（Windows 当前用户 Internet Settings 与 macOS `scutil --proxy`），优先使用已启用的 HTTPS 代理，其次回退 HTTP 代理；代理不可用或解析失败时自动保持直连。

### 优化与性能
- **OCR 识别界面精简**：截图与贴图的文字识别窗口精简为纯文字识别与复制，支持拖拽划选复制与一键复制全文，并同步更新图标、设置项与文档。

### 升级与兼容提示
- **移除图片翻译功能**：移除翻译服务配置字段、翻译引擎及翻译界面，仅保留 OCR 文字识别；历史 `config.toml` 中的翻译字段会被自动忽略，不影响其他配置读取。
- **正式版通道说明**：本版本为 0.5 系列正式版（Latest），整合 0.5.0 / 0.5.1 预览版已发布的 Slint 设置中心、macOS arm64 安装包、系统深浅主题同步等更新；应用身份已切换为 RustShot 且更新源统一为 GitHub Releases，旧版本用户需手动下载安装，此后支持应用内自动更新。

### 工程与构建
- **CI 与发布流水线优化**：`uat` 推送与手动触发自动运行 macOS 跨平台检查（PR 仅执行 Windows 门禁），`ci-gate` 避免被 macOS runner 阻塞；预览版在 Windows 产物就绪后先行发布，正式版等待 Windows 与 macOS 全部构建成功后发布，并精简重复构建步骤。
- **提交规范**：仓库提交规范更新为 Conventional Commits（英文类型前缀 + 中文摘要）。

### 下载与校验
- **GitHub Releases**：https://github.com/xstar-ovo/RustPin/releases/tag/v0.5.3
- **发布文件**：`rustpin.exe`（Windows x64 单文件便携版）、`rustpin.exe.sha256`、`RustPin-windows-x64.zip`、`RustPin-macos-arm64.dmg` / `.sha256`（macOS Apple Silicon 安装包）、`rustpin-macos-arm64` / `.sha256`（应用内更新用裸可执行文件）

## [v0.5.1-preview.1] - 2026-12-25 — macOS arm64 安装包、深浅主题同步与设置持久化

### 新增功能
- **macOS arm64 安装包**：发布流水线新增 `macos-latest` 构建任务，编译 `aarch64-apple-darwin` 并按 `scripts/package-macos.sh` 生成含 `.icns` 图标与 `Info.plist` 的 `RustPin.app`，打包为可拖拽安装的 DMG（预览版 `RustPin-dev-macos-arm64.dmg`）；同时上传兼容应用内更新流程的 `rustpin-macos-arm64` 裸可执行文件及校验文件。
- **系统深浅主题同步**：主题模式默认跟随系统，未知配置值统一回退 `System`；Windows 10 1903 及以上通过 uxtheme 同步原生控件与托盘菜单深浅色偏好，应用启动时在创建任何原生窗口前应用主题。
- **关于页数据目录操作**：点击当前数据目录展示区域可直接打开目录，原文件夹按钮改为“更改目录”并保留目录选择与自动迁移逻辑。

### 问题修复
- **设置变更持久化**：设置中心批量应用配置成功后统一写入 `config.toml`，修复部分设置仅生效于内存、重启后丢失的问题。

### 升级与兼容提示
- **主题色配置项精简**：移除 `theme_button_color`、`theme_button_hover_color`、`theme_border_color`、`theme_control_border_color` 自定义配置，统一使用内置色板；旧 `config.toml` 中的上述键会被忽略，不影响其他配置读取。
- **macOS 安装包说明**：当前 macOS 安装包尚未进行 Apple Developer ID 签名与公证，首次打开需按 README 指引放行；本版本为预发布构建，不会推送至正式版自动更新通道。

### 工程与构建
- 发布流水线新增 macOS arm64 构建并上传 DMG 与更新用裸可执行文件，`publish` 门禁等待 Windows 与 macOS 两端构建成功后再正式发布；发布与打包范围收敛为 Windows 与 macOS，移除 Linux 更新资产名与未启用的 Linux CI 检查预留。
- 移除主题色自定义配置字段、序列化/解析及 `normalize_theme_color`，并补充主题模式解析与原生偏好单元测试。

### 下载与校验
- **GitHub Releases**：https://github.com/xstar-ovo/RustPin/releases/tag/v0.5.1-preview.1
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
