# Forge

一个长得像 IntelliJ IDEA 的轻量代码编辑器，原生 Rust 实现，没有 WebView、没有 JVM。

界面不用重新学：左边资源管理器，顶上工程下拉、分支下拉、运行按钮，提交面板、Git 日志、终端、运行窗口、Maven 面板都在 IDEA 用户习惯的位置，右键菜单的排法也照着 IDEA。但它不是 IDEA：没有后台索引，启动就是启动，不用等它"加载项目"，内存占用也小得多。

适合这几种情况：

- 习惯了 IDEA 的操作，但不想为了改几十行代码开一个吃两三个 G 内存的 IDE。
- 代码大部分是 AI 写的，活是看、改、提交、跑起来验证，需要那颗资源管理器和那个 Git 面板，用不上重构和框架支持那一套。
- 同时开好几个项目的窗口，不想每个都是几百兆。
- 只需要一个能读代码、能 diff、能提交、能调试、能跑脚本的编辑器。

## 有什么

界面

- IDEA 风格主工具栏与活动栏：打开工程、切分支、运行配置、资源管理器、提交、终端、运行、Git 日志、Maven、设置。
- 终端、运行、Git 日志等面板可以在底部槽和编辑器页签之间挪，侧栏宽度和底栏高度能拖；多窗口，跨窗口移动标签页。
- 内置多套主题（含 IDEA 配色），简体中文 / 繁体中文 / English，快捷键可导入 IntelliJ IDEA、Eclipse 等方案，插件语言包可扩展。

编辑器

- 自研原生编辑器（CPU 渲染），多标签、标签拖拽排序、未保存圆点、中键关闭；366 个可绑定动作。
- 语法高亮覆盖数十种语言（Rust、Java、Kotlin、Go、Python、TypeScript、Angular、Makefile 等），括号配对、代码折叠、导入折叠、粘性滚动、迷你地图。
- LSP 集成：补全、跳转定义、查找引用、重命名、工作区符号、问题面板、内联提示；格式化工具可配置。
- Vim 模式；代码片段（内置与用户自定义）；随处搜索、按名找文件、全文搜索（大小写/整词/正则/文件名掩码）。
- 预览：Markdown、SVG、图片、PDF、EPUB、DOCX、LaTeX、表格等；差异视图可比较文件、提交与工作区变更，支持逐块暂存。

Git

- 提交面板：变更分组暂存、写说明提交或提交并推送、修正上一次提交；AI 生成提交信息（可配置）。
- 分支：签出、新建、重命名、删除、合并、变基、worktree、标签、推送；多仓库日志。
- Git 日志三栏：分支树 / 提交列表 / 提交详情，筛选、多选，cherry-pick、revert、重置（软/混合/硬）、创建补丁、比较版本。
- 冲突处理逐文件选边；合并/变基/cherry-pick/revert 中途可继续或中止；blame、文件历史。
- 调用系统 `git`，配置和凭证照用，不用另外装东西。

运行与调试

- 运行配置识别常见工程（Maven 含 Spring Boot、Gradle、Cargo、Go、Python、Node 脚本、.NET 等），可改工作目录与环境变量，运行/重跑/停止，停止连子进程一起杀。
- 调试子系统（DAP）：断点、调试面板、会话控制，插件可贡献调试器。
- Maven 面板：生命周期、依赖与插件目标一键运行。
- 内置终端跑系统 shell，多会话，收起或挪到页签不中断进程；SSH 终端与远程工作区（经系统 `ssh` 打开远端目录，含端口转发）。

插件

- 插件市场走官方索引（固定提交归档 + 摘要校验），可安装社区插件：语言、主题、快捷键、代码片段、调试器、侧栏按钮、语言包等贡献点。
- 插件有权限授予与隔离，设置页可管理来源、更新与日志。

## 下载

到 [GitHub Releases](https://github.com/chencn/forge/releases) 下载：

| 平台 | 产物 |
| --- | --- |
| Windows x64 | `Forge_<版本>_x64-setup.exe`（NSIS 安装器）、MSI、便携版 zip |
| macOS Apple Silicon | `Forge-<版本>-macos-arm64.dmg` |
| Linux x86_64 / ARM64 | `Forge-<版本>-linux-x64.AppImage` / `Forge-<版本>-linux-arm64.AppImage`，另有 `.deb`、`.rpm` 与 Arch 包 `forge-<版本>-1-<架构>.pkg.tar.zst` |

macOS Intel 版因构建资源紧张暂时暂停发布，恢复后另行通知；Apple Silicon 版正常提供。

应用内更新走本仓库 Releases 的 `latest.json`，下载包经 minisign 公钥验签（镜像只搬运字节，签名本地校验）；更新日志直接拉 GitHub Releases。macOS 找到新版时提示并打开下载页。

## 从源码构建

需要 Rust（`rust-toolchain.toml` 指定版本）与系统 `git`：

```bash
cargo run --release        # 运行
cargo build --release      # 构建，产物 target/release/forge
cargo check --workspace    # 检查
cargo test --workspace     # 测试
```

仓库结构：`crates/winc` 是可执行入口，`winc-app` 是应用主体，`winc-editor`/`winc-syntax`/`winc-lsp`/`winc-layout`/`winc-keymap`/`winc-theme`/`winc-config`/`winc-i18n` 等是拆分出的独立 crate，`release/` 是三平台打包脚本。

基于 [Winc](https://github.com/DEEIX-AI/Winc)。
