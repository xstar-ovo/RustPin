---
name: rustpin-release-changelog
description: >-
  Generates structured per-version changelogs, GitHub release notes, and
  guides the RustPin version release workflow. Use when preparing a release,
  bumping workspace version, updating CHANGELOG.md, or summarizing changes
  between Git tags.
---

# RustPin 版本发布与更新日志规范

在准备新版本发布、生成 `CHANGELOG.md` 或撰写 GitHub Release Notes 时，严格按本流程执行。模板见 [changelog-template.md](./references/changelog-template.md)。

> **CI 与 Release 拆分**（`.github/workflows/ci.yml` 仅做 Windows 阻塞式持续集成校验，`.github/workflows/macos-ci.yml` 为独立非阻塞 macOS 检查，`.github/workflows/release.yml` 仅由版本标签或手动触发），并通过 **Draft → Build → Publish** 门禁确保只有全部阻塞构建通过后才对外发布。

## 1. 版本号、标签与双通道规则

- 采用语义化版本号 `MAJOR.MINOR.PATCH`：
  - `MAJOR`：破坏性架构调整或配置格式不兼容变更。
  - `MINOR`：新增核心功能或重要模块升级（如新工具、热更新、新录屏模式）。
  - `PATCH`：Bug 修复、交互细节与性能微调。
- 版本号**单一事实源**在根目录 `Cargo.toml` 的 `[workspace.package].version`，7 个子 crate 通过 `version.workspace = true` 自动继承；升级版本后运行一次 `cargo check` 或 `cargo test` 同步刷新 `Cargo.lock`。
- **双发布通道规则**（全部由 `.github/workflows/release.yml` 驱动，发布标签均从默认分支 `uat` 对应的提交创建）：
  - **预发布通道（Pre-release）**：标签含 `-` 后缀，推荐格式 **`vX.Y.Z-preview.N`**（如 `v0.5.0-preview.1`），也兼容 `-beta.N`、`-rc.N`、`-dev.YYYYMMDD.N`。
    - 自动标记 `prerelease: true`、`latest: false`，产物沿用 `rustpin-dev.exe`、`rustpin-dev.exe.sha256`、`RustPin-dev-windows-x64.zip`、`RustPin-dev-macos-arm64.dmg`（含 `.sha256`）以及 macOS 应用内更新用的 `rustpin-macos-arm64`、`rustpin-macos-arm64.sha256` 命名。
    - **不会**影响正式版用户的 `/releases/latest` 自动更新检查。
  - **正式通道（Latest Release）**：从 `uat` 推送纯净标签 **`vX.Y.Z`**。
    - 自动标记 `prerelease: false`、`latest: true`，产物命名为 `rustpin.exe`、`rustpin.exe.sha256`、`RustPin-windows-x64.zip`、`RustPin-macos-arm64.dmg`（含 `.sha256`）以及 `rustpin-macos-arm64`、`rustpin-macos-arm64.sha256`。

## 2. 收集版本变更

生成更新日志前，必须从真实 Git 历史提取区间提交，不可凭记忆编造：

1. 查看已有标签：`git tag --sort=-v:refname`
2. 获取上一版本至当前的提交列表：
   `git log <prev_tag>..HEAD --oneline --no-merges`
3. 查看改动范围以确认重点模块：
   `git diff --stat <prev_tag>..HEAD`
4. **提炼与去噪原则**：
   - 将针对同一功能的多次零碎提交合并为 1 条面向用户的完整描述。
   - 过滤纯格式化、拼写修正、内部中间回退等对用户无感知的噪声提交。
   - 面向用户表达“带来了什么新能力 / 解决了什么问题”，**加粗功能关键词开头**，避免直接贴内部函数名或原始 commit 哈希。

## 3. 更新日志标准结构

统一适用于 `CHANGELOG.md` 与 GitHub Release Notes（完整示例见 [changelog-template.md](./references/changelog-template.md)）：

- **版本标题**：`## [vX.Y.Z] - YYYY-MM-DD — <一句版本核心主题>`
- **标准分组**（按以下顺序排列，**仅保留有实际条目的分组，不留空标题**）：
  1. `### 新增功能`
  2. `### 优化与性能`
  3. `### 问题修复`
  4. `### 升级与兼容提示`（仅在配置字段变化、依赖变化或需手动覆盖升级时输出）
  5. `### 工程与构建`（仅在 CI/打包/分发渠道调整时简述）
  6. `### 下载与校验`（每版 Release Notes 末尾附下载与校验说明）
- **下载与校验说明**：每版 Release Notes 末尾附上下载与完整性校验说明：
  - GitHub Releases：`https://github.com/xstar-ovo/RustPin/releases/tag/vX.Y.Z`
  - 产物清单：`rustpin.exe`（Windows x64 单文件便携版）、`rustpin.exe.sha256`、`RustPin-macos-arm64.dmg`（macOS Apple Silicon 安装包，预发布版为 `RustPin-dev-macos-arm64.dmg`）、`rustpin-macos-arm64` 与对应 `.sha256` 校验文件（SHA-256）

## 4. 预发布发包流程（按标签触发，不污染日常提交）

