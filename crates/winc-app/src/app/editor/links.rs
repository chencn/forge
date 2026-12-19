//! 源代码中的链接：`⌘` 单击（其他平台为 `Ctrl` 单击）、右键菜单和命令打开光标处的网址、
//! Markdown 链接、维基链接，或引号中指向现有文件的路径；按住修饰键时鼠标下的链接加下划线，
//! 代码中可以转到定义的名字同样加下划线。

use super::*;
use crate::app::preview::markdown::local_target;
use winc_editor::links::{Link, Target as LinkTarget, link_at, quoted_at};
use winc_i18n::t;
use winc_preview::markdown::syntax::WIKI;
use winc_syntax::TokenKind;

/// 查找链接时一行最多读取的字符数；更长的行不查找。
///
/// 取自调参：远长于常见的网址和 Markdown 行，限制鼠标每次移动时读取的文字。
const LINE_MAX: usize = 4096;

/// 没有可转到定义的名字的语言：纯文本、文档、数据和配置格式。接入语言服务器时不受此限。
const NAMELESS: &[&str] = &[
    "apache",
    "asciidoc",
    "caddy",
    "codeowners",
    "csv",
    "diff",
    "dotenv",
    "gitattributes",
    "http",
    "ignore",
    "ini",
    "json",
    "kdl",
    "latex",
    "log",
    "markdown",
    "mdx",
    "mermaid",
    "nginx",
    "properties",
    "restructuredtext",
    "svg",
    "text",
    "toml",
    "tsv",
    "typst",
    "xml",
    "yaml",
];

/// 判断标记文档中的一行是否属于内嵌代码时，高亮状态未缓存的情况下最多推算的行数。
const EMBED_SCAN: usize = 2000;

/// 源代码中的一处链接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextLink {
    /// 所在的文档及其版本号；文档修改后位置不再有效。
    pub doc: DocumentId,
    pub revision: u64,
    /// 链接的起止位置（字符偏移）。
    pub from: usize,
    pub to: usize,
    /// 地址，写法同预览中链接的地址：维基链接以 [`WIKI`] 开头；为 `None` 时是名字，单击转到
    /// 定义。
    pub url: Option<String>,
}

impl App {
    /// 打开链接的修饰键是否按下：macOS 上是 `⌘`，其他平台是 `Ctrl`。
    pub(in crate::app) fn link_modifier(&self) -> bool {
        if cfg!(target_os = "macos") {
            self.pointer.modifiers.super_key()
        } else {
            self.pointer.modifiers.control_key()
        }
    }

    /// 返回当前文档中位置 `pos` 处的链接；Markdown 链接和维基链接只在 Markdown 文件中查找。
    pub(in crate::app) fn text_link_at(&self, pos: usize) -> Option<TextLink> {
        let doc = self.editor.active().filter(|doc| doc.shows_text())?;
        let text = doc.text();
        let (line, col) = text.pos_to_line_col(pos);
        let len = text.line_len(line);
        if len > LINE_MAX {
            return None;
        }
        let start = pos - col;
        let content = doc.text_range(start, start + len)?;
        let markdown = doc.highlighter.language().id == "markdown";
        let link = link_at(&content, col, markdown)
            .or_else(|| self.quoted_file_at(doc.path.as_deref()?, &content, col))?;
        let url = match link.target {
            LinkTarget::Address(address) => address,
            LinkTarget::Wiki(name) => format!("{WIKI}{name}"),
        };
        Some(TextLink {
            doc: doc.id,
            revision: doc.revision,
            from: start + link.cols.start,
            to: start + link.cols.end,
            url: Some(url),
        })
    }

    /// 返回文档 `from` 中一行 `line` 第 `col` 列处引号内指向现有文件的路径，相对路径按文档
    /// 所在目录解析。远端只认文件树和已打开的文档中已知的文件。
    fn quoted_file_at(&self, from: &Path, line: &str, col: usize) -> Option<Link> {
        let link = quoted_at(line, col)?;
        let LinkTarget::Address(address) = &link.target else {
            return None;
        };
        let path = local_target(from, address)?;
        let exists = if winc_backend::is_remote(&path) {
            self.known_folder(&path) == Some(false)
        } else {
            winc_backend::fs::is_file(&path)
        };
        exists.then_some(link)
    }

    /// 返回代码中位置 `pos` 处可以转到定义的名字；关键字、注释、字符串和数字中的不算。
    ///
    /// 未接入语言服务器时，标记语言只在内嵌的脚本和样式中查找，标签和正文不算。
    fn definition_name_at(&self, pos: usize) -> Option<TextLink> {
        let doc = self.editor.active().filter(|doc| doc.shows_text())?;
        let language = doc.highlighter.language();
        let text = doc.text();
        if !doc.lsp_attached() {
            if NAMELESS.contains(&language.id) {
                return None;
            }
            let caret = Selection::new(pos, pos);
            let code = || (doc.highlighter).comment_scope(text, caret, EMBED_SCAN).1;
            if language.tag_indent && code().id == language.id {
                return None;
            }
        }
        let (line, col) = text.pos_to_line_col(pos);
        let len = text.line_len(line);
        if len > LINE_MAX {
            return None;
        }
        let start = pos - col;
        let chars: Vec<char> = doc.text_range(start, start + len)?.chars().collect();
        let range = language.name_range(&chars, col)?;
        let mut tokens = Vec::new();
        if !doc.highlighter.known_code_tokens(line, &mut tokens) {
            return None;
        }
        let kind = tokens
            .iter()
            .find(|t| (t.start..t.end).contains(&range.start));
        if kind.is_some_and(|t| {
            matches!(
                t.kind,
                TokenKind::Keyword
                    | TokenKind::Comment
                    | TokenKind::String
                    | TokenKind::Escape
                    | TokenKind::Number
            )
        }) {
            return None;
        }
        Some(TextLink {
            doc: doc.id,
            revision: doc.revision,
            from: start + range.start,
            to: start + range.end,
            url: None,
        })
    }

