//! 转到定义（`F12`、`⌘` 单击、右键菜单）和查找引用（`⇧F12`）。
//!
//! 文本查找作为语言服务器的回退：定义按常见的声明写法在文本中查找（见 `winc_editor::definition`），
//! 先查当前文件，没有再在后台搜索整个项目；查找引用是全字匹配、区分大小写的全局搜索。
//! 光标原本就在定义上时，转到定义改为列出该名字的用法：局部变量只在当前文件中找，
//! 其余在项目中全字搜索后，再在后台按词法分析剔除注释、字符串、
//! 无关语言和其他同名定义中的命中（见 `winc_editor::usages`）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use ropey::Rope;
use winc_core::movement;
use winc_editor::definition::{self, Finder, Kind};
use winc_editor::usages::{self, Filter};
use winc_editor::{FileResult, LARGE_FILE, MAX_SEARCH_THREADS, ProjectSearch, Query};
use winc_i18n::t;
use winc_syntax::{Language, Token};

use super::*;
use crate::app::lsp::LspSource;
use winc_layout::SidebarView;

/// 协议位置及其来源，打开目标文档后按约定的编码换算为字符偏移。
#[derive(Debug, Clone)]
pub struct ProtocolRange {
    /// 提供位置的服务器，保留到此结果被选用。
    pub(crate) source: Option<LspSource>,
    /// 服务器协商的位置编码。
    pub encoding: winc_lsp::PositionEncoding,
    /// 目标文档中的选区。
    pub range: winc_lsp::Range,
}

/// 一处定义的位置。
#[derive(Debug, Clone)]
pub struct Place {
    /// 文件路径。
    pub path: PathBuf,
    /// 相对于已打开目录的路径，在列表中显示。
    pub relative: String,
    /// 行号（从 0 起）。
    pub line: usize,
    /// 名字在该行的列（字符偏移，从 0 起）；为 `None` 时打开后按定义的写法在该行里找。
    pub col: Option<usize>,
    /// 由语言服务器提供的目标位置。
    pub protocol_range: Option<ProtocolRange>,
    /// 该行的内容（去掉行首空白）。
    pub preview: String,
    /// 名字在 `preview` 中出现的各个范围（字符偏移），浮窗中铺上底色；书签没有。
    ///
    /// 同一行有几处用法时合并成一项，这里记下合并后的范围。
    pub marks: Vec<std::ops::Range<usize>>,
}

/// 卡片中列出的内容种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacesKind {
    /// 多处定义。
    Definitions,
    /// 多处实现（语言服务器查找的接口、抽象方法等的实现）。
    Implementations,
    /// 多处父级类型或接口（语言服务器按类型层次结构查找的父类型）。
    Supertypes,
    /// 多处声明。
    Declarations,
    /// 多处类型定义。
    TypeDefinitions,
    /// 一个名字的多处用法（在定义上转到定义时）。
    Usages,
    /// 整个工作区的书签。
    Bookmarks,
    /// 近期跳转历史记录（类似 IDEA Recent Locations）。
    JumpHistory,
    /// 在文件中查找的各处匹配。
    Search,
}

impl PlacesKind {
    /// 返回放进辅助栏时标签页的名字。
    pub fn title(self) -> &'static str {
        match self {
            PlacesKind::Definitions => t!("editor-places-definitions"),
            PlacesKind::Implementations => t!("editor-places-implementations"),
            PlacesKind::Supertypes => t!("editor-places-supertypes"),
            PlacesKind::Declarations => t!("editor-places-declarations"),
            PlacesKind::TypeDefinitions => t!("editor-places-type-definitions"),
            PlacesKind::Usages => t!("editor-places-usages"),
            PlacesKind::Bookmarks => t!("editor-places-bookmarks"),
            PlacesKind::JumpHistory => t!("editor-places-jump-history"),
            PlacesKind::Search => t!("workspace-search-dock-tab"),
        }
    }

    /// 返回卡片右上角显示的数量文字，`n` 为条目数。
    pub fn count(self, n: usize) -> String {
        match self {
            PlacesKind::Definitions => t!("editor-places-definitions-count", count = n),
            PlacesKind::Implementations => t!("editor-places-implementations-count", count = n),
            PlacesKind::Supertypes => t!("editor-places-supertypes-count", count = n),
            PlacesKind::Declarations => t!("editor-places-declarations-count", count = n),
            PlacesKind::TypeDefinitions => t!("editor-places-type-definitions-count", count = n),
            PlacesKind::Usages => t!("editor-places-usages-count", count = n),
            PlacesKind::Bookmarks => t!("editor-places-bookmarks-count", count = n),
            PlacesKind::JumpHistory => t!("editor-places-jump-history-count", count = n),
            PlacesKind::Search => t!("editor-places-search-count", count = n),
        }
    }
}

/// 在位置浮窗中列出的多处位置（多处定义、用法或书签）。
#[derive(Debug, Clone)]
pub struct Places {
    /// 列出的内容种类。
    pub kind: PlacesKind,
    /// 被查找的名字；书签时为空串。
    pub name: String,
    /// 列出的各处位置。
    pub items: Vec<Place>,
    /// 发起查找的文件相对于已打开目录的路径，显示在标题行。
    pub origin: String,
    /// 浮窗挂在当前文档的哪个位置（字符偏移）：光标所在名字的开头，浮窗出现在这一行的下方
    /// （放不下时在上方），与它左对齐。
    pub anchor: usize,
    /// 选中条目后是否在旁边窗格打开。
    pub beside: bool,
}

