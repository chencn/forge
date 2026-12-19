//! 跳转的位置：「转到行」、快速打开、命令行和链接中写在路径后面的行号、列号与范围。
//!
//! 位置写作 `行[:列]`，列也可以用 `,` 隔开；范围在后面接 `-结束行[:结束列]`，起点带列号而终点只
//! 有一个数时是同一行内的结束列（`10:5-12` 选中第 10 行第 5 至 12 列）。路径后面的位置写作
//! `路径:位置`、`路径#L行[C列][-L行[C列]]`（代码托管网站的行号锚点）、`路径(行[,列])`（`tsc`、
//! `msbuild` 的输出）或 `路径:line 行`（.NET 调用栈）。行号、列号均从 1 起。

use winc_core::Lines;

/// 跳转的目标：起点，以及可选的范围终点。
///
/// 行号、列号从 1 起，与界面显示和编译器输出一致；列号按字符计。超出文本的行号、列号在
/// [`TargetPos::resolve`] 中取到末尾。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetPos {
    /// 起始行号；负数从文本末尾倒数，`-1` 为最后一行；不为 0。
    pub line: i64,
    /// 起始列号。
    pub col: Option<usize>,
    /// 范围终点：（行号，列号）；没有列号时选到该行末尾。负数行号不带范围。
    pub end: Option<(usize, Option<usize>)>,
}

impl TargetPos {
    /// 创建只有行号的目标。
    pub const fn line(line: i64) -> Self {
        Self {
            line,
            col: None,
            end: None,
        }
    }

    /// 创建一个点：第 `line` 行第 `col` 列。
    pub const fn point(line: i64, col: Option<usize>) -> Self {
        Self {
            line,
            col,
            end: None,
        }
    }

    /// 返回从 0 起的起始（行号，列号）；行号为负数时为 `None`。
    pub fn start_0(&self) -> Option<(usize, Option<usize>)> {
        let line = usize::try_from(self.line).ok()?.checked_sub(1)?;
        Some((line, self.col.map(|col| col.saturating_sub(1))))
    }

    /// 返回目标在 `text` 中的字符范围（起点，终点）；没有范围时两者相同。
    ///
    /// 行号超过末行时取末行，列号超过行长时取行末；终点在起点之前时与起点相同。
    pub fn resolve(&self, text: &(impl Lines + ?Sized)) -> (usize, usize) {
        let last = text.line_count().saturating_sub(1);
        let line = match usize::try_from(self.line) {
            Ok(line) => line.saturating_sub(1).min(last),
            Err(_) => last.saturating_sub(self.line.unsigned_abs().saturating_sub(1) as usize),
        };
        let at = |line: usize, col: Option<usize>| {
            let len = text.line_len(line);
            let col = col.map_or(0, |col| col.saturating_sub(1).min(len));
            text.line_start(line) + col
        };
        let start = at(line, self.col);
        let end = match self.end {
            None => start,
            Some((end_line, col)) => {
                let end_line = end_line.saturating_sub(1).min(last);
                let col = col.or(Some(text.line_len(end_line) + 1));
                at(end_line, col).max(start)
            }
        };
        (start, end)
    }

    /// 返回写在路径后面的位置文字：没有范围时为 `:行[:列]`，有范围时为行号锚点
    /// `#L行[C列]-L行[C列]`，锚点的终点不会被读成同一行内的结束列。
    pub fn suffix(&self) -> String {
        let Some((end_line, end_col)) = self.end else {
            return match self.col {
                Some(col) => format!(":{}:{col}", self.line),
                None => format!(":{}", self.line),
            };
        };
        let point = |line: i64, col: Option<usize>| match col {
            Some(col) => format!("L{line}C{col}"),
            None => format!("L{line}"),
        };
        let end = point(end_line as i64, end_col);
        format!("#{}-{end}", point(self.line, self.col))
    }
}

