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

打包安装包（mygo CLI 已固定在 `go.mod` 的 tool 指令里）：

```bash
go tool mygo build                                   # 当前平台
go tool mygo build -platform "windows/amd64,windows/arm64"   # 指定目标
go tool mygo build -upload                           # 构建并传到 GitHub 草稿 release
```

## 桌面基础设施

已经接好的东西：

- **单实例**：第二个进程拿不到锁就把参数转给已运行的实例，然后退出；已运行实例打开这些文件并前置窗口。
- **托盘驻留**：按 `internal/desktopapp/shell.go` 对齐 1.x 的 `tray.rs`——菜单只有「显示主窗口 / 退出」两项，左键点图标叫回窗口、右键才弹菜单，tooltip 是 `Forge`，图标与窗口图标同一张（`resources/icon.png`），不另做 32×32 小图。
- **关闭行为**：读 1.x 的 `settings.json` 的 `closeBehavior`，`tray` 收进托盘、`quit` 直接退出；退出前按 `editor.saveOnExit` 保存所有脏文档，保存失败或取消就留在窗口里。
- **窗口记忆**：沿用 1.x 的 `%APPDATA%\app.forge.desktop\.window-state.json`，只改 `width/height/x/y/maximized`，旧版的 `prev_x`、`decorated` 等键原样保留；首次启动 1280×820、最小 760×500，与 `tauri.conf.json` 一致。
- **应用图标与文件关联**：`resources/icon.png`（512×512，窗口与托盘共用）、`resources/icon.ico`（Windows）；`mygo.json` 的 `fileAssociations` 把常见文本/代码扩展名登记给 Forge，双击即可打开。
- **自动更新**：`mygo.json` 的 `updates` 指到 `chencn/forge` 的 release；app 用 `plugins/updater`，后台检查、Sparkle 式更新窗口、签名校验都在。菜单「帮助 → 检查更新…」可手动触发。
- **CI**：`.github/workflows/ci.yml` 跑 vet / test / build；`.github/workflows/release.yml` 在推 `v*` tag 时三平台并行构建，上传到同一个草稿 release（Windows 安装包在 Ubuntu runner 上用 NSIS 打）。

### 发布与密钥

**沿用 1.x 那把密钥，没有另起一套。** 1.x 的公钥钉在 `tauri.conf.json` 的 `plugins.updater.pubkey`（minisign 文本），私钥是 rsign 加密格式，备份在 `D:\app\备份\软件打包公钥私钥\forge\forge.key`（空密码）。mygo 要的是裸 Ed25519，所以用 `tools/keyconv` 换编码，密钥本体不变：

```bash
go run ./tools/keyconv -in "D:\app\备份\软件打包公钥私钥\forge\forge.key" -out %USERPROFILE%\forge-update-keys
```

工具会打印 keynum 与公钥；keynum 必须与旧公钥文件里的 `A408F31758A200A0` 一致，公钥是 `8itcFe53zlZhlCQ0snrqeZB0evNmJESeI2BTy8wRW9g=`（已写进 `mygo.json` 的 `updates.publicKey`）。输出 `mygo-update.key`（base64 的 64 字节私钥）与 `mygo-update.pub`。

**私钥必须备份、绝不能入库**（`.gitignore` 已挡）。丢了它，已安装的用户再也收不到更新；泄露了，别人可以给你所有用户推代码。CI 里放 `MYGO_UPDATER_PRIVATE_KEY`，内容是转换后的 `mygo-update.key`（不是 1.x 的 `forge.key` 原文）：

```bash
gh secret set MYGO_UPDATER_PRIVATE_KEY < %USERPROFILE%\forge-update-keys\mygo-update.key
```

发版就是打 tag：

```bash
git tag v2.0.0 && git push origin v2.0.0
```

workflow 建好草稿 release，三平台构建上传，你审核后手动点发布，用户端才会看到更新。

### 1.x 的自动升级

密钥相同不等于老客户端能自动升上来：1.x 的 updater 只认 `releases/latest/download/latest.json` 里 tauri 格式的条目和 minisign 签名（BLAKE2b 预哈希 + trusted comment），mygo 产出的是 `update-<platform>.json` 加裸 Ed25519 签名（对 SHA-256 摘要签），两边文件名与签名算法都不同。

要让 1.x 用户无感升级到 2.0，发版时得额外产一条桥接资产：把 NSIS 安装器用旧 `forge.key` 做 minisign 签名，拼一份 tauri 结构的 `latest.json`（`windows-x86_64-nsis` 条目）传到同一个 release。这一步还没写进 workflow，需要时再加。

## 工程结构

```
main.go                 入口：单实例、窗口、菜单装配
app/                    应用层：页签、编辑器、状态栏、打开/保存/关闭
internal/desktopapp/    桌面壳：托盘、窗口几何、关闭与退出
internal/document/      文档模型：缓冲区、编码探测与写回
internal/settings/      读 1.x 的 settings.json
tools/keyconv/          1.x 更新私钥换成 mygo 格式
resources/              图标
```

依赖方向自上而下：`main → app → internal/*`，`internal` 之间不反向依赖应用层。

## 没做的

- 界面文案写死中文，还没接 `mygo` 的 i18n 与中英切换。
- 编辑器是 Zed 风格键位，IDEA / Eclipse 快捷键方案要用 `editor.Bindings` 整表覆盖。
- 没有 `Ctrl+Tab` 切标签、8 MiB 单文件保护、外部改动自动重载（等接 `plugins/watch`）。
- macOS 未签名/未公证（首次打开要右键「打开」绕过 Gatekeeper），Windows 未做代码签名（SmartScreen 会提示）；两者的 CI 签名步骤还没加。
- 应用图标是 v1 留下的 512×512，建议换成 1024×1024 的成品图。

## 参考

v1.x 的实现细节和设计文档在 `main` 分支的 `docs/` 下，需要时用 `git show main:docs/features/...` 查阅，作为移植规格。
