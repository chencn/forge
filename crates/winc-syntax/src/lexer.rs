//! 编辑器的词法范围与着色类别。

/// [`Token`] 的类别，决定高亮使用主题中的哪种颜色。
///
/// 类别按词法结构划分，主题可以把几种类别映射到同一种颜色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// 普通文本：没有被任何 token 覆盖的部分。
    Text,
    /// 语言关键字。
    Keyword,
    /// 内置常量、内置函数和内置类型名（语言表中列出的名字）。
    Builtin,
    /// 按命名习惯识别的类型名（首字母大写的名字）。
    Type,
    /// 字符串或字符字面量。
    String,
    /// 字符串中的转义序列（`\n`、`\u{1F600}`），以及标记语言的字符实体（`&amp;`）。
    Escape,
    /// 数字字面量，以及样式表中的十六进制颜色。
    Number,
    /// 注释。
    Comment,
    /// 函数名：后面紧跟 `(` 的标识符。
    Function,
    /// 宏名。
    Macro,
    /// 装饰器、注解、属性，以及以 `#` 开头的预处理指令。
    Decorator,
    /// 配置文件中的键、样式表中的属性名。
    Property,
    /// 变量引用（`$name`、`%VAR%`），以及符号（Ruby、Elixir 的 `:name`）。
    Variable,
    /// 函数参数。
    Parameter,
    /// 常量、只读变量与枚举成员。
    Constant,
    /// 命名空间、模块与包名。
    Namespace,
    /// 运算符。
    Operator,
    /// 变量展开的起止符，如 Make 中的 `$(` 与 `)`。
    Interpolation,
    /// 标记语言的标签名、样式表选择器中的元素名。
    Tag,
    /// 标记语言的属性名、样式表选择器中的类名和 id。
    Attribute,
    /// 标题：Markdown 的标题行、TOML 的表头、INI 的节名。
    Heading,
    /// Markdown 的强调（`*a*`）、删除线（`~~a~~`）与高亮（`==a==`）。
    Emphasis,
    /// Markdown 的加粗（`**a**`）。
    Strong,
    /// Markdown 的链接文字与自动链接。
    Link,
    /// 差异文件中新增的行，以及日志中的信息级别。
    Inserted,
    /// 差异文件中删除的行，以及日志中的错误级别。
    Deleted,
    /// 日志中的警告级别。
    Warning,
    /// 表格（CSV、TSV）中分列的字符，颜色较淡（见 [`crate::columns`]）。
    Separator,
}

/// 行内需要着色的一段文本。
///
/// 范围用行内字符偏移表示，没有被任何 token 覆盖的部分按普通文本绘制。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Token {
    /// 起点（行内字符偏移，从 0 起，包含）。
    pub start: usize,
    /// 终点（行内字符偏移，从 0 起，不含）。
    pub end: usize,
    /// 着色使用的类别。
    pub kind: TokenKind,
}

/// 类型命名角色要求首字符大写，且至少含一个小写字符。
pub(crate) fn capitalized(word: &str) -> bool {
    word.chars().next().is_some_and(char::is_uppercase) && word.chars().any(char::is_lowercase)
}