impl Places {
    /// 返回在文件中查找列出的各处匹配，`query` 是查询的文字。
    pub fn search(query: String, items: Vec<Place>) -> Places {
        Places {
            kind: PlacesKind::Search,
            name: query,
            items,
            origin: String::new(),
            anchor: 0,
            beside: false,
        }
    }

    /// 返回还没有条目的书签列表，由调用方按工作区的书签填入。
    pub fn bookmarks() -> Places {
        Places {
            kind: PlacesKind::Bookmarks,
            ..Places::search(String::new(), Vec::new())
        }
    }

    /// 换成条目 `items`，其余（种类、名字、来源）不变。
    pub fn set_items(&mut self, items: Vec<Place>) {
        self.items = items;
    }
}

/// 在依赖目录里找定义时，超过该时长还没找完才提示正在查找，与其他「正在读取」的提示相同。
const DEPENDENCY_HINT_DELAY: Duration = Duration::from_millis(300);

/// 正在后台搜索整个项目的定义或用法。
///
/// 分两个阶段：先全字或按定义写法搜索整个项目，再在后台线程中逐个文件做词法分析，剔除不算数的
/// 命中（`filtering`）。
pub struct DefinitionSearch {
    /// 后台的项目搜索。
    engine: ProjectSearch,
    /// 被查找的名字。
    name: String,
    /// 判断命中是否算数（注释、字符串、无关语言、其他同名定义）。
    filter: Arc<Filter>,
    /// 第二阶段：后台线程剔除不算数的命中后送回的结果；为 `None` 时还在第一阶段。
    filtering: Option<mpsc::Receiver<Vec<FileResult>>>,
    /// 发起查找的文件。
    ///
    /// 该文件已查过，结果中排除；与该文件同一目录的结果排在前面。
    from: PathBuf,
    /// 当前文件中的定义是否只有光标所在的这一处。
    at_caret: bool,
    /// 找的是用法而不是定义时，光标所在的那一行（行号从 0 起）：定义本身在这一行，结果中排除。
    usages_of: Option<usize>,
    /// 成员访问的接收者类型名和当前文件中的同名定义；
    /// 不是成员访问或接收者的类型定义在当前文件中时为 `None`。
    ///
    /// 结果中有以该类型命名的文件时只取这些文件，否则一并列出当前文件中的定义。
    receiver: Option<(String, Option<Place>)>,
    /// 搜索的根目录和条件（由 `start_place_search` 填入）；在项目里找不到定义时用它们再到依赖
    /// 目录里找一遍。
    scope: Option<(PathBuf, Query)>,
    /// 找到定义后是否在旁边窗格打开。
    beside: bool,
    /// 是否已经在依赖目录里找过（见 [`App::search_dependencies`]）。
    in_dependencies: bool,
    /// 在依赖目录里找到这一刻还没找完时，提示正在查找；提示过以后为 `None`。
    hint_due: Option<Instant>,
    /// 是否提示过正在依赖目录中查找：找完时收起这条提示。
    hinted: bool,
    /// 发起查找时的文档和光标位置（由 `start_place_search` 填入）。
    ///
    /// 搜索结束时用户已经换了标签或挪了光标，就不再弹浮窗、提示或跳转：
    /// 把结果放到其他位置只会打断用户。
    origin: Option<(DocumentId, usize)>,
}

impl App {
    /// 返回预览文字内的着色范围，按原文中的起点换算。
    pub(crate) fn place_highlight(&self, place: &Place) -> Vec<Token> {
        let mut tokens = Vec::new();
        let open = self.result_document(&place.path);
        let indent = match open {
            Some(doc)
                if place.line < doc.text().line_count()
                    && doc.known_highlight_tokens(place.line, &mut tokens) =>
            {
                crate::app::workspace::search_dialog::rows::indent(doc, place.line)
            }
            _ => match self.search_dialog.rows.tokens(&place.path, place.line) {
                Some(row) => {
                    tokens.clone_from(&row.tokens);
                    row.indent
                }
                None => {
                    let name = winc_editor::display_name(&place.path);
                    let language = self.editor.detect_language(&name);
                    return winc_syntax::highlight_block(language, &place.preview)
                        .into_iter()
                        .next()
                        .unwrap_or_default();
                }
            },
        };
        let offset = place
            .col
            .zip(place.marks.first())
            .map_or(indent as isize, |(col, mark)| {
                col as isize - mark.start as isize
            });
        let len = place.preview.chars().count();
        tokens.retain_mut(|token| {
            token.start = (token.start as isize - offset).clamp(0, len as isize) as usize;
            token.end = (token.end as isize - offset).clamp(0, len as isize) as usize;
            token.start < token.end
        });
        tokens
    }

    /// 返回光标所在名字的字符范围（有选区时为选区）；光标处没有名字时返回 `None`。
    ///
    /// 名字由当前文件的语言决定（见 [`Language::name_range`]）：CSS 的 `my-class`、PHP 的
    /// `$total`、Ruby 的 `valid?` 都是一个名字。
    pub(in crate::app) fn name_span(&self) -> Option<(usize, usize)> {
        let doc = self.editor.active()?;
        let selection = doc.selection;
        if !selection.is_empty() {
            return Some((selection.from(), selection.to()));
        }
        let text = doc.text();
        let (line, col) = text.pos_to_line_col(selection.head);
        let chars: Vec<char> = text.line_content(line).slice().chars().collect();
        let range = doc.highlighter.language().name_range(&chars, col)?;
        let start = text.line_start(line);
        Some((start + range.start, start + range.end))
    }