    /// 返回光标处的链接。
    pub(in crate::app) fn link_at_caret(&self) -> Option<TextLink> {
        let caret = self.editor.active()?.selection.head;
        self.text_link_at(caret)
    }

    /// 打开光标处的链接，返回光标是否在链接上。
    pub(in crate::app) fn open_link_at_caret(&mut self) -> bool {
        let Some(url) = self.link_at_caret().and_then(|link| link.url) else {
            return false;
        };
        self.open_link(&url);
        true
    }

    /// 打开光标处的链接；光标不在链接上时提示。
    pub(in crate::app) fn open_caret_link(&mut self) {
        if !self.open_link_at_caret() {
            self.flash(t!("editor-no-link"));
        }
    }

    /// 记下按住修饰键时鼠标下的链接或名字，供绘制下划线和切换指针；鼠标移动、修饰键变化时
    /// 调用，按住修饰键期间每绘制完一帧也调用（滚动、输入会改变鼠标下的文字）。
    pub(in crate::app) fn update_text_link(&mut self) {
        let link = (self.link_modifier())
            .then(|| self.in_hovered_pane(|app| app.link_under_mouse()))
            .flatten();
        if self.pointer.link != link {
            self.pointer.link = link;
            self.update_cursor_icon();
            self.request_redraw();
        }
    }

    /// 返回搜索结果标签页中位置 `pos` 所在可跳转行的整行范围，供按住修饰键时加下划线和切换指针。
    fn result_link_at(&self, pos: usize) -> Option<TextLink> {
        let doc = self.editor.active().filter(|doc| doc.shows_text())?;
        let links = self
            .panels
            .global
            .result_editors
            .get(&doc.id)
            .filter(|links| links.revision == doc.revision)?;
        let text = doc.text();
        let (line, _) = text.pos_to_line_col(pos);
        links.lines.get(line)?.as_ref()?;
        let from = text.line_start(line);
        let to = if line + 1 < text.line_count() {
            text.line_start(line + 1).saturating_sub(1)
        } else {
            text.end_pos()
        };
        Some(TextLink {
            doc: doc.id,
            revision: doc.revision,
            from,
            to,
            url: None,
        })
    }

    /// 返回前台窗格中鼠标指着的链接或名字；鼠标在行尾之后的空白处时没有。
    fn link_under_mouse(&self) -> Option<TextLink> {
        let (x, y) = self.pointer.mouse;
        if !self.over_editor_text() {
            return None;
        }
        let pos = self.pos_under(x, y)?;
        (self.result_link_at(pos))
            .or_else(|| self.text_link_at(pos))
            .or_else(|| self.definition_name_at(pos))
            .filter(|link| (link.from..link.to).contains(&pos))
    }

    /// 在源代码中跳到锚点 `anchor` 对应的标题行，返回是否找到；锚点的算法同预览。
    pub(in crate::app) fn go_to_heading(&mut self, anchor: &str) -> bool {
        let Some(text) = self
            .editor
            .active()
            .and_then(|doc| doc.text_range(0, usize::MAX))
        else {
            return false;
        };
        let wanted = crate::app::preview::markdown::percent_decode(anchor).to_lowercase();
        let keys = winc_preview::markdown::parse(&text).heading_keys();
        let Some(nth) = (keys.iter().flatten()).position(|key| *key == wanted) else {
            return false;
        };
        // 第 `nth` 个标题所在的行：1 到 6 个 `#` 加空白开头的行，或下一行全是 `=`、`-` 的行；
        // 代码块中的除外。
        let lines: Vec<&str> = text.lines().collect();
        let ruled = |line: &str| {
            let line = line.trim();
            !line.is_empty() && (line.bytes().all(|b| b == b'=') || line.bytes().all(|b| b == b'-'))
        };
        let mut fenced = false;
        let mut heading = |at: usize| {
            let line = lines[at].trim_start();
            if line.starts_with("```") || line.starts_with("~~~") {
                fenced = !fenced;
                return false;
            }
            let title = line.trim_start_matches('#');
            let level = line.len() - title.len();
            let atx = (1..=6).contains(&level) && !title.starts_with(|c: char| !c.is_whitespace());
            let underlined = level == 0
                && !line.is_empty()
                && !ruled(line)
                && lines.get(at + 1).is_some_and(|next| ruled(next));
            !fenced && (atx || underlined)
        };
        let Some(line) = (0..lines.len()).filter(|&at| heading(at)).nth(nth) else {
            return false;
        };
        self.go_to(line, 0, 0);
        true
    }
}
