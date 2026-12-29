# RustShot 架构优化与迁移方案

> 状态：方案阶段，尚未实施。基于 v0.6.0 代码实测校准，目标是在不破坏现有性能与跨平台宿主的前提下，逐步收敛单体、平台耦合与事件/渲染边界。

## 1. 现状评估（按代码实测）

- **workspace 分层方向正确，继续保留**：`rustshot-core` 无平台依赖；`capture / ocr / recorder / stitch / platform` 在 workspace crate 依赖图上只依赖 `core`；`rustshot-app` 是唯一二进制 crate。需要说明的是，`platform / capture / ocr / recorder` 在 Windows 目标下仍会直接依赖 `windows` crate，这是系统层实现的正常依赖，不是本次要解决的问题。
- **规模分布（v0.6.0 实测）**：

  | crate | `.rs` 文件数 | 行数 |
  |---|---:|---:|
  | rustshot-app | 78 | 50,394 |
  | rustshot-capture | 5 | 1,528 |
  | rustshot-core | 5 | 674 |
  | rustshot-ocr | 9 | 3,744 |
  | rustshot-platform | 30 | 6,312 |
  | rustshot-recorder | 5 | 2,003 |
  | rustshot-stitch | 1 | 693 |

- **`rustshot-app` 偏重**：无 `lib.rs`，`main.rs` 实测 1,826 行；`AppController`、全局 `thread_local! RefCell<Option<AppController>>`、热键/托盘/定时器，以及 `dispatch_controller_msg` / `dispatch_app_event` 都集中在这里。`with_controller` 仅被 `main.rs` 自身使用，其他模块主要通过 `controller_bus` 投递消息。
- **阶段 0 的真实约束**：`AppController` 持有 4 个 `slint::Timer`，定时器启动时传入的是静态函数回调；`run_app` 中的 `controller_bus::set_waker` 也是 `'static` 闭包。由于定时器回调生命周期要求，不能只靠函数搬家就改成显式 `&mut AppController`，否则会遇到自引用或生命周期问题。此外，`dispatch_controller_msg` 中托盘右键菜单会先释放 `CONTROLLER` 借用再弹模态菜单，搬迁时必须保留这条防重入约束。
- **平台代码渗漏到 app**：`crates/rustshot-app/src` 实测有 21 个文件、153 处直接使用 `windows::Win32`，但性质不同，不能一概而论：
  - 事件入口：`main.rs` 中的隐藏 `win32_bridge` 窗口，约 130 行，还直接引用 `app_events` 与 `controller_bus`。
  - 渲染/文字：`canvas/d2d.rs`（Direct2D/DirectWrite）、`text.rs`（DWrite）等。
  - 窗口宿主/UI：`floating_ui.rs`、`pin.rs`、`record_ui/*`、`stitch_ui.rs`、`settings_ui/overlay_win.rs`、`bars_host.rs`、`pin_host.rs`、`banner_host.rs`、`toast_host.rs` 等。
  - 通用窗口/系统工具：DPI、置顶、鼠标穿透、隐藏任务栏、窗口查找等，分散在上述宿主模块中。
- **双宿主并存是有意设计**：`settings_ui/overlay_host.rs` 中，Windows 使用 Win32 GDI `CreateDIBSection + BitBlt`（规避 Slint/WGL 全屏触发 Exclusive Fullscreen / G-Sync 黑屏、免 BGRA→RGBA 拷贝、保持亚毫秒脏区刷新），非 Windows 使用 `overlay_slint.rs`；`bars_host.rs` 同样保留预热 HWND/OpenGL 池与 DWM 同步显现。Windows GDI/D2D 路径不能为了“统一”而牺牲。
- **平台事件入口不统一**：Windows 依赖 `main.rs` 隐藏窗口接收 `WM_HOTKEY / WM_CLIPBOARDUPDATE / ...`，macOS 依赖 `poll_runtime_events` 定时轮询后转发 `controller_bus`。当前 `RuntimeEvent` 只有 5 个变体，Windows 桥接还额外处理系统主题、时间/电源等事件，统一事件模型时需要补齐。
- **验证能力现状**：CI 有 `macos-check`（`macos-15`，`cargo check --workspace --target aarch64-apple-darwin`，非阻塞）；发布工作流目前只产出 Windows 包。macOS 真机回归与发布物验证仍依赖人工，Windows 性能回归必须依赖自动化基线。

## 2. 目标与边界

**目标**：缩小 `main.rs` 与控制器职责；统一平台事件入口；把真正跨平台的像素/状态/光栅逻辑从宿主体中拆出，使之可单测、可复用；在不预设 Linux 目标的前提下保留未来接入可能。