    /// 返回光标所在的名字（有选区时为选中的文字）。
    ///
    /// 不是当前语言中的名字时在名字上方提示并返回 `None`。
    fn name_at_caret(&mut self) -> Option<String> {
        let doc = self.editor.active()?;
        if !doc.shows_text() {
            return None;
        }
        let language = doc.highlighter.language();
        let word = self
            .name_span()
            .and_then(|(from, to)| doc.text_range(from, to))
            .unwrap_or_default();
        if language.is_name(&word) {
            Some(word)
        } else {
            self.hint_at_name(t!("editor-definition-no-name"));
            None
        }
    }

    /// 转到光标所在名字的定义（`F12`、`⌘` 单击）。
    ///
    /// 当前文件内有定义时，跳到离光标最近的一处：优先取光标之前（含同一行）最近的一处，光标之前没有
    /// 时取第一处；没有定义时在项目中后台搜索，只有一处就直接跳转，有多处则列出供选择。光标原本就在
    /// 定义上时改为列出用法：局部变量只在当前文件中找（见 [`Self::show_local_usages`]），其余在项目
    /// 中找（见 [`Self::show_usages`]）；重新赋值（之前已有同名的定义）时不算在定义上。
    ///
    /// 在差异中时按光标所在的一侧查找（见 [`App::navigate_in_diff`]）。
    pub(in crate::app) fn go_to_definition(&mut self) {
        if self.navigate_in_diff(false) {
            return;
        }
        if !self.lsp_navigate(false) {
            self.text_definition();
        }
    }

    /// 在旁边窗格转到光标所在名字的定义（`⌘⌥` / `Ctrl+Alt` 单击，或绑定快捷键）。
    ///
    /// 原窗格的光标、滚动与标签保持不变；已分栏时在下一个窗格打开，未分栏时向右拆分。
    pub(in crate::app) fn go_to_definition_beside(&mut self) {
        if !self.lsp_navigate_beside() {
            self.text_definition_beside();
        }
    }

    /// 按语言的声明写法查找定义。
    pub(in crate::app) fn text_definition(&mut self) {
        self.text_definition_in(false);
    }

    /// 按语言的声明写法查找定义并在旁边窗格打开。
    pub(in crate::app) fn text_definition_beside(&mut self) {
        self.text_definition_in(true);
    }

    /// 按语言的声明写法查找定义；`beside` 为真时在旁边窗格打开结果。
    fn text_definition_in(&mut self, beside: bool) {
        let Some(name) = self.name_at_caret() else {
            return;
        };
        let Some(doc) = self.editor.active() else {
            return;
        };
        let language = doc.highlighter.language();
        let ignore_case = Filter::ignores_case(&name, language);
        let (Some(local), Some(filter)) = (
            Finder::new(&name, true, ignore_case),
            Filter::new(&name, language),
        ) else {
            return;
        };
        let filter = filter.with_file_types(self.editor.file_associations());
        let doc_id = doc.id;
        let caret = doc.selection.head;
        let (caret_line, caret_col) = doc.text().pos_to_line_col(caret);
        let path = doc.path.clone();

        let here = doc
            .text()
            .rope()
            .map(|r| local.in_text(r, language))
            .unwrap_or_default();
        let len = name.chars().count();
        let at_caret =
            |line: usize, col: usize| line == caret_line && (col..=col + len).contains(&caret_col);
        let caret_definition = here.iter().find(|(line, d)| at_caret(*line, d.col));
        let reassigned = caret_definition.is_some_and(|(line, d)| {
            d.kind == Kind::Assignment && here.iter().any(|(earlier, _)| earlier < line)
        });
        if let Some(&(line, d)) = caret_definition
            && !reassigned
        {
            if d.is_local() {
                self.show_local_usages(filter, line);
                return;
            }
            if self.editor.root().is_some() {
                self.show_usages(name, line, filter);
                return;
            }
        }
        let elsewhere: Vec<(usize, usize)> = here
            .iter()
            .filter(|(line, d)| !at_caret(*line, d.col))
            .map(|(line, d)| (*line, d.col))
            .collect();
        let nearest = elsewhere
            .iter()
            .filter(|(line, _)| *line <= caret_line)
            .max_by_key(|(line, _)| *line)
            .or_else(|| elsewhere.first())
            .copied();
        let root = self.editor.root().map(Path::to_path_buf);
        // `service.name(…)`：接收者的类型定义在其他文件中时，
        // 当前文件中的同名方法不是目标，改为在项目中查找。
        let foreign = root.as_ref().and(doc.text().rope()).and_then(|text| {
            let type_name = definition::receiver_type(text, caret_line, caret_col, &name)?;
            let own = path
                .as_deref()
                .and_then(|p| definition::named_after(p, &type_name))
                == Some(true)
                || Finder::new(&type_name, false, false)
                    .is_some_and(|finder| !finder.in_text(text, language).is_empty());
            (!own).then_some((type_name, text))
        });
        let receiver = foreign.map(|(type_name, text)| {
            let file = path.clone().unwrap_or_default();
            let relative = self.relative_name();
            let local = nearest.map(|(at, col)| local_place(&file, &relative, text, at, col, len));
            (type_name, local)
        });
        if let Some((line, col)) = nearest
            && receiver.is_none()
        {
            if beside {
                let from_pane = self.editor.panes.focused;
                self.in_side_pane(|app| {
                    if let Some(index) = app.editor.adopt_tab(doc_id, from_pane) {
                        app.activate_tab(index);
                    }
                    app.jump_to(line, col, len);
                });
            } else {
                self.jump_to(line, col, len);
            }
            return;
        }

        let at_caret = !here.is_empty();
        let from = path.unwrap_or_default();
        self.search_definition((name, filter), from, at_caret, receiver, beside);
    }