/// 解析「转到行」的输入：`行[:列]`、范围或负数行号，开头可以有一个 `:`。
///
/// 末尾输入到一半的分隔符（`10:`、`10-`、`10:5-12:`）按已写完的部分解析，输入时位置不会跳回。
pub fn parse_position(input: &str) -> Option<TargetPos> {
    let text = input.trim();
    let text = text.strip_prefix(':').unwrap_or(text);
    let text = text.trim_end_matches([':', ',', '-', ' ']);
    if let Some(rest) = text.strip_prefix('-') {
        let (line, col) = point(rest)?;
        return Some(TargetPos::point(-(line as i64), col));
    }
    range(text)
}

/// 解析行号锚点（`#` 之后的部分）：`L10`、`L10-L20`、`L10C5`、`L10C5-L20C10`，以及不带 `L` 的
/// `10`、`10-20`。
pub fn parse_anchor(fragment: &str) -> Option<TargetPos> {
    let point = |text: &str| -> Option<(usize, Option<usize>)> {
        let text = text.strip_prefix(['L', 'l']).unwrap_or(text);
        match text.split_once(['C', 'c']) {
            Some((line, col)) => Some((number(line)?, Some(number(col)?))),
            None => Some((number(text)?, None)),
        }
    };
    let (start, end) = match fragment.split_once('-') {
        Some((start, end)) => (start, Some(end)),
        None => (fragment, None),
    };
    let (line, col) = point(start)?;
    let end = match end {
        Some(end) => Some(point(end)?),
        None => None,
    };
    Some(TargetPos {
        line: line as i64,
        col,
        end,
    })
}

/// 拆出 `text` 末尾的位置，返回（路径，位置）；没有可以识别的位置时返回（`text`，`None`）。
///
/// 只在前面的路径非空时拆分；Windows 盘符的冒号（`C:\a.rs:3`）不当作位置的开头。
pub fn split_position(text: &str) -> (&str, Option<TargetPos>) {
    match suffix(text) {
        Some((path, pos)) => (path, Some(pos)),
        None => (text, None),
    }
}

/// 拆出快速打开中正在输入的查询末尾的位置，返回（路径，位置）。
///
/// 在 [`split_position`] 之外，容忍输入到一半的后缀：`a.rs:`、`a.rs:10-`、`a.rs#L`、`a.rs(10,`
/// 拆出路径，位置取已写完的部分；路径两端的引号去掉。
pub fn split_typed(query: &str) -> (&str, Option<TargetPos>) {
    let text = query.trim();
    if let Some((path, pos)) = suffix(text) {
        return (unquote(path), Some(pos));
    }
    // `a.rs#L10-`、`a.rs#L`：`#` 之后是锚点的开头时，按写完的部分解析。`C#`、`notes#c` 中的
    // `#` 属于名称，整段作为查询。
    if let Some((path, anchor)) = text.rsplit_once('#')
        && anchor_prefix(path, anchor)
    {
        let anchor = anchor.trim_end_matches(|c: char| !c.is_ascii_digit());
        return (unquote(path), parse_anchor(anchor));
    }
    // `a.rs(10,`：括号还没有闭合。
    if let Some((path, inner)) = text.rsplit_once('(')
        && inner
            .chars()
            .all(|c| c.is_ascii_digit() || ", ".contains(c))
    {
        return (
            unquote(path),
            point(inner.trim_end_matches([',', ' '])).map(at),
        );
    }
    let trimmed = text.trim_end_matches([':', ',', '-']);
    if trimmed.len() < text.len() {
        return match suffix(trimmed) {
            Some((path, pos)) => (unquote(path), Some(pos)),
            None => (unquote(trimmed), None),
        };
    }
    (unquote(text), None)
}

/// `anchor` 是否为输入到一半的行号锚点（见 [`parse_anchor`]），`path` 为 `#` 之前的部分。
///
/// `#` 之后为空时，只在 `path` 的文件名带扩展名时算作锚点的开头，`C#`、`F#` 仍是名称。
fn anchor_prefix(path: &str, anchor: &str) -> bool {
    // 返回（是否为一个位置的开头，是否已是完整的位置）。
    let point = |text: &str| {
        let text = text.strip_prefix(['L', 'l']).unwrap_or(text);
        let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
        match text.split_once(['C', 'c']) {
            Some((line, col)) => {
                let prefix = !line.is_empty() && digits(line) && digits(col);
                (prefix, prefix && !col.is_empty())
            }
            None => (digits(text), digits(text) && !text.is_empty()),
        }
    };
    match anchor.split_once('-') {
        Some((start, end)) => point(start).1 && point(end).0 && !end.contains('-'),
        None if anchor.is_empty() => {
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            name.rsplit_once('.')
                .is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
        }
        None => point(anchor).0,
    }
}

