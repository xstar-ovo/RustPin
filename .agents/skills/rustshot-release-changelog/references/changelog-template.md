# RustShot 更新日志标准模板

> 适用于 `CHANGELOG.md` 顶部追加条目，以及 GitHub Releases 正文。使用前请删除无内容的分组。

```markdown
## [vX.Y.Z] - YYYY-MM-DD — <一句版本核心主题>

### 新增功能
- **<功能名称>**：<面向用户的能力描述与使用入口>

### 优化与性能
- **<优化模块>**：<带来的体验、帧率、内存或体积改进，有量化数据时尽量给出>

### 问题修复
- **<受影响场景>**：<修复的现象与根因简述>

### 升级与兼容提示
- <如存在配置变更、旧版本手动覆盖要求等，在此明确说明；无则删除本节>

### 工程与构建
- <CI、打包、分发渠道等工程变更；无则删除本节>

---

### 下载与校验
- **GitHub Releases**：https://github.com/xstar-ovo/RustPin/releases/tag/vX.Y.Z
- **发布文件**：`rustshot.exe`（Windows x64 单文件便携版）、`rustshot.exe.sha256`、`RustShot-windows-x64.zip`（预发布通道对应文件名为 `rustshot-dev.exe`、`rustshot-dev.exe.sha256`、`RustShot-dev-windows-x64.zip`）
```

---

## 示例版本

```markdown
## [vX.Y.Z] - YYYY-MM-DD — 一句版本核心主题

### 新增功能
- **功能名称**：面向用户的能力描述与使用入口。

### 问题修复
- **受影响场景**：修复的现象与根因简述。

### 工程与构建
- 发布流水线生成并上传 `rustshot.exe.sha256` 校验文件。
```