    /// 在项目中查找名字 `name` 的定义，不看当前文件（差异中只读的一侧没有对应的文档）；
    /// `language` 决定声明的写法。
    pub(in crate::app) fn definition_by_name(&mut self, name: String, language: &'static Language) {
        let types = self.editor.file_associations();
        let Some(filter) = Filter::new(&name, language).map(|f| f.with_file_types(types)) else {
            return;
        };
        self.search_definition((name, filter), PathBuf::new(), false, None, false);
    }

    /// 在项目中后台查找名字 `name`（判断器 `filter`）的定义：`from` 是发起查找的
    /// 文件，`at_caret` 为该文件中是否有这个名字的定义，`receiver` 见
    /// [`DefinitionSearch::receiver`]。没有打开目录时提示没有定义。
    fn search_definition(
        &mut self,
        (name, filter): (String, Filter),
        from: PathBuf,
        at_caret: bool,
        receiver: Option<(String, Option<Place>)>,
        beside: bool,
    ) {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return self.no_definition(&name, at_caret);
        };
        let mut query = definition::query(&name, filter.ignore_case());
        query.include = filter.include_glob();
        let search = DefinitionSearch {
            engine: ProjectSearch::default(),
            name,
            filter: Arc::new(filter),
            filtering: None,
            from,
            at_caret,
            usages_of: None,
            receiver,
            origin: None,
            scope: None,
            beside,
            in_dependencies: false,
            hint_due: None,
            hinted: false,
        };
        self.start_place_search(search, &root, &query);
    }

    /// 列出局部变量 `filter` 的名字在所在函数中的用法；`line` 是定义所在的行，结果中排除。
    ///
    /// 局部变量只在所在的函数中可见：其他文件中、同一文件其他函数中的同名局部变量都与它无关。
    /// 函数按缩进划分的块确定（见 [`usages::function_scope`]），认不出所在函数时在整个文件中找。
    fn show_local_usages(&mut self, filter: Filter, line: usize) {
        let tab_width = self.editor.active_tab_width();
        let Some(blocks) = self.editor.active_mut().map(|d| d.fold_ranges(tab_width)) else {
            return;
        };
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(text) = doc.text().rope() else {
            return;
        };
        let language = doc.highlighter.language();
        let scope = usages::function_scope(text, language, &blocks, line);
        let found = filter.occurrences(text, scope);
        let keep = filter.usages(language, text, &found);
        let path = doc.path.clone().unwrap_or_default();
        let relative = self.relative_name();
        let name_len = filter.name_len();
        // 同一行的几处合并成一项，预览只取一次。
        let mut items: Vec<Place> = Vec::new();
        let kept = found.into_iter().zip(keep);
        for ((at, col), _) in kept.filter(|&((at, _), keep)| keep && at != line) {
            if let Some(last) = items.last_mut().filter(|last| last.line == at)
                && let (Some(first), Some(mark)) = (last.col, last.marks.first())
            {
                let start = mark.start + (col - first);
                last.marks.push(start..start + name_len);
            } else {
                items.push(local_place(&path, &relative, text, at, col, name_len));
            }
        }
        let name = filter.name();
        match items.len() {
            0 => self.hint_at_name(t!("editor-usages-not-found", name = name.as_str())),
            1 => self.open_place(&items[0], &name),
            _ => self.show_places(PlacesKind::Usages, name, items),
        }
        self.request_redraw();
    }

    /// 返回当前文档与项目搜索结果同样写法的相对路径；没有路径或没有打开目录时返回文档名。
    fn relative_name(&self) -> String {
        let Some(doc) = self.editor.active() else {
            return String::new();
        };
        match (doc.path.as_deref(), self.editor.workspace.as_ref()) {
            (Some(path), Some(workspace)) => workspace.labelled_path(path),
            _ => doc.name().into_owned(),
        }
    }

    /// 在项目中后台查找光标所在的名字 `name` 的用法（全字匹配、区分大小写），`line` 是光标所在
    /// 的行，即定义所在的行，结果中排除。
    ///
    /// 只有一处用法就直接跳转，有多处则列在卡片中（显示文件、行号和那一行的内容），没有则在
    /// 状态栏提示。
    fn show_usages(&mut self, name: String, line: usize, filter: Filter) {
        let (Some(root), Some(doc)) = (
            self.editor.root().map(Path::to_path_buf),
            self.editor.active(),
        ) else {
            return;
        };
        let query = Query {
            text: name.clone(),
            case_sensitive: !filter.ignore_case(),
            whole_word: true,
            include: filter.include_glob(),
            ..Query::default()
        };
        let search = DefinitionSearch {
            engine: ProjectSearch::default(),
            name,
            filter: Arc::new(filter),
            filtering: None,
            from: doc.path.clone().unwrap_or_default(),
            at_caret: true,
            usages_of: Some(line),
            receiver: None,
            origin: None,
            scope: None,
            beside: false,
            in_dependencies: false,
            hint_due: None,
            hinted: false,
        };
        self.start_place_search(search, &root, &query);
    }

    /// 在 `root` 和附加目录下后台开始搜索 `query`，搜索进展由 [`Self::poll_definitions`] 处理。
    ///
    /// 未保存的文档按内存中的内容搜索。
    fn start_place_search(&mut self, mut search: DefinitionSearch, root: &Path, query: &Query) {
        search.engine.set_extra_folders(self.extra_folders());
        let dirty = self.dirty_ropes();
        let proxy = self.link.proxy.clone();
        let wake = move || {
            if let Some(proxy) = &proxy {
                let _ = proxy.send_event(UserEvent::Definitions);
            }
        };
        match search.in_dependencies {
            true => search
                .engine
                .start_in_dependencies(root, query, dirty, wake),
            false => search.engine.start(root, query, dirty, wake),
        }
        search.scope = Some((root.to_path_buf(), query.clone()));
        search.origin = self.navigation_here();
        self.jumps.definitions = Some(search);
        // 测试中没有事件循环，同步等待搜索结束。
        if self.link.proxy.is_none()
            && let Some(search) = &mut self.jumps.definitions
        {
            search.engine.wait();
        }
        self.poll_definitions();
    }

    /// 处理后台项目搜索（定义或用法）的进展。
    ///
    /// 搜索结束后在后台线程中剔除不算数的命中（测试中没有事件循环，同步进行），全部完成后：只有
    /// 一处结果就跳转，有多处则列出供选择，没有则在状态栏提示。
    pub(in crate::app) fn poll_definitions(&mut self) {
        let Some(mut search) = self.jumps.definitions.take() else {
            return;
        };
        if let Some(receiver) = &search.filtering {
            match receiver.try_recv() {
                Ok(results) => search.engine.results = results,
                Err(mpsc::TryRecvError::Empty) => {
                    self.jumps.definitions = Some(search);
                    return;
                }
                // 后台线程异常退出：结果已交给它，按没有结果处理。
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        } else {
            search.engine.poll();
            if search.engine.is_running() {
                self.jumps.definitions = Some(search);
                return;
            }
            let results = std::mem::take(&mut search.engine.results);
            let dirty: HashMap<PathBuf, Rope> = self.dirty_ropes().into_iter().collect();
            let filter = Arc::clone(&search.filter);
            let usages = search.usages_of.is_some();
            match self.link.proxy.clone() {
                None => search.engine.results = filter_results(&filter, usages, results, &dirty),
                Some(proxy) => {
                    let (sender, receiver) = mpsc::channel();
                    std::thread::spawn(move || {
                        let _ = sender.send(filter_results(&filter, usages, results, &dirty));
                        let _ = proxy.send_event(UserEvent::Definitions);
                    });
                    search.filtering = Some(receiver);
                    self.jumps.definitions = Some(search);
                    return;
                }
            }
        }
        self.finish_place_search(search);
    }

    /// 列出搜索并剔除后的结果，或跳转、提示，见 [`Self::poll_definitions`]。
    fn finish_place_search(&mut self, search: DefinitionSearch) {
        if self.navigation_here() != search.origin {
            return;
        }
        // 从差异右侧的文件发起：结果在该文件的文档中处理，见 `App::in_diff_navigation`。
        if self.diff_navigation_doc().is_some() {
            self.in_active_diff(|app| {
                app.in_diff_navigation(|app| app.finish_place_search(search))
            });
            return;
        }

        let dir = search.from.parent().unwrap_or(Path::new("/")).to_path_buf();
        let name = search.name.clone();
        let from = &search.from;
        let usages = search.usages_of;
        let mut items: Vec<Place> = search
            .engine
            .results
            .iter()
            // 找定义时当前文件已经查过；找用法时当前文件也要，只排除定义本身所在的那一行。
            .filter(|file| usages.is_some() || file.path != *from)
            .flat_map(|file| {
                file.matches
                    .iter()
                    .filter(move |m| !(file.path == *from && Some(m.line) == usages))
                    .map(|m| Place {
                        path: file.path.clone(),
                        relative: file.relative.clone(),
                        line: m.line,
                        col: usages.map(|_| m.cols.start),
                        protocol_range: None,
                        preview: m.preview.clone(),
                        marks: name_in_preview(&m.preview, m.highlight.clone(), &name)
                            .into_iter()
                            .collect(),
                    })
            })
            .collect();
        if usages.is_some() {
            // 用法：当前文件的排在最前，其余按路径和行号；同一行的几处合并成一项（跳过去时
            // 选中第一处）。
            items.sort_by(|a, b| {
                (a.path != *from, &a.relative, a.line, a.col).cmp(&(
                    b.path != *from,
                    &b.relative,
                    b.line,
                    b.col,
                ))
            });
            merge_lines(&mut items);
        } else {
            // 有相关语言中的定义时，只列这些；其他语言中的同名定义（文档、数据文件）通常无关。
            if items.iter().any(|p| search.filter.is_related(&p.path)) {
                items.retain(|p| search.filter.is_related(&p.path));
            }
            let exact = |p: &Place, type_name: &str| definition::named_after(&p.path, type_name);
            let type_name = search.receiver.as_ref().map(|(name, _)| name.as_str());
            if let Some(name) = type_name
                && items.iter().any(|p| exact(p, name).is_some())
            {
                items.retain(|p| exact(p, name).is_some());
            } else if let Some((_, Some(local))) = &search.receiver {
                // 没有以接收者类型命名的文件时类型推断可能有误，一并列出当前文件中的定义。
                items.push(local.clone());
            }
            items.sort_by(|a, b| {
                let key = |p: &Place| {
                    let named = type_name.and_then(|name| exact(p, name)) != Some(true);
                    (
                        named,
                        p.path != *from,
                        definition::rank(&p.path, &search.filter, &dir),
                    )
                };
                key(a)
                    .cmp(&key(b))
                    .then_with(|| a.relative.cmp(&b.relative))
            });
        }

        // 正在查找的提示到此为止。
        if search.hinted {
            self.jumps.name_hint = None;
        }
        match (items.len(), usages) {
            (0, Some(_)) => self.hint_at_name(t!("editor-usages-not-found", name = name.as_str())),
            (0, None) if !search.in_dependencies && !search.at_caret => {
                return self.search_dependencies(search);
            }
            (0, None) => self.no_definition(&name, search.at_caret),
            (1, _) if search.beside => self.open_place_beside(&items[0], &name),
            (1, _) => self.open_place(&items[0], &name),
            (_, Some(_)) => self.show_places(PlacesKind::Usages, name, items),
            (_, None) => self.show_places_in(PlacesKind::Definitions, name, items, search.beside),
        }
        self.request_redraw();
    }

    /// 项目里没有找到定义：到依赖目录（`node_modules`、`.venv` 等，通常被 `.gitignore` 忽略）
    /// 里再找一遍；找了 [`DEPENDENCY_HINT_DELAY`] 还没找完时在名字旁提示正在查找。
    fn search_dependencies(&mut self, mut search: DefinitionSearch) {
        let Some((root, query)) = search.scope.take() else {
            return self.no_definition(&search.name, search.at_caret);
        };
        search.hint_due = Some(Instant::now() + DEPENDENCY_HINT_DELAY);
        search.in_dependencies = true;
        search.filtering = None;
        search.engine.results.clear();
        self.start_place_search(search, &root, &query);
    }

    /// 在依赖目录里找定义找到现在还没找完：在名字旁提示一次正在查找；返回下次要检查的时刻。
    pub(in crate::app) fn definition_tick(&mut self, now: Instant) -> Option<Instant> {
        let search = self.jumps.definitions.as_mut()?;
        let due = search.hint_due?;
        if now < due {
            return Some(due);
        }
        (search.hint_due, search.hinted) = (None, true);
        let name = search.name.clone();
        self.hint_at_name(t!(
            "editor-definition-in-dependencies",
            name = name.as_str()
        ));
        None
    }

    /// 在状态栏提示没有找到 `name` 的定义。
    ///
    /// `at_caret` 为 `true` 时改为提示光标处本身就是定义。
    fn no_definition(&mut self, name: &str, at_caret: bool) {
        self.hint_at_name(if at_caret {
            t!("editor-definition-at-caret", name = name)
        } else {
            t!("editor-definition-not-found", name = name)
        });
    }

    /// 在旁边窗格打开 `place` 所在的文件并选中其中的名字 `name`。
    pub(in crate::app) fn open_place_beside(&mut self, place: &Place, name: &str) {
        // 未命名文档中的一处只属于当前窗格的这个标签。
        if place.path.as_os_str().is_empty() {
            return self.open_place(place, name);
        }
        self.in_side_pane(|app| app.open_place(place, name));
    }

    /// 打开 `place` 所在的文件，并选中其中的名字 `name`；服务器给出的范围跨行时只放光标。
    ///
    /// 当前是差异、`place` 在其右侧的文件中时，光标移到该处，差异随之滚动，不离开差异。`place`
    /// 没有路径时位于当前的未命名文档中，直接跳转。
    pub(in crate::app) fn open_place(&mut self, place: &Place, name: &str) {
        if place.path.as_os_str().is_empty() && place.protocol_range.is_none() {
            self.jump_to(place.line, place.col.unwrap_or(0), name.chars().count());
            return;
        }
        if self.diff_shows(&place.path) {
            let (here, name) = (place.clone(), name.to_owned());
            let moved = self
                .in_active_diff(|app| app.in_diff_navigation(|app| app.open_place(&here, &name)));
            if moved.flatten().is_some() {
                return;
            }
        }
        if let Some(ProtocolRange {
            source,
            encoding,
            range,
        }) = place.protocol_range.clone()
        {
            self.open_lsp_path_then(&place.path, source, move |app| {
                let Some(rope) = app.editor.active().and_then(|doc| doc.text().rope()) else {
                    return;
                };
                // 目标在请求发出或生成预览后可能已改变，按读入后的文本检查起始行。
                let line = range.start.line;
                if line >= rope.len_lines() {
                    return;
                }
                if let Some(chars) = encoding.char_range(rope, range) {
                    let col = chars.start - rope.line_to_char(line);
                    // 跨行的范围是整个文件或整段声明，不是名字：只把光标放到开头。
                    let len = if range.end.line == line {
                        chars.len()
                    } else {
                        0
                    };
                    app.jump_to(line, col, len);
                }
            });
            return;
        }
        let (line, col, name) = (place.line, place.col, name.to_owned());
        self.open_path_then(&place.path, move |app| {
            let col = col.or_else(|| {
                let doc = app.editor.active()?;
                let ignore_case = Filter::ignores_case(&name, doc.highlighter.language());
                let text = doc.text();
                let line = text.line_content(line.min(text.line_count().saturating_sub(1)));
                Finder::new(&name, false, ignore_case)?.in_line(&line.slice().to_string())
            });
            app.jump_to(line, col.unwrap_or(0), name.chars().count());
        });
    }

    /// 选中第 `line` 行第 `col` 列起的 `len` 个字符，并滚动到可见。
    ///
    /// 行号和列号都从 0 起。当前标签刚打开、还在读时，焦点马上给编辑区，读好再跳
    /// （[`App::when_loaded`]）。
    pub(in crate::app) fn jump_to(&mut self, line: usize, col: usize, len: usize) {
        if self.editor.active().is_none() {
            return;
        }
        self.set_focus(Focus::Editor);
        self.when_loaded(move |app| app.go_to(line, col, len));
    }

    /// 选中 `target` 指定的位置或范围，并滚动到可见（见 [`App::go_to_target`]）。
    ///
    /// 当前标签刚打开、还在读时，焦点马上给编辑区，读好再跳（[`App::when_loaded`]）。
    pub(in crate::app) fn jump_to_target(&mut self, target: winc_editor::goto::TargetPos) {
        if self.editor.active().is_none() {
            return;
        }
        self.set_focus(Focus::Editor);
        self.when_loaded(move |app| app.go_to_target(target));
    }

    /// 在挂在光标所在名字下方的浮窗中列出 `items`，直接打字可以筛选。
    pub(in crate::app) fn show_places(
        &mut self,
        kind: PlacesKind,
        name: String,
        items: Vec<Place>,
    ) {
        self.show_places_in(kind, name, items, false);
    }

    /// 同 [`Self::show_places`]，`beside` 为真时选中条目在旁边窗格打开。
    pub(in crate::app) fn show_places_in(
        &mut self,
        kind: PlacesKind,
        name: String,
        items: Vec<Place>,
        beside: bool,
    ) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let anchor = self.name_span().map_or_else(
            || movement::word_at(doc.text(), doc.selection.head).0,
            |s| s.0,
        );
        let origin = self.relative_name();
        self.finish_name_input();
        self.overlays.picker.places_out = None;
        self.overlays.picker.preview = Default::default();
        self.jumps.name_hint = None;
        self.overlays.picker.places_wheel = 0.0;
        self.overlays.picker.places_in = self.clock(POPUP_IN);
        self.overlays.picker.log_choices = None;
        self.overlays.picker.tab_windows = None;
        self.overlays.picker.mode = crate::app::workspace::picker::PickerMode::Places(Places {
            kind,
            name,
            items,
            origin,
            anchor,
            beside,
        });
        self.overlays.picker.open = true;
        self.overlays.picker.doc = self.editor.active().map(|d| d.id);
        self.overlays.picker.input.set_text("");
        self.set_focus(Focus::Picker);
        self.picker_refresh();
        self.relayout();
        self.reset_blink();
    }

    /// 按输入框的文字筛选列表：路径或所在行的内容包含输入的文字（不区分大小写）即保留。
    pub(in crate::app) fn places_refresh(&mut self) {
        let query = self.overlays.picker.input.text().trim().to_lowercase();
        let Some(places) = self.overlays.picker.places() else {
            return;
        };
        self.overlays.picker.hits = places
            .items
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                query.is_empty()
                    || p.relative.to_lowercase().contains(&query)
                    || p.preview.to_lowercase().contains(&query)
            })
            .map(|(i, _)| i)
            .collect();
    }

    /// 处理列表中的回车：关闭面板并跳转到所选的一处。
    pub(in crate::app) fn places_accept(&mut self) {
        let Some(&i) = self.overlays.picker.hits.get(self.overlays.picker.selected) else {
            return;
        };
        // 所选的一项不存在时面板保持打开，列表也留在原处。
        if self
            .overlays
            .picker
            .places()
            .is_none_or(|p| i >= p.items.len())
        {
            return;
        }
        let Some(mut places) = self.overlays.picker.take_places() else {
            return;
        };
        let place = places.items.swap_remove(i);
        // 书签列表中排在最前的是打开浮窗时的当前文档。
        let first = self.overlays.picker.doc;
        // 列表已经取走，关闭面板时不保留淡出的影子：选中一项后就跳转过去，视图已经换了位置，
        // 影子没有意义。
        self.close_picker();
        if places.kind == PlacesKind::Bookmarks
            || (places.kind == PlacesKind::JumpHistory && place.path.as_os_str().is_empty())
        {
            self.open_bookmark(first, &place.path, place.line);
        } else if places.beside || self.pointer.modifiers.alt_key() {
            self.open_place_beside(&place, &places.name);
        } else {
            self.open_place(&place, &places.name);
        }
    }

    /// 查找引用（`⇧F12`）：对光标所在的名字做全字匹配、区分大小写的全局搜索。
    ///
    /// 结果显示在侧栏的搜索面板中。没有打开目录时在状态栏提示。
    ///
    /// 在差异中时按光标所在的一侧查找（见 [`App::navigate_in_diff`]）。
    pub(in crate::app) fn find_references(&mut self) {
        if self.navigate_in_diff(true) {
            return;
        }
        if !self.lsp_navigate(true) {
            self.text_references();
        }
    }

    /// 在侧栏中查找全字匹配。
    pub(in crate::app) fn text_references(&mut self) {
        if self.editor.workspace.is_none() {
            self.flash(t!("editor-open-folder-first"));
            return;
        }
        if let Some(name) = self.name_at_caret() {
            self.references_of(&name);
        }
    }

    /// 在侧栏的搜索面板中全字匹配、区分大小写地查找名字 `name`；没有打开目录时提示。
    pub(in crate::app) fn references_of(&mut self, name: &str) {
        if self.editor.workspace.is_none() {
            self.flash(t!("editor-open-folder-first"));
            return;
        }
        self.panels.global.case_sensitive = true;
        self.panels.global.whole_word = true;
        self.panels.global.regex = false;
        self.panels.global.query.remember();
        self.panels.global.query.set_text(name);
        self.set_sidebar_view(SidebarView::Search);
        if !self.panels.sidebar.visible {
            self.set_sidebar(true);
        }
        self.global_changed(true);
        self.set_focus(Focus::Results);
        self.relayout();
        self.request_redraw();
    }
}