日常 `git push origin uat` 仅运行 `ci.yml`（Windows 格式、Clippy、单测、编译 smoke check，全部为阻塞门禁）与独立的 `macos-ci.yml`（非阻塞 macOS 检查，失败或 runner 排队超时不会阻断 `ci.yml` / `CI Gate`），**不会**每次推送都生成 Release。需要发预发布测试包时按以下方式触发：

| 通道                       | 触发方式                         | 标签示例                                                  | 产物文件名                                                    | Actions Artifact              | 是否推送正式版自动更新                    |
| :------------------------- | :------------------------------- | :-------------------------------------------------------- | :------------------------------------------------------------ | :---------------------------- | :---------------------------------------- |
| **日常 CI**                | `git push origin uat`            | —                                                         | 仅 7 天 CI 构建产物                                           | `rustpin-ci-windows-x64`      | 否                                        |
| **预发布（Preview）**      | 在 `uat` 对应提交推送带 `-` 标签 | `v0.5.0-preview.1` / `v0.5.0-beta.1` / `v0.5.0-rc.1`      | `rustpin-dev.exe` / `.sha256` / `RustPin-dev-windows-x64.zip`、`RustPin-dev-macos-arm64.dmg` / `.sha256`、`rustpin-macos-arm64` / `.sha256` | `rustpin-dev-windows-x64`、`rustpin-macos-arm64` | 否（`prerelease: true`、`latest: false`） |
| **正式版（Latest）**       | 在 `uat` 对应提交推送 `vX.Y.Z`   | `v0.5.0`                                                  | `rustpin.exe` / `.sha256` / `RustPin-windows-x64.zip`、`RustPin-macos-arm64.dmg` / `.sha256`、`rustpin-macos-arm64` / `.sha256` | `rustpin-release-windows-x64`、`rustpin-macos-arm64` | 是（`prerelease: false`、`latest: true`） |

> `dev` 分支仅用于同步上游仓库，不参与日常 CI 发版与标签发布。

### 云端预发布发包

```powershell
# 在 uat 分支确认工作区干净且 CI 通过后，打附注标签并推送
git tag -a "v0.5.0-preview.1" -m "RustPin v0.5.0-preview.1 预览构建"
git push origin "v0.5.0-preview.1"
```

> 也可在 GitHub Actions → `Release` 页面手动点击 `Run workflow`，填写已有标签 `release_tag` 重跑构建与发布，避免通过移动标签重复触发流水线。

### 本地打包命令

```powershell
# 本地打包 dev 预览包（输出 dist/rustpin-dev.exe、.sha256、RustPin-dev-windows-x64.zip）
.\scripts\package.ps1 -Channel dev

# 本地打包 release 正式包（输出 dist/rustpin.exe、.sha256、RustPin-windows-x64.zip）
.\scripts\package.ps1 -Channel release

# 本地已跑完校验后快速重新打包（仅限本地调试）
.\scripts\package.ps1 -Channel dev -SkipChecks
```

```bash
# macOS（Apple Silicon）需先编译 arm64 目标，再生成 RustPin.app 与 DMG
rustup target add aarch64-apple-darwin
cargo build --release --locked --target aarch64-apple-darwin -p rustpin-app
bash scripts/package-macos.sh dev      # 输出 dist/RustPin-dev-macos-arm64.dmg 等
bash scripts/package-macos.sh release  # 输出 dist/RustPin-macos-arm64.dmg 等
```

## 5. 正式发版检查清单（`uat` 直接打标签）

执行发版时按顺序逐项确认：

1. **确认 `uat` 分支基线**：
   `git checkout uat`、`git pull origin uat`；`dev` 仅用于同步上游，不参与发版。
2. **更新版本号与文档**：
   - 修改根 `Cargo.toml` 的 `[workspace.package].version` 并同步 `Cargo.lock`。
   - 更新 `CHANGELOG.md`（若项目维护该文件），并核对 `README.md` 中的版本或新功能说明。
3. **全量验证通过**：工作区干净，且 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全部通过。
4. **提交发版 Commit 并推送 `uat`**：
   - 使用 `chore(release): 发布 RustPin vX.Y.Z <核心主题>` 提交，并推送 `git push origin uat`。
5. **打附注标签并推送触发发布**：
   - 在 `uat` 当前提交创建附注标签（Annotated Tag）：`git tag -a vX.Y.Z -m "RustPin vX.Y.Z: <摘要>"`
   - 推送标签：`git push origin vX.Y.Z`
   - 预发布场景使用带 `-` 的后缀标签，例如 `v0.5.0-preview.1`。
6. **发布后核验**：确认 `prepare` → `build-windows` 成功；预览版在 Windows 产物就绪后由 `publish-preview` 先行发布，`build-macos` 继续上传 macOS 产物（若 runner 排队失败可稍后手动重跑补传）；正式版需 `build-macos` 与 `publish` 全部成功。最终附件应包含 Windows 产物（`rustpin.exe` / `rustpin.exe.sha256` / `RustPin-windows-x64.zip`，预发布为 `rustpin-dev.exe` 命名的对应文件）与 macOS 产物（`RustPin-macos-arm64.dmg` / `.sha256`、`rustpin-macos-arm64` / `.sha256`，预发布为 `RustPin-dev-macos-arm64.dmg`）。
