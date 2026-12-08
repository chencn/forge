# Forge 2.0

长得像 IntelliJ IDEA 的轻量代码编辑器，**没有 Electron、没有 Tauri、主界面没有 webview**。界面用 Go + [MyGo](https://github.com/egoist/mygo) 在 GPU 上直接绘制：Windows 走 Direct3D 11，macOS 走 Metal，Linux 走 OpenGL。

这是 2.0 的原生重写，技术栈只有 Go。v1.x 的 Tauri + React 实现留在 `main` 分支，不再合并回来。

## 现状

只完成了**文本编辑器**，其余模块（资源管理器、Git、运行、终端、AI、设置）还没有移植。当前能用的：

- 多标签：点击切换，`✕` 关闭；有未保存改动时标签与窗口标题带 `•`。
- 打开 / 保存 / 另存为：系统原生文件对话框，支持多选打开；同一路径只打开一次。
- 编码沿用：非 UTF-8 文件按 GB18030（兼容 GBK / GB2312）解码，保存按原编码写回；换行风格（LF / CRLF / CR）逐行保留。
- 语法高亮 35+ 语言，按扩展名与 shebang 识别；缩进按文件内容自动探测。
- 差异标记：装订线上标出相对磁盘的增删改行（编辑器保留打开时的文本作为差异基线）。
- 编辑器能力：多光标、列选择、折叠、查找替换、括号自动闭合、补全框（待接 LSP）、软换行开关。
- 状态栏：行/列、选区数、缩进、编码、换行、语言、行数、未保存标记。
- 关闭有改动的标签时弹「保存 / 不保存 / 取消」。
- 原生菜单：新建、打开、保存、另存为、关闭，带 `CmdOrCtrl` 加速键。
- 命令行与文件关联：`forge <路径>` 直接打开，`App.OnOpenFile` 接住系统双击打开的文件。

## 跑起来

需要 Go 1.27+（MyGo 的要求）。

```bash
go run .                     # 打开空窗口
go run . src/App.tsx         # 启动时打开文件
go test ./...                # 编码、保存、差异基线的单元测试
go vet ./...                 # 静态检查
```

打包安装包（mygo CLI 负责把 Go 程序变成 .exe / .dmg / .deb）：

```bash
go run github.com/egoist/mygo/cmd/mygo@v1.0.0-beta.6 build
```

## 工程结构

| 文件 | 内容 |
| --- | --- |
| `main.go` | 入口：窗口、原生菜单、命令行参数与文件关联打开 |
| `app.go` | 界面与动作：标签条、工具栏、编辑器面板、状态栏，以及打开/保存/关闭 |
| `doc.go` | 文档模型：缓冲区、编码探测与写回、差异基线、标题与未保存状态 |
| `doc_test.go` | 编码往返、保存清除脏标记、另存为改路径的单元测试 |
| `mygo.json` | MyGo 工程配置：应用名、标识符、版本号 2.0.0 |

## 没做的

- 界面文案写死中文，还没接 `mygo` 的 i18n 与中英切换。
- 编辑器是 Zed 风格键位，IDEA / Eclipse 快捷键方案要用 `editor.Bindings` 整表覆盖。
- 没有 `Ctrl+Tab` 切标签、8 MiB 单文件保护、外部改动自动重载（等接 `plugins/watch`）。
- 应用图标（`resources/icon.png`）、代码签名、自动更新（`mygo.json` 的 `updates`）还没配。
- 文件关联还没在 `mygo.json` 的 `fileAssociations` 里声明，目前只认命令行参数。

## 参考

v1.x 的实现细节和设计文档在 `main` 分支的 `docs/` 下，需要时用 `git show main:docs/features/...` 查阅，作为移植规格。
