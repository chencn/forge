//! 没有选中文字时发到终端的一条语句，以及 Python 代码发给交互式解释器的写法。

use std::ops::Range;

use winc_pty::input;
use winc_pty::protocol::Modes;

/// 接在同一缩进的块后面、属于同一条语句的子句。
const CONTINUATIONS: [&str; 5] = ["else", "elif", "except", "finally", "case"];

/// 第 `line` 行起的一条语句占的行（从 0 起），`text` 返回各行（不含换行符），超出末尾时为
/// `None`。
///
/// 括号没有闭合时延续到闭合为止；`indented` 为真（Python 这类按缩进分块的语言）时还包括缩进
/// 更深的后续行、同一缩进的 `else`、`except` 这类子句，以及装饰器下面的定义。块中间的空行
/// 算在块里，块末尾的空行不算。
pub(super) fn statement(
    text: impl Fn(usize) -> Option<String>,
    line: usize,
    indented: bool,
) -> Range<usize> {
    let Some(first) = text(line) else {
        return line..line;
    };
    let base = indent(&first);
    let mut depth = brackets(&first, 0, indented);
    let mut decorated = indented && first.trim_start().starts_with('@');
    let mut end = line + 1;
    let mut at = end;
    while let Some(next) = text(at) {
        at += 1;
        if next.trim().is_empty() {
            continue;
        }
        let word = next.trim_start();
        let belongs = depth > 0
            || decorated
            || (indented && (indent(&next) > base || (indent(&next) == base && continues(word))));
        if !belongs {
            break;
        }
        decorated = indented && decorated && word.starts_with('@');
        depth = brackets(&next, depth, indented);
        end = at;
    }
    line..end
}

/// 第 `from` 行及之后的第一个非空行；都是空行时为 `None`。
pub(super) fn next_code_line(text: impl Fn(usize) -> Option<String>, from: usize) -> Option<usize> {
    (from..)
        .map_while(|n| text(n).map(|line| (n, line)))
        .find(|(_, line)| !line.trim().is_empty())
        .map(|(n, _)| n)
}

/// 发给 Python 交互式解释器的输入字节，分为立即写入与延后写入两段。
pub(super) struct PythonInput {
    /// 立即写入的代码字节。
    pub now: Vec<u8>,
    /// 延后单独写入的回车字节。Python 3.14 交互式解释器会将与粘贴结束序列紧邻到达的回车当作
    /// 粘贴内容中的换行，使代码停在输入行不执行。
    pub later: Vec<u8>,
}

/// 生成将 Python 代码 `code` 发给交互式解释器执行的字节序列。
///
/// 解释器开启括号粘贴（Python 3.13 起）时整段粘贴，多行或复合语句再补一个回车结束输入，回车
/// 放入 [`PythonInput::later`]；未开启时逐行写入：去除会提前结束缩进块的空行，并在缩进块结束处
/// 与末尾补空行。
pub(super) fn python_bytes(code: &str, modes: Modes) -> PythonInput {
    let lines: Vec<&str> = code.lines().filter(|l| !l.trim().is_empty()).collect();
    let compound = lines.len() > 1 || lines.first().is_some_and(|l| l.trim_end().ends_with(':'));
    let mut bytes = Vec::new();
    if modes.has(Modes::BRACKETED_PASTE) {
        input::paste(&lines.join("\n"), modes, &mut bytes);
        let later = if compound {
            b"\r\r".to_vec()
        } else {
            b"\r".to_vec()
        };
        return PythonInput { now: bytes, later };
    }
    for (i, line) in lines.iter().enumerate() {
        let word = line.trim_start();
        let closes = i > 0 && indent(line) == 0 && indent(lines[i - 1]) > 0 && !continues(word);
        if closes {
            bytes.push(b'\r');
        }
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\r');
    }
    if compound
        && lines
            .last()
            .is_some_and(|l| indent(l) > 0 || l.trim_end().ends_with(':'))
    {
        bytes.push(b'\r');
    }
    PythonInput {
        now: bytes,
        later: Vec::new(),
    }
}

/// 行首空白的宽度（Tab 算一列，同一文件里的缩进只用来比较深浅）。
fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// 读过 `line` 之后未闭合的括号层数，从 `depth` 层起算；字符串里的括号不算，`hash` 为真时
/// `#` 之后是注释。
fn brackets(line: &str, mut depth: usize, hash: bool) -> usize {
    let mut quote = None;
    let mut escaped = false;
    for c in line.chars() {
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' | '`' => quote = Some(c),
                '#' if hash => break,
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                _ => {}
            },
        }
    }
    depth
}

/// 去掉缩进的一行 `word` 是否以续接子句（`else`、`except` 等）开头。
fn continues(word: &str) -> bool {
    CONTINUATIONS.iter().any(|k| {
        word.strip_prefix(k)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    })
}