/// 逐个文件剔除不算数的命中（见 [`Filter::usages`]、[`Filter::definitions`]），返回剩下的结果；
/// `usages` 为真时找的是用法，否则是定义。
///
/// 读盘之前先按语言相关性收敛：查找用法直接剔除已知无关语言的文件；查找定义时若有相关语言文件
/// 命中，先只过滤相关文件，确有结果时不再读取和词法分析其余无关文件。结果的顺序不变。
fn filter_results(
    filter: &Filter,
    usages: bool,
    mut results: Vec<FileResult>,
    dirty: &HashMap<PathBuf, Rope>,
) -> Vec<FileResult> {
    if usages {
        results.retain(|file| file.path.extension().is_none() || filter.is_related(&file.path));
        run_filter_pool(filter, true, &mut results, dirty);
        return results;
    }
    let (mut related, mut other): (Vec<_>, Vec<_>) = results
        .into_iter()
        .partition(|file| filter.is_related(&file.path));
    run_filter_pool(filter, false, &mut related, dirty);
    if !related.is_empty() {
        return related;
    }
    run_filter_pool(filter, false, &mut other, dirty);
    other
}

/// 在线程池中并行调用 [`filter_file`] 过滤 `results` 并移除已清空的文件。
fn run_filter_pool(
    filter: &Filter,
    usages: bool,
    results: &mut Vec<FileResult>,
    dirty: &HashMap<PathBuf, Rope>,
) {
    if results.is_empty() {
        return;
    }
    let threads = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .min(MAX_SEARCH_THREADS)
        .min(results.len());
    let files = Mutex::new(results.iter_mut());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                // 先取出下一个文件、放开锁，再处理：写在 `while let` 的条件里时，锁要到循环体
                // 结束才放开，各线程只能轮流工作。
                loop {
                    let next = files.lock().unwrap_or_else(PoisonError::into_inner).next();
                    let Some(file) = next else {
                        break;
                    };
                    filter_file(filter, usages, file, dirty);
                }
            });
        }
    });
    results.retain(|file| !file.matches.is_empty());
}

