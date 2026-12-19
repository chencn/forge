//! LaTeX 源代码的专注模式：找出光标所在的段落、列表项或表格的一行。

use winc_editor::PreviewKind;

use crate::app::App;
use crate::app::preview::{PARAGRAPH_LOOK, line_text};

/// 自成一段的命令：环境的首尾、标签、插图、表格的横线、间距和分页、导言区的命令。
const LINE_COMMANDS: &[&str] = &[
    "begin",
    "end",
    "label",
    "centering",
    "raggedright",
    "raggedleft",
    "includegraphics",
    "toprule",
    "midrule",
    "bottomrule",
    "hline",
    "cline",
    "cmidrule",
    "vspace",
    "hspace",
    "smallskip",
    "medskip",
    "bigskip",
    "newpage",
    "clearpage",
    "pagebreak",
    "maketitle",
    "tableofcontents",
    "documentclass",
    "usepackage",
    "input",
    "include",
    "bibliography",
    "bibliographystyle",
];

/// 开始新一段的命令，下面没有分段的行算作它的续行：列表项、文献条目、章节和图表的标题、
/// 文档的标题和作者。
const BLOCK_COMMANDS: &[&str] = &[
    "item",
    "bibitem",
    "part",
    "chapter",
    "section",
    "subsection",
    "subsubsection",
    "paragraph",
    "subparagraph",
    "caption",
    "title",
    "author",
];

impl App {
    /// 是否淡化光标所在段落以外的文字（专注模式，`latex.focusMode`）。
    pub(crate) fn latex_focus(&self) -> bool {
        self.config.latex_focus == Some(true) && self.writes_source(PreviewKind::Latex)
    }
}

/// 光标 `at`（字符位置）所在的一段：首行和末行，各方向最多看 [`PARAGRAPH_LOOK`] 行。
///
/// 正文以空行分段；注释和 [`LINE_COMMANDS`] 开头的行自成一段，[`BLOCK_COMMANDS`] 开头的行
/// 开始新的一段；以换行命令 `\\` 结尾的行（表格、多行公式的一行）结束所在的一段。
pub(crate) fn paragraph_lines(rope: &ropey::Rope, at: usize) -> (usize, usize) {
    let line = rope.char_to_line(at.min(rope.len_chars()));
    let text = line_text(rope, line);
    if text.trim().is_empty() || stands_alone(&text) {
        return (line, line);
    }
    let mut first = line;
    if !starts_block(&text) {
        while first > line.saturating_sub(PARAGRAPH_LOOK) {
            let above = line_text(rope, first - 1);
            if above.trim().is_empty() || stands_alone(&above) || ends_row(&above) {
                break;
            }
            first -= 1;
            if starts_block(&above) {
                break;
            }
        }
    }
    let mut last = line;
    if !ends_row(&text) {
        let end = (rope.len_lines() - 1).min(line + PARAGRAPH_LOOK);
        while last < end {
            let below = line_text(rope, last + 1);
            if below.trim().is_empty() || stands_alone(&below) || starts_block(&below) {
                break;
            }
            last += 1;
            if ends_row(&below) {
                break;
            }
        }
    }
    (first, last)
}

/// 行首命令的名字（不含反斜杠）；行首不是命令时为 `None`。
fn command(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix('\\')?;
    let end = rest
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

/// 是否为自成一段的行：注释，或以 [`LINE_COMMANDS`] 开头。
fn stands_alone(line: &str) -> bool {
    line.trim_start().starts_with('%') || command(line).is_some_and(|c| LINE_COMMANDS.contains(&c))
}

/// 是否以 [`BLOCK_COMMANDS`] 开头。
fn starts_block(line: &str) -> bool {
    command(line).is_some_and(|c| BLOCK_COMMANDS.contains(&c))
}

/// 去掉注释后是否以换行命令 `\\` 结尾，命令后可以有 `*` 和 `[间距]`。
fn ends_row(line: &str) -> bool {
    // 未转义的 `%` 开始注释：反斜杠之后的一个字符不算。
    let mut code = line;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '%' => {
                code = &line[..i];
                break;
            }
            _ => {}
        }
    }
    let mut code = code.trim_end();
    if let Some(open) = code
        .strip_suffix(']')
        .and_then(|c| c.rfind('[').map(|i| &c[..i]))
    {
        code = open.trim_end();
    }
    code = code.strip_suffix('*').unwrap_or(code).trim_end();
    // 末尾的反斜杠两两组成换行命令，奇数个时不是换行。
    let slashes = code.len() - code.trim_end_matches('\\').len();
    slashes >= 2 && slashes.is_multiple_of(2)
}
