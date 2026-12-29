<div align="center">

<img src="assets/icon.png" alt="RustShot Logo" width="88" />

# RustShot

**一款轻量、顺手的跨平台截图与屏幕工作流工具**

[![Windows](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20x64-0078D6.svg?logo=windows)](https://github.com/xstar-ovo/RustPin)
[![macOS](https://img.shields.io/badge/Platform-macOS%2014%2B%20Apple%20Silicon-000000.svg?logo=apple)](https://github.com/xstar-ovo/RustPin)
[![Download](https://img.shields.io/badge/Download-GitHub%20Releases-2589FF.svg)](https://github.com/xstar-ovo/RustPin/releases)
[![Portable](https://img.shields.io/badge/Release-单文件绿色版-2EA043.svg)](https://github.com/xstar-ovo/RustPin/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](https://opensource.org/licenses/MIT)

<br />

<img src="docs/media/demo.gif" alt="RustShot 截图、标注与贴图演示" width="900" />

<sub>截图、标注、贴图、OCR、长截图与录屏，一套工具完成。</sub>

</div>

---

## RustShot 能做什么？

RustShot 是一款面向 Windows 10/11 与 macOS 14+（Apple Silicon）的桌面截图工具。按下快捷键即可截图、标注、复制或保存，也可以把截图固定在屏幕最上层，方便对照资料、整理教程或做演示。

它适合这些场景：

- **日常截图**：截取窗口、网页区域或任意矩形区域，直接复制到聊天、文档或设计稿。
- **教程与汇报配图**：用矩形、箭头、文字、序号、马赛克等工具快速标注重点。
- **对照资料**：把截图贴在桌面上，随时查看，不来回切换窗口。
- **文字提取**：识别图片中的文字，选中复制或一键复制全文。
- **长网页与长表格**：将纵向网页或横向表格合成为一张长图。
- **操作演示**：录制指定屏幕区域，导出 MP4 或 GIF，并可在录屏中显示鼠标和键盘按键。

## 下载与安装

1. 打开 [GitHub Releases](https://github.com/xstar-ovo/RustPin/releases)。
2. 选择最新版本，下载 `rustshot.exe` 即可；同一页面还提供 `rustshot.exe.sha256` 校验文件。
3. 将 `rustshot.exe` 放到任意文件夹，双击运行，无需安装。
4. 首次启动后，RustShot 会驻留在系统托盘中。托盘图标上双击可唤起截图，右键可打开截图、历史、设置和退出等菜单。

> 如果你的组织要求校验下载文件，可使用 PowerShell 计算 SHA-256：`Get-FileHash .\rustshot.exe -Algorithm SHA256`，结果应与 `rustshot.exe.sha256` 中的哈希一致。

### macOS（Apple Silicon）安装

1. 在 Releases 下载 `RustShot-macos-arm64.dmg`，打开后把 `RustShot.app` 拖入 `Applications`。
2. 未签名版本首次打开会被 Gatekeeper 拦截：在 `Applications` 中右键 `RustShot.app` → 打开；或执行 `xattr -dr com.apple.quarantine /Applications/RustShot.app`。
3. 首次启动若提示缺少屏幕录制权限，点击右下角通知前往 **系统设置 → 隐私与安全性 → 屏幕录制** 开启授权，然后重新打开 RustShot。
4. 启动后程序驻留在菜单栏（不显示 Dock 图标）：左键图标开始截图，右键打开与 Windows 一致的托盘菜单。

> macOS 版当前处于持续补齐阶段：截图/贴图/OCR（Vision）/剪贴板历史/全局热键与托盘/MP4 录屏（含系统声与麦克风）已迁移到原生实现（ScreenCaptureKit、AVFoundation），蒙层跨全屏与 Space 置顶、多屏混合缩放坐标、二次启动唤起、⌘/⌥/⇧ 快捷键显示与权限状态面板已补齐；全部功能仍待真实 GUI 验收。

## 快速上手

### 1. 截图

- 按 **`F1`**，或双击托盘图标，开始截图。
- 移动鼠标，RustShot 会优先吸附窗口、按钮和网页区域；拖动鼠标可自由框选。
- 未框选时滚动鼠标滚轮可切换父/子 UI 元素，按 **`Tab`** 可切换“智能元素 / 仅窗口”吸附模式。
- 框选完成后，按 **`Enter`** 复制，按 **`F2`** 贴到桌面，按 **`Ctrl+S`** 另存为 PNG。
- 按 **`Esc`** 或右键可取消本次截图。

### 2. 标注图片

框选完成后，工具栏会出现在选区下方。选择矩形、箭头、画笔、文字、序号或马赛克等工具，直接在截图上绘制；按 **`Ctrl+Z` / `Ctrl+Y`** 撤销或重做，完成后复制、保存或贴图。

- **`M`**：显示像素标尺，方便对齐和测量。
- **`Shift+2 / 3`**：切换折线 / 箭头工具。
- **`Shift+8 / -`**：切换文本 / 水印工具。
- **`C`**：复制当前吸管取到的颜色值，最近取色可在托盘的“最近取色”中找回。

### 3. 桌面贴图

按 **`F2`** 把截图固定在桌面最上层；也可以复制图片、文字或颜色值后，按 **`F3`** 直接贴到鼠标附近。

贴图支持滚轮缩放、拖动位置、`Ctrl+滚轮` 调整透明度、`Ctrl+C` 复制、`Ctrl+S` 保存。右键贴图可以编辑标注、识别文字、旋转、镜像、置顶或设置鼠标穿透；按 **`Shift+F3`** 可隐藏或显示全部贴图。

### 4. 识别文字

框选图片后按 **`T`**，会在选区上识别文字，可划选文字后复制；贴图菜单中的“识别文字”会打开识别结果窗口，支持选中复制或一键复制全文。

默认使用本地 OCR，并开启失败自动回退到 Windows 原生 OCR。如果本机没有可用的 OCR 组件，或想使用 AI 模型识别，可在 **托盘 → 设置中心 → 文字识别** 中切换引擎并检查配置。

### 5. 长截图与录屏

- 框选区域后按 **`L`**：打开长截图。可选择纵向或横向拼接，使用自动滚动，完成后复制、保存、贴图或编辑图片。
- 框选区域后按 **`G`**：打开录屏工具栏。可选择 MP4 / GIF、帧率、倒计时和声音来源，点击开始录制；停止后文件会保存到设置中的目录，并可通过右下角通知直接定位。

### 6. 设置与文件位置

右键托盘图标，选择 **设置中心**，可以修改快捷键、保存目录、贴图外观、OCR 和自动启动等选项。

- 截图保存目录：默认为系统图片目录（Windows `%USERPROFILE%\Pictures`，macOS `~/Pictures`）；录屏保存目录默认为系统视频目录（Windows `%USERPROFILE%\Videos`，macOS `~/Movies`），均可在设置中修改
- 配置与历史索引目录：`%APPDATA%\RustShot`（macOS 为 `~/Library/Application Support/RustShot`）
- 历史记录：托盘 → 截图历史，默认保留 7 天，可在设置中调整保留天数；相同内容在对应分类内去重

---

## 常用快捷键

| 快捷键     | 作用                                   |
| :--------- | :------------------------------------- |
| `F1`       | 开始截图（可自定义）                   |
| `F4`       | 框选后直接复制到剪贴板（可自定义）     |
| `F3`       | 把剪贴板中的图片、文字或颜色值贴到桌面 |
| `Shift+F3` | 隐藏 / 显示全部桌面贴图                |
| `Enter`    | 复制当前截图                           |
| `F2`       | 将当前截图贴到桌面                     |
| `Ctrl+S`   | 保存当前截图为 PNG                     |
| `T`        | 识别当前选区文字                       |
| `L`        | 对当前选区进行长截图                   |
| `G`        | 对当前选区进行录屏                     |
| `Esc`      | 取消当前操作或关闭贴图                 |

更多吸附、取色、标注和贴图快捷键，可在 **设置中心 → 快捷键** 中查看，也可以按自己的习惯重新设置。

## 常见问题

- **需要安装吗？**<br>
  不需要。下载 `rustshot.exe` 后直接双击运行即可，也可以放进 U 盘随身使用。
- **截图保存在哪里？**<br>
  默认保存到系统图片目录（Windows `%USERPROFILE%\Pictures`，macOS `~/Pictures`）。可在 **设置中心 → 保存** 中修改目录，并开启“截图复制或贴图时自动保存 PNG”。
- **录屏保存在哪里？**<br>
  默认保存到系统视频目录（Windows `%USERPROFILE%\Videos`，macOS `~/Movies`）。可在 **设置中心 → 保存** 中修改“录屏保存目录”。录屏结束后，点击右下角完成通知即可在资源管理器中定位文件。
- **OCR 没有结果怎么办？**<br>
  打开 **设置中心 → 文字识别**，确认已选择可用的引擎；也可以切换为 Windows 原生 OCR，或填写本地 OCR / AI OCR 所需配置。默认已开启失败回退，通常无需手动处理。
- **快捷键冲突怎么办？**<br>
  打开 **设置中心 → 快捷键**，点击对应的快捷键框重新录制；如果组合键已被其他软件占用，换一个组合即可。
- **如何退出 RustShot？**<br>
  右键托盘图标并选择 **退出**。直接关闭截图框或贴图窗口只会结束当前操作，不会退出后台程序。

## 开发与构建

如果你希望从源码构建，需要 Windows 10 / 11、Rust 工具链和 Visual Studio C++ 桌面开发组件：

```powershell
cargo run --release -p rustshot-app
cargo test --workspace
cargo build --release
```

macOS（Apple Silicon）本机构建需先安装 Xcode Command Line Tools 与 Rust 工具链：

```bash
cargo build --release --locked --target aarch64-apple-darwin -p rustshot-app
bash scripts/package-macos.sh release   # 生成 dist/RustShot-macos-arm64.dmg 等产物
bash scripts/release-macos.sh v0.5.5    # 构建、打包并上传到已有 GitHub Release
```

更多开发约定请阅读 [CONTRIBUTING.md](CONTRIBUTING.md)。

---

## License

本项目基于 [MIT License](https://opensource.org/licenses/MIT) 开源，欢迎提交 Issue 与 Pull Request。参与贡献前请先阅读 [贡献指南（CONTRIBUTING.md）](CONTRIBUTING.md)。