/// 剔除一个文件中不算数的命中。
///
/// 有未保存修改的文件按 `dirty` 中的内容判断，其余先检查大小再从磁盘读取并识别编码；超过
/// [`LARGE_FILE`] 的超大文件不整份读入内存（无关语言直接丢弃，相关语言保留粗筛结果）。
fn filter_file(
    filter: &Filter,
    usages: bool,
    file: &mut FileResult,
    dirty: &HashMap<PathBuf, Rope>,
) {
    let text = match dirty.get(&file.path) {
        Some(rope) => rope.clone(),
        None => {
            if winc_backend::fs::metadata(&file.path).is_ok_and(|meta| meta.len > LARGE_FILE) {
                if usages || !filter.is_related(&file.path) {
                    file.matches.clear();
                }
                return;
            }
            match winc_backend::fs::read(&file.path) {
                Ok(bytes) => Rope::from_str(&winc_editor::encoding::decode_unknown(&bytes).0),
                Err(_) => return,
            }
        }
    };
    let language = filter.language_of(&file.path, &text);
    let positions: Vec<(usize, usize)> = file
        .matches
        .iter()
        .map(|m| (m.line, m.cols.start))
        .collect();
    let keep = if usages {
        filter.usages(language, &text, &positions)
    } else {
        filter.definitions(language, &text, &positions)
    };
    let mut keep = keep.into_iter();
    file.matches.retain(|_| keep.next().unwrap_or(true));
}