**边界原则**：

- `rustshot-platform` 只负责系统集成（事件、窗口系统工具、OS 服务、权限等），**不承载** Direct2D/DWrite、蒙层宿主渲染或 UI 语义。
- 共享渲染 crate 只负责跨平台像素、几何、状态机与软件光栅化，**不依赖** Slint、`rustshot_platform` 对话框、配置存储、OCR 或窗口宿主。
- Windows 原生宿主与 D2D 快速路径保留在 app / 独立 Windows 后端，不进入纯渲染核心。
- 宿主（`overlay_win.rs` / `overlay_slint.rs`、`*_host.rs`）继续保留窗口句柄、消息循环与提交像素职责。

## 3. 阶段 0：控制器模块化与 `lib.rs` 拆分（低风险，2~4 天）

- 将 `AppController`、`GlobalHotkeySet`、`LaunchArgs`、定时器回调以及 `dispatch_controller_msg` / `dispatch_app_event` 从 `main.rs` 抽到 `src/controller/` 模块；`rustshot-app` 拆出 `lib.rs + main.rs`，`main.rs` 只保留参数解析、单实例、初始化与事件循环入口。
- 本阶段保留薄 `with_controller` 兼容层，**不强制消除** `thread_local`；定时器归属与 `controller_bus` 唤醒机制保持现状，避免在搬家同时引入生命周期/重入改造。
- 保留托盘菜单“释放借用后再弹模态菜单”的防重入顺序；`lib.rs` 明确对外只暴露 `run_app` 等最小入口，内部模块按需开放给测试。
- **验收**：`main.rs` 缩减到约 200~300 行；启动参数解析、消息分发映射有单元测试；`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 通过；Windows 烟测与性能基线不退化；macOS `cargo check --target aarch64-apple-darwin` 通过。

## 4. 阶段 0.5：消除控制器全局单例（可选，2~4 天）

- 只有在阶段 0 完成后仍有明确测试/可维护性收益时再做；不阻塞后续阶段。
- 设计上必须避开 `AppController` 持有定时器、定时器闭包又捕获控制器的自引用循环：可将 `slint::Timer` 移出控制器由运行器持有，或让回调继续向 `controller_bus` 投递消息，由主循环统一驱动；`controller_bus::set_waker` 改为由运行器注入的唤醒适配器。
- 目标是把消息分发改为可在测试中构造 `&mut AppController` 直接驱动，不依赖全局槽位；如改造成本超预期，允许保留 `with_controller` 作为长期薄封装。

## 5. 阶段 1：收敛平台边界（分两步，约 1~1.5 周）

### 1a 统一事件入口（1~2 天）

- 将 `win32_bridge` 隐藏窗口下沉到 `rustshot-platform` 的 Windows 后端，通过回调/通道向 app 投递事件，禁止 platform 反向依赖 `app_events` / `controller_bus`。
- 统一 `RuntimeEvent` 并扩展系统主题、系统时间/电源、托盘命令等变体（或提供通用事件枚举）；托盘命令到 `AppEvent` 的映射仍在 app 侧完成；macOS `poll_runtime_events` 对不支持的事件明确为空操作。
- **验收**：热键、托盘左右键与菜单命令、剪贴板监听、主题切换、时间/电源事件行为与现状一致；app 中不再存在 `win32_bridge` 模块；macOS 交叉检查通过。

### 1b 通用窗口辅助能力下沉（3~5 天）

- 按清单把 DPI、窗口查找、置顶、鼠标穿透、隐藏任务栏等**通用系统窗口工具**抽到 platform（函数或窄 trait），调用方改为平台接口。
- 本阶段**不要求** app 内 `windows::Win32` 引用清零：`canvas/d2d.rs`、`text.rs`、`floating_ui.rs`、`pin.rs`、`record_ui/*`、`stitch_ui.rs`、`settings_ui/overlay_win.rs`、`bars_host.rs` 等渲染/宿主相关引用保留在 app 或后续 Windows 后端中，并登记成清单逐项消化。
- **验收**：事件/业务状态/通用窗口工具不再直接调用 Win32；剩余 app 内 Win32 引用仅存在于显式登记的宿主/渲染文件；Windows 真机回归多屏 DPI、置顶、穿透、隐藏任务栏、全屏/G-Sync 场景。

## 6. 阶段 2：抽取纯渲染逻辑（分两步，约 2~3 周）

> 不把 `render/ + canvas/ + image_editor/ + session/` 一次性塞进同一个 crate。四个目录对其他 app 模块有 253 处引用，且混有平台对话框、OCR、配置、pin/toast 等应用依赖；应按“纯渲染纵切”和“会话状态解耦”分开做。

### 2a 纯渲染核心纵切（5~8 天）

- 先抽真正自包含的部分：`canvas/types.rs`、`canvas` 绘制与编辑状态机、软件光栅化、`render/surface.rs`、`render/primitives.rs` 以及文字栅格化（parley/swash）等；共享的 `text` / `theme` / `icons` / `size_editor` / `color_picker` 等支撑模块逐项决定并入还是定义最小接口，不把 `session` / `image_editor` / `config` / OCR / `rustshot_platform` 拖入新 crate。
- 新 crate（如 `rustshot-render`）公共边界只接收 `rustshot_core` 几何/像素类型，输入输出保持无 Slint、无宿主依赖；先把 `Surface` / 画布渲染 / 文字栅格测试跑起来。
- `canvas/d2d.rs` 作为 Windows 专属后端，通过 feature（如 `windows-d2d`）或独立后端 crate 挂回，保留当前 Direct2D/DirectWrite 快路径与软件回退，不改变默认 Windows 行为。
- 加入 workspace members，并在 dev profile 为热点新 crate 配置 `opt-level = 3`；先记录基线再对比 4K 拖拽帧耗时、F1 启动/Esc 退出、录制标注帧率与内存峰值。
- **验收**：Windows 像素级输出与现版本一致（截图/渲染回归测试）；性能不低于基线（如有偏差需在合入前定位并说明）；纯逻辑可脱离 GUI 跑单测；macOS 交叉检查通过。

### 2b 会话 / 图像编辑状态解耦（5~8 天，可选）

- 对 `session/`、`image_editor/` 先切断应用依赖：`rustshot_platform::SnapWindow`、`rustshot_ocr::OcrResult`、`config::AnnotationPrefs`、`pin`、`toast`、`settings_ui` 通过回调/端口接口反转，或保留在 app 领域层不强行搬走。
- 只有依赖切断且接口稳定后，才考虑拆为独立领域 crate（如 `rustshot-session`），**不要并入渲染 crate**。
- 若当前目标只是降低 `app` 复杂度，完成 2a 后可暂停 2b，先收集维护收益。

## 7. 阶段 3（可选，多周）：宿主抽象与多平台扩展

- 在 2a/2b 边界稳定后，再逐窗口定义窄 trait（如先试点 `OverlayHost` 生命周期，而不是一次覆盖 `OverlayHost / BarsHost / PinHost` 全部语义），允许 Windows 继续使用现有 Win32 原生后端，macOS/Linux 使用 Slint 后端。
- 是否新增 Slint Windows 后端需先在 4K/多屏/HDR/G-Sync/IME 下做基准与稳定性验证；**Windows 默认不切换**，当前 GDI 方案是性能与稳定性决策。
- 若长期要做 Linux：复用 `xcap` + Slint 宿主 + 新增 Linux `platform` 后端与发布/打包方案；先补齐真机与基准数据，再决定是否投入。
- 前置条件：macOS/Linux 真机验证能力与发布物方案明确；否则阶段 3 保持可选，不阻塞前三步。

## 8. 明确不做

- 不把 Windows 已验证的 Win32 GDI/D2D 蒙层强行迁到 Slint。
- 不把 Direct2D/DWrite 或窗口宿主代码塞进 `rustshot-platform`，也不做包揽四个目录的“大渲染 crate”。
- 不重写 `capture / ocr / recorder / stitch` 算法 crate。
- 不在性能基准完成前统一 UI 框架或做一次性大爆炸重构；阶段 1 不把“app 零 Win32 引用”作为验收口号。

## 9. 风险与验收

- 阶段 0~2 改动面较大，每阶段独立提交/可回滚，不混入行为改动；进入实施前先记录当前版本基线（性能、内存、关键回归清单）。
- 回归清单：启动/退出、单实例、热键/托盘/剪贴板监听、系统主题与电源事件、截图/贴图/历史/OCR/录制/长截图/图像编辑、卸载与更新、多屏混合缩放、置顶/点击穿透、全屏 G-Sync 切换；性能指标：4K 拖拽帧耗时、F1 启动与 Esc 退出、录制标注帧率与内存峰值。
- macOS 本地无法真机验证：开发机只能跑 `cargo check --workspace --target aarch64-apple-darwin`，CI 的 `macos-check` 仍为非阻塞；任何影响 macOS 的改动需在合并前补充 macOS 真机人工验收（发布流水线当前只有 Windows 包，macOS 发布物需另行确认）。
- 跨 crate 抽取可能影响开发构建的内联与增量编译：热点 crate 必须保留 dev 优化配置，性能指标以合入前后实测为准。
