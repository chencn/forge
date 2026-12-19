# 代码注释规范

新增或修改的 Rust 声明按 rustdoc 规范写文档注释：模块和 crate 用 `//!`，条目用 `///`，文档注释放在属性之前。注释统一使用简体中文，标识符、协议名和第三方库名称保持原文。

## 适用范围

- 公开 API、模块、结构体、枚举和公开常量必须有文档注释，工作区已启用 `missing_docs` 检查。
- 私有辅助函数和结构只在契约、边界或设计原因不直观时写文档注释；不要给局部变量机械加注释。
- 自动生成的文件和存量代码不批量补注释。
- 修改已有代码时同步更新受影响的文档注释，不保留与当前行为不符的内容。

## 写法

- 第一段一句话写清契约，第一个空行前的内容会进入模块概览和搜索结果；细节、边界条件和设计原因放在后续段落。
- 不复述函数签名，不逐个复述参数和返回值；写单位、状态转换、错误边界、时序参数、并发安全、持锁、取消、副作用和调用限制。
- 文档小节顺序：一句话契约 → 细节正文 → `# Errors` / `# Panics` / `# Safety` → `# Examples`。
- 返回 `Result` 的函数在 `# Errors` 中逐项说明错误变体及触发条件，使用 intra-doc 链接，例如 [`Error::Variant`]；可能 panic 的写 `# Panics`；unsafe 函数写 `# Safety`。当前工作区禁止 `unsafe_code`，如确需局部放开，同时写 `# Safety` 和 `SAFETY` 注释。无内容的小节不要保留空标题。
- 结构体、枚举、字段和枚举变体写一句话含义，必要时说明单位、默认值和取值约束；仅源码阅读用的说明可以用行尾 `//` 简注，需要进入文档的用前置 `///`。
- 跨项引用使用可校验的 intra-doc 链接，例如 [`Type`]；不要写“见 xx.rs 第 N 行”这类容易失效的引用。
- 废弃项使用 `#[deprecated(note = "...")]` 属性，不靠注释说明。
- `# Examples` 中的代码按 doctest 执行；不能直接运行的标注 `no_run` 或 `ignore`，只作展示的标注 `ignore`。
- 不写变更历史、不写外部参考项目来源、不复述代码本身；没有信息量的注释直接删掉。

## 工作区约束

遵循 `Cargo.toml` 中 `[workspace.lints]` 的约束：`unsafe_code = "deny"`，并启用了 `missing_docs`、`broken_intra_doc_links`、`private_intra_doc_links`、`missing_errors_doc`、`missing_panics_doc`、`missing_safety_doc`、`undocumented_unsafe_blocks` 和 `doc_markdown`。不要通过新增空泛注释规避这些检查，应补全真实契约。

## 示例

````rust
/// 读取配置文件；文件不存在时使用默认配置。
///
/// 路径解析受当前工作目录影响，调用方应在启动阶段调用。
///
/// # Errors
///
/// - [`ConfigError::Io`]：文件存在但读取失败
/// - [`ConfigError::Parse`]：内容不是合法 JSON
///
/// # Examples
///
/// ```no_run
/// let config = load_config(path)?;
/// ```
fn load_config(path: &Path) -> Result<Config, ConfigError>

/// 已加载的配置。
struct Config {
    /// 配置文件路径
    path: PathBuf,
    /// 操作超时时间，单位秒，默认 30
    timeout_secs: u64,
}
````