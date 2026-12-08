# 代码注释规范

## 通用

- **结构**：第一段自然语言就是一句话契约（第一个空行前的内容进搜索与包概览，务必一行）；细节与设计原因放后续段落。
- **内容**：写业务契约与设计原因（单位、状态转换、错误边界、时序参数），不复述代码或签名；无内容的小节不留空；禁止用注释记载变更历史（那是 git 的事），禁止写外部参考项目来源。
- **引用**：跨项引用用可校验链接——Go 用 `[Type]` / `[pkg.Type]` intra-doc 链接；不要写「见 xx.go 第 N 行」这类行号引用（行号会漂移）。
- **版本边界**：注释只写当前实现与契约，禁止出现「旧版 / 新版 / 1.x / 2.0」的对比、迁移来历、替代关系或「照搬自某文件」的表述；重构与迁移说明只允许写在 README 的发版章节或 `docs/` 的迁移记录里，源码（含 godoc、字段简注、测试注释、变量名）一律不出现。
- 自动生成的文件（mygo 绑定、codegen 产物）与上游生成代码不适用本规范；存量代码不批量补。

## Go

新增或修改的声明紧贴写 godoc 行注释 `//`（Go 文档工具只认 `//`，不用 `/** */`）。覆盖关键字：`package`、`func`（含方法）、`type`（struct / interface / 别名）、`const`、`var`；导出与非导出声明同样适用，未导出的辅助函数不豁免。按形态要求：

- **package**：每个包至少一个文件写 `// Package xxx ...` 包注释，说明包的职责与边界；单文件包可附「文件职责」说明。
- **func / 方法**：注释以标识符名开头，一句话契约；随后说明参数语义（单位、零值含义、取消行为）、每个返回值的含义与特殊值（`nil`、空切片、零值、`bool` 为 `false` 的条件）；返回 `error` 的写明错误边界与判定方式（`errors.Is` / `errors.As` 的哨兵或类型）。
- **type（struct / interface）**：一句话契约；struct 每个字段带行尾 `//` 简注（单位、格式、零值语义），需要进悬停提示的用前置 `//`；interface 每个方法按 func 规范写。
- **const / var**：标量字面量一句话契约即可；`const` / `var` 分组（枚举、配置表）组注释说明整组含义，每个成员行尾 `//` 简注取值语义。
- **弃用**：单独一段以 `Deprecated: ` 开头（godoc 标准段落），注明替代方案。
- **结构**：一句话契约 → 参数/返回值/错误边界正文 → 设计原因；示例代码写进 `_test.go` 的 `Example` 函数，不塞进注释。
- **测试文件**：`Test*` 函数注释说明验证的行为契约与回归背景，不复述断言步骤。

Go 示例：

```go
// Package semver 提供项目内部使用的简化版本号解析和比较。
// 它只接受 v?N、v?N.N 或 v?N.N.N 三种数字版本，不支持 prerelease/build metadata。
package semver

// Parse 解析 v?N(.N){0,2} 格式版本，并把缺失段补 0。
// 任一段为空、包含非数字字符或超过三段时返回 false。
func Parse(value string) (Version, bool)

// ConfigItem 是通用配置项结构。
// value/default_value 都以字符串保存，业务层负责按 value_type 做类型转换和枚举校验。
type ConfigItem struct {
	Key       string // 稳定配置键，例如 startup.auto_launch
	ValueType string // 值类型：bool、int、string
	UpdatedAt string // 更新时间（RFC3339 UTC）
}

// DownloadAndVerify 下载更新资产并校验 SHA256，返回落盘路径。
// ctx 取消时中止下载并清理临时文件；progress 为 nil 时不上报进度。
// 校验不匹配返回 error 并删除已下载文件。
func (m *Manager) DownloadAndVerify(ctx context.Context, asset ReleaseAsset, progress ProgressFunc) (DownloadResult, error)
```

## 工程结构

```
main.go                 入口：单实例、窗口、菜单、托盘装配
internal/app/           应用层：窗口与界面（view、tabs、toolbar、status、menu、tray、window、actions）
internal/document/      文档模型：Doc 与读取（document）、编码探测（encoding）、保存（save）
internal/settings/      设置：全局设置读取（settings）、编辑器偏好（editor）
resources/              图标与打包资源；nsis/forge.nsh 是安装器钩子
tools/internal/minikey/ minisign 私钥解密与签名、验签
tools/keyconv/          更新密钥从 minisign 格式换成裸 Ed25519
tools/updatesign/       安装包 minisign 签名与更新清单生成
```

依赖方向只能自上而下：`main → internal/app → internal/{document,settings}`。`internal/app` 之外不引用界面，领域包之间互不依赖，需要回调时由应用层注入函数值。

- 新功能落 `internal/<模块名>/`，一个包只负责一类职责；包内按子职责拆文件（`window.go`、`tray.go`），不建大而全的单文件；跨包共享的类型放使用方，不建 `common`。
- 界面一律在 `internal/app` 内实现，不单独建桌面壳包；窗口生命周期、托盘、关闭与退出都属于应用层。
- 测试与实现同包（`*_test.go` 放包内），不要另建 `tests/` 目录。
- 文件按职责命名：`window.go`、`tray.go`、`encoding.go`，不写 `utils.go`、`helpers.go`。

## 构建与测试

```powershell
go vet ./...                             # 静态检查
go test ./...                            # 单元测试
go build -o forge.exe .                  # 本地运行版本
go tool mygo build -platform windows/amd64   # 打包：exe + 安装器 + 增量包
```

打包产物在 `dist/`，已 gitignore。发版走 tag：`git tag v2.0.x && git push origin v2.0.x`。

## 更新密钥

更新密钥只能沿用仓库已有那一把，**禁止 `mygo keygen` 或 `minisign -G` 生成新密钥**：公钥已钉在 `mygo.json` 的 `updates.publicKey` 与已发布客户端的配置里，换钥等于让所有已安装用户再也收不到更新。私钥是 minisign 的 rsign 加密格式（空密码），只放本机受限目录与 CI secret，`.gitignore` 已挡 `mygo-update.*` 与 `.tmp/`。

同一把钥匙对应两种签名，发布时都要有：

```powershell
go run ./tools/keyconv -in .tmp/forge-updater/forge.key -out $env:USERPROFILE\forge-update-keys -pub .tmp/forge-updater/forge.key.pub
go run ./tools/updatesign -key .tmp/forge-updater/forge.key -pub .tmp/forge-updater/forge.key.pub `
  -file dist/windows-amd64/forge-setup-2.0.0-amd64.exe -version 2.0.0 `
  -url https://github.com/chencn/forge/releases/download/v2.0.0/forge-setup-2.0.0-amd64.exe `
  -latest dist/windows-amd64/latest.json -out dist/windows-amd64/setup.sig
```

`keyconv` 产出的裸 Ed25519 密钥给 `update-<platform>.json` 用（签名对象是归档的 SHA-256 摘要）；`updatesign` 产出 minisign 签名与 `latest.json`，给只认 minisign 的老客户端用（签名对象是安装包的 BLAKE2b-512 预哈希）。两者都必须指向同一个安装包与同一个版本号，验签失败就等于发了一个没人能升的版本。