/// 把同一文件同一行的几处用法合并成一项，名字的范围合在一起；`items` 已按文件和行号排序。
pub(in crate::app) fn merge_lines(items: &mut Vec<Place>) {
    items.dedup_by(|next, kept| {
        let same = next.path == kept.path && next.line == kept.line;
        if same {
            kept.marks.append(&mut next.marks);
        }
        same
    });
}

/// 返回当前文件中第 `line` 行第 `col` 列（均从 0 起）起、长 `len` 个字符的名字所在的位置，
/// 预览是去掉行首空白的那一行。
pub(in crate::app) fn local_place(
    path: &Path,
    relative: &str,
    text: &Rope,
    line: usize,
    col: usize,
    len: usize,
) -> Place {
    let content: String = text
        .line(line)
        .chars()
        .filter(|&c| c != '\n' && c != '\r')
        .collect();
    let indent = content.chars().take_while(|c| c.is_whitespace()).count();
    let preview: String = content.chars().skip(indent).collect();
    let start = col.saturating_sub(indent);
    let mark = start..start + len;
    Place {
        path: path.to_path_buf(),
        relative: relative.to_owned(),
        line,
        col: Some(col),
        protocol_range: None,
        preview,
        marks: vec![mark],
    }
}

/// 返回名字 `name` 在预览 `preview` 中的字符范围；`highlight` 是搜索命中的字节范围。
///
/// 找用法时命中的就是名字本身；找定义时命中的是整个声明（`def load`、`load = (a) =>`），取其中
/// 最后一次出现的名字（`func (r T) name` 中是方法名，不是接收者）。命中被截在预览之外时
/// 返回 `None`。
fn name_in_preview(
    preview: &str,
    highlight: std::ops::Range<usize>,
    name: &str,
) -> Option<std::ops::Range<usize>> {
    let hit = preview.get(highlight.clone())?;
    let start = highlight.start + hit.rfind(name)?;
    let from = preview[..start].chars().count();
    Some(from..from + name.chars().count())
}