/// 去掉 `git diff` 路径开头的 `a/`、`b/`；没有这样的前缀或去掉后为空时返回 `None`。
pub fn strip_diff_prefix(path: &str) -> Option<&str> {
    let rest = ["a/", "b/", "a\\", "b\\"]
        .into_iter()
        .find_map(|prefix| path.strip_prefix(prefix))?;
    (!rest.is_empty()).then_some(rest)
}

/// 拆出 `text` 末尾完整的位置；路径为空、只有盘符或位置无法识别时返回 `None`。
fn suffix(text: &str) -> Option<(&str, TargetPos)> {
    let path_ok = |path: &str| {
        let path = path.trim_end();
        !path.is_empty() && !(path.len() == 1 && path.as_bytes()[0].is_ascii_alphabetic())
    };
    if let Some(inner) = text.strip_suffix(')')
        && let Some((path, inner)) = inner.rsplit_once('(')
        && path_ok(path)
    {
        return Some((path.trim_end(), at(point(inner)?)));
    }
    if let Some((path, anchor)) = text.rsplit_once('#')
        && path_ok(path)
        && let Some(pos) = parse_anchor(anchor)
    {
        return Some((path, pos));
    }
    let lower = text.to_ascii_lowercase();
    if let Some(i) = lower.rfind(":line ")
        && path_ok(&text[..i])
        && let Some(line) = number(text[i + ":line ".len()..].trim())
    {
        return Some((&text[..i], TargetPos::line(line as i64)));
    }
    // 位置本身可能含冒号（`10:5-12:8`）：取最靠左的、之后能解析为位置的冒号。最多看末尾 4 个冒号，
    // 位置最多含 3 个，再加上分隔路径的一个。
    let colons: Vec<usize> = text.rmatch_indices(':').map(|(i, _)| i).take(4).collect();
    colons
        .into_iter()
        .rev()
        .find_map(|i| Some((&text[..i], range(&text[i + 1..])?)).filter(|(p, _)| path_ok(p)))
}

/// 解析 `行[:列][-结束行[:结束列]]`，行号为正数。
fn range(text: &str) -> Option<TargetPos> {
    let (start, end) = match text.split_once('-') {
        Some((start, end)) => (start, Some(end)),
        None => (text, None),
    };
    let (line, col) = point(start)?;
    let end = match end {
        Some(end) => match point(end)? {
            // 起点带列号、终点只有一个数时，是同一行内的结束列。
            (end, None) if col.is_some() => Some((line, Some(end))),
            end => Some(end),
        },
        None => None,
    };
    Some(TargetPos {
        line: line as i64,
        col,
        end,
    })
}

/// 解析 `行[:列]` 或 `行,列`（逗号后可以有空格）。
fn point(text: &str) -> Option<(usize, Option<usize>)> {
    match text.split_once([':', ',']) {
        Some((line, col)) => Some((number(line.trim())?, Some(number(col.trim())?))),
        None => Some((number(text.trim())?, None)),
    }
}

/// 把（行号，列号）换成只有起点的目标。
fn at((line, col): (usize, Option<usize>)) -> TargetPos {
    TargetPos::point(line as i64, col)
}

/// 解析从 1 起的行号或列号：只含数字，不超过 9 位（行号在 `i64` 与 `usize` 中都能表示）。
pub fn number(text: &str) -> Option<usize> {
    let digits = !text.is_empty() && text.len() <= 9 && text.bytes().all(|b| b.is_ascii_digit());
    digits
        .then(|| text.parse().ok())
        .flatten()
        .filter(|&n| n > 0)
}

/// 去掉粘贴的路径两端成对的引号。
fn unquote(path: &str) -> &str {
    let path = path.trim();
    ['"', '\'', '`']
        .into_iter()
        .find_map(|q| path.strip_prefix(q)?.strip_suffix(q))
        .unwrap_or(path)
}

#[cfg(test)]
mod tests;
