//! 在诊断之间跳转，处理符号导航的协议结果。

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc;

use ropey::Rope;
use winc_core::Lines;
use winc_editor::LARGE_FILE;
use winc_lsp::{NavigationKind, Severity};

use super::*;
use crate::app::editor::definition::{Place, PlacesKind, ProtocolRange, local_place, merge_lines};

impl App {
    /// 跳到下一处或上一处非提示级诊断，越过文档边界时从另一端继续。
    pub(in crate::app) fn step_lsp_problem(&mut self, forward: bool) {
        self.dismiss_hover_card();
        let Some(doc) = self.editor.active().filter(|doc| doc.has_diagnostics()) else {
            return;
        };
        let head = doc.selection.head;
        let mut first = None;
        let mut last = None;
        let mut next = None;
        for (range, item) in doc.diagnostics(0..usize::MAX) {
            if item.severity == Some(Severity::Hint) {
                continue;
            }
            first.get_or_insert(range.clone());
            last = Some(range.clone());
            if forward && range.start > head {
                next = Some(range);
                break;
            }
            if !forward && range.start < head {
                next = Some(range);
            }
        }
        let Some(range) = next.or(if forward { first } else { last }) else {
            return;
        };
        let line = doc.text().line_of(range.start);
        let card = card::DiagnosticCard::collect(doc, line, Some(range.clone()));
        self.jump_to(line, range.start - doc.text().line_start(line), 0);
        if let Some(card) = card {
            self.hint_diagnostic(card);
        }
    }
}

/// 协议导航的目的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Goal {
    /// 转到定义。
    Definition,
    /// 在旁边窗格转到定义。
    DefinitionBeside,
    /// 仅使用服务器返回的目标位置。
    Symbol(NavigationKind),
    /// 查找引用（`⇧F12`）。
    References,
    /// 光标原本就在定义上时转到定义：列出用法，没有用法时提示，不回退到文本查找。
    Usages,
}

/// 等待后台读取预览行的协议导航结果，读完后列出。
pub(super) struct PlacePreviews {
    /// 读好预览行的各处位置。
    receiver: mpsc::Receiver<Vec<Place>>,
    /// 列出的内容种类。
    kind: PlacesKind,
    /// 被查找的名字。
    name: String,
    /// 发起时的文档和光标位置；读完时用户已换了标签或挪了光标就不再列出。
    origin: Option<(DocumentId, usize)>,
    /// 选中或直接跳转时是否在旁边窗格打开。
    beside: bool,
}

impl App {
    /// 查询光标处的协议定义或引用。
    pub(in crate::app) fn lsp_navigate(&mut self, references: bool) -> bool {
        self.lsp_request_places(if references {
            Goal::References
        } else {
            Goal::Definition
        })
    }

    /// 查询光标处的协议定义并在旁边窗格打开。
    pub(in crate::app) fn lsp_navigate_beside(&mut self) -> bool {
        self.lsp_request_places(Goal::DefinitionBeside)
    }

    /// 查询光标处符号的目标位置，没有结果时显示提示。
    pub(in crate::app) fn go_to_lsp_symbol(&mut self, kind: NavigationKind) {
        if !self.lsp_navigation_available(kind) {
            self.hint_at_name(match kind {
                NavigationKind::Implementation => t!("editor-implementation-unavailable"),
                NavigationKind::Supertypes => t!("editor-supertypes-unavailable"),
                NavigationKind::Declaration => t!("editor-declaration-unavailable"),
                NavigationKind::TypeDefinition => t!("editor-type-definition-unavailable"),
            });
        } else if !self.lsp_request_places(Goal::Symbol(kind)) {
            self.hint_at_name(t!("editor-definition-no-name"));
        }
    }

    /// 当前文档是否关联了支持此跳转的已就绪服务器。
    pub(in crate::app) fn lsp_navigation_available(&self, kind: NavigationKind) -> bool {
        self.lsp_any(|caps| kind.supported(caps))
    }

    /// 向服务器查询光标处符号的位置，返回是否已发出请求。
    fn lsp_request_places(&mut self, goal: Goal) -> bool {
        use features::Feature;

        if !self.editor.active().is_some_and(Document::lsp_attached) {
            return false;
        }
        let span = self.name_span();
        let name = span.and_then(|(start, end)| self.editor.active()?.text_range(start, end));
        let name = match (goal, name) {
            (_, Some(name)) => name,
            // 类型层次结构允许光标停在声明空白或符号上，由服务器在 `prepareTypeHierarchy` 中解析类型名。
            (Goal::Symbol(NavigationKind::Supertypes), None) => String::new(),
            (_, None) => return false,
        };
        self.request_lsp(Feature::Navigate { goal, name }, move |doc, caps| {
            // 光标紧贴名字末尾（如点击方法名末字符右半边落在 `(` 前）时，向服务器查询名字最后
            // 一个字符的位置，避免服务器将分隔符视作无符号而放弃跳转。
            let head = match span {
                Some((start, end)) if doc.selection.head == end && start < end => end - 1,
                _ => doc.selection.head,
            };
            let position = caps.encoding.position(doc.text().rope()?, head)?;
            match goal {
                Goal::References | Goal::Usages if caps.references => {
                    Some(winc_lsp::Request::References {
                        position,
                        include_declaration: false,
                    })
                }
                Goal::Definition | Goal::DefinitionBeside if caps.definition => {
                    Some(winc_lsp::Request::Definition(position))
                }
                Goal::Symbol(NavigationKind::Supertypes) if caps.interactive.type_hierarchy => {
                    Some(winc_lsp::Request::Interactive(
                        winc_lsp::InteractiveRequest::PrepareTypeHierarchy(position),
                    ))
                }
                Goal::Symbol(kind) if kind.supported(caps) => {
                    Some(winc_lsp::Request::Navigate(kind, position))
                }
                _ => None,
            }
        })
    }

    /// 处理服务器报告的位置：只有一处时直接跳转，多处时列出供选择。
    ///
    /// 定义只指向光标所在的名字时改为查询用法。
    /// 查询失败或没有结果时，定义和引用回退到文本查找，其余查询只显示提示。
    pub(super) fn lsp_navigation_result(
        &mut self,
        key: ServerKey,
        goal: Goal,
        name: String,
        wake: u64,
        encoding: winc_lsp::PositionEncoding,
        result: Result<winc_lsp::Response, winc_lsp::RequestError>,
    ) {
        use winc_lsp::{InteractiveRequest, InteractiveResponse, Request, Response};

        self.lsp.previews = None;
        let mut locations = match result {
            Ok(Response::Interactive(InteractiveResponse::TypeHierarchyItems(items))) => {
                if let Some(item) = items.into_iter().next()
                    && let Some(id) = self.editor.active().map(|doc| doc.id)
                {
                    let display = if item.name.is_empty() {
                        name.clone()
                    } else {
                        item.name.clone()
                    };
                    if self.request_lsp_to(
                        id,
                        key,
                        features::Feature::Navigate {
                            goal,
                            name: display,
                        },
                        move |_, caps| {
                            caps.interactive.type_hierarchy.then(|| {
                                Request::Interactive(InteractiveRequest::TypeHierarchySupertypes(
                                    item.clone(),
                                ))
                            })
                        },
                    ) {
                        return;
                    }
                }
                Vec::new()
            }
            Ok(
                Response::Definition(locations)
                | Response::Navigation(locations)
                | Response::References(locations)
                | Response::Interactive(InteractiveResponse::Locations(locations)),
            ) => locations,
            _ => Vec::new(),
        };
        // 服务器可能重复报告同一位置，列表中只保留首次出现的一项。
        let mut seen = std::collections::HashSet::with_capacity(locations.len());
        locations.retain(|location| {
            let start = location.selection.start;
            seen.insert((location.uri.clone(), start.line, start.character))
        });
        if goal == Goal::Symbol(NavigationKind::Supertypes)
            && self.lsp_points_at_caret(&locations, encoding)
        {
            locations.clear();
        }
        if matches!(goal, Goal::Definition | Goal::DefinitionBeside)
            && self.lsp_points_at_caret(&locations, encoding)
        {
            if !self.lsp_request_places(Goal::Usages) {
                if goal == Goal::DefinitionBeside {
                    self.text_definition_beside();
                } else {
                    self.text_definition();
                }
            }
            return;
        }
        let source = self.lsp_source(wake);
        let had_locations = !locations.is_empty();
        let mut items: Vec<_> = locations
            .into_iter()
            .filter_map(|location| self.lsp_place(location, source.clone(), encoding, &name))
            .collect();
        // 查找引用/用法遵循工作区的 `files.exclude`；跳转定义/声明等保留，避免无法跳进外部或生成代码。
        if matches!(goal, Goal::References | Goal::Usages) {
            items.retain(|place| {
                let (root, rules) = winc_editor::rules_for(&place.path);
                !rules.excludes_any(&root, &place.path)
            });
        }
        let beside = goal == Goal::DefinitionBeside;
        match (goal, items.as_slice()) {
            (Goal::Definition, []) => return self.text_definition(),
            (Goal::DefinitionBeside, []) => return self.text_definition_beside(),
            (Goal::References, []) if had_locations => {
                return self.hint_at_name(t!("editor-usages-not-found", name = name.as_str()));
            }
            (Goal::References, []) => return self.text_references(),
            (Goal::Usages, []) => {
                return self.hint_at_name(t!("editor-usages-not-found", name = name.as_str()));
            }
            (Goal::Symbol(kind), []) => {
                let name = name.as_str();
                return self.hint_at_name(match kind {
                    NavigationKind::Implementation => {
                        t!("editor-implementation-not-found", name = name)
                    }
                    NavigationKind::Supertypes => {
                        if name.is_empty() {
                            t!("editor-definition-no-name").to_owned()
                        } else {
                            t!("editor-supertypes-not-found", name = name)
                        }
                    }
                    NavigationKind::Declaration => t!("editor-declaration-not-found", name = name),
                    NavigationKind::TypeDefinition => {
                        t!("editor-type-definition-not-found", name = name)
                    }
                });
            }
            (_, [only]) if beside => return self.open_place_beside(only, &name),
            (_, [only]) => return self.open_place(only, &name),
            _ => {}
        }
        let kind = match goal {
            Goal::Definition | Goal::DefinitionBeside => PlacesKind::Definitions,
            Goal::Symbol(NavigationKind::Implementation) => PlacesKind::Implementations,
            Goal::Symbol(NavigationKind::Supertypes) => PlacesKind::Supertypes,
            Goal::Symbol(NavigationKind::Declaration) => PlacesKind::Declarations,
            Goal::Symbol(NavigationKind::TypeDefinition) => PlacesKind::TypeDefinitions,
            Goal::References | Goal::Usages => PlacesKind::Usages,
        };
        if items.iter().all(|place| place.col.is_some()) {
            return self.list_lsp_places(kind, name, items, beside);
        }
        let origin = self.navigation_here();
        let Some(proxy) = self.link.proxy.clone() else {
            // 测试中没有事件循环，同步读取。
            return self.list_lsp_places(kind, name, read_previews(items), beside);
        };
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(read_previews(items));
            let _ = proxy.send_event(UserEvent::Definitions);
        });
        self.lsp.previews = Some(PlacePreviews {
            receiver,
            kind,
            name,
            origin,
            beside,
        });
    }

    /// 后台读好预览行后列出协议导航的结果。
    pub(in crate::app) fn poll_lsp_places(&mut self) {
        let Some(previews) = self.lsp.previews.take() else {
            return;
        };
        let items = match previews.receiver.try_recv() {
            Ok(items) => items,
            Err(mpsc::TryRecvError::Empty) => {
                self.lsp.previews = Some(previews);
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => return,
        };
        if self.navigation_here() == previews.origin {
            let (kind, name, beside) = (previews.kind, previews.name, previews.beside);
            if self.diff_navigation_doc().is_some() {
                let list = |app: &mut App| app.list_lsp_places(kind, name, items, beside);
                self.in_active_diff(|app| app.in_diff_navigation(list));
            } else {
                self.list_lsp_places(kind, name, items, beside);
            }
            self.request_redraw();
        }
    }

    /// 列出协议导航的多处结果。
    ///
    /// 用法按当前文件在前、其余按路径和行号排列，同一行的几处合并成一项。
    /// 合并后只剩一处时直接跳转。其他结果保持服务器给出的顺序。
    fn list_lsp_places(
        &mut self,
        kind: PlacesKind,
        name: String,
        mut items: Vec<Place>,
        beside: bool,
    ) {
        if kind == PlacesKind::Usages {
            let from = self.editor.active().and_then(|doc| doc.path.clone());
            let key = |p: &Place| {
                let range = p
                    .protocol_range
                    .as_ref()
                    .map(|location| location.range.start);
                (
                    Some(&p.path) != from.as_ref(),
                    p.relative.clone(),
                    p.line,
                    range,
                )
            };
            items.sort_by_cached_key(key);
            merge_lines(&mut items);
        }
        match items.as_slice() {
            [only] if beside => self.open_place_beside(only, &name),
            [only] => self.open_place(only, &name),
            _ => self.show_places_in(kind, name, items, beside),
        }
    }

    /// `locations` 是否都指向光标所在的名字，即光标原本就在定义上。
    fn lsp_points_at_caret(
        &self,
        locations: &[winc_lsp::Location],
        encoding: winc_lsp::PositionEncoding,
    ) -> bool {
        let Some(doc) = self.editor.active() else {
            return false;
        };
        let (Some(path), Some(rope)) = (doc.path.as_deref(), doc.text().rope()) else {
            return false;
        };
        let Some(caret) = encoding.position(rope, doc.selection.head) else {
            return false;
        };
        !locations.is_empty()
            && locations.iter().all(|location| {
                let range = location.selection;
                self.lsp_uri_path(&location.uri).as_deref() == Some(path)
                    && (range.start..=range.end).contains(&caret)
            })
    }

    /// 为已读入的文档取行预览。尚未读入的文档先以名字作预览，列出前由 [`read_previews`] 补上。
    pub(super) fn lsp_place(
        &self,
        location: winc_lsp::Location,
        source: Option<LspSource>,
        encoding: winc_lsp::PositionEncoding,
        name: &str,
    ) -> Option<Place> {
        let path = self.lsp_source_path(source.as_ref(), &location.uri)?;
        let target = ProtocolRange {
            source,
            encoding,
            range: location.selection,
        };
        let relative = winc_editor::display_path(&path, self.editor.root());
        // 待加载标签也有空的占位 Rope，预览和行号校验需要文件的实际内容。
        if let Some(rope) = self
            .editor
            .documents
            .iter()
            .find(|doc| !doc.is_pending() && doc.path.as_ref() == Some(&path))
            .and_then(|doc| doc.text().rope())
        {
            return place_in(&path, &relative, rope, target);
        }
        Some(Place {
            path,
            relative,
            line: target.range.start.line,
            col: None,
            protocol_range: Some(target),
            preview: name.to_owned(),
            marks: Vec::new(),
        })
    }

    /// 当前活动文档是否支持切换头文件/源文件（C/C++/Objective-C 文件或已接入支持切换的服务器）。
    pub(in crate::app) fn switch_header_source_available(&self) -> bool {
        self.editor.active().is_some_and(|doc| {
            doc.path.as_deref().is_some_and(|path| {
                header_source_role(path).is_some() || self.header_switch_key(doc.id).is_some()
            })
        })
    }

    /// 返回文档 `id` 已接入的、支持切换头文件/源文件的服务器键（如有）。
    fn header_switch_key(&self, id: DocumentId) -> Option<ServerKey> {
        let servers = self.lsp_servers();
        let switches = |key: &&ServerKey| {
            let name = winc_config::plugin::server_name(&key.program);
            servers
                .iter()
                .any(|server| server.switches_header && server.name.eq_ignore_ascii_case(&name))
        };
        self.lsp.keys(id).find(switches).cloned()
    }

    /// 切换当前 C/C++/Objective-C 文件对应的头文件或源文件：接入支持切换的服务器时优先发
    /// `textDocument/switchSourceHeader`，未接入或未返回结果时按同目录及 `include`/`src`
    /// 对应路径回退查找。
    pub(in crate::app) fn switch_header_source(&mut self) {
        let Some((id, path)) = self
            .editor
            .active()
            .and_then(|doc| Some((doc.id, doc.path.clone()?)))
        else {
            return;
        };
        if let Some(key) = self.header_switch_key(id)
            && self.request_lsp_to(id, key, features::Feature::SwitchSourceHeader, |_, _| {
                Some(winc_lsp::Request::Interactive(
                    winc_lsp::InteractiveRequest::SwitchSourceHeader,
                ))
            })
        {
            return;
        }
        self.switch_header_source_local(&path);
    }

    /// 处理 `textDocument/switchSourceHeader` 应答：返回有效目标路径时直接打开，否则回退本地查找。
    pub(super) fn switch_header_source_result(
        &mut self,
        result: Result<winc_lsp::Response, winc_lsp::RequestError>,
    ) {
        let current = self.editor.active().and_then(|doc| doc.path.clone());
        if let Ok(winc_lsp::Response::Interactive(
            winc_lsp::InteractiveResponse::SwitchSourceHeader(Some(uri)),
        )) = result
            && let Some(target) = self.lsp_uri_path(&uri)
            && current.as_deref() != Some(target.as_path())
        {
            self.open_path(&target);
            return;
        }
        if let Some(path) = current {
            self.switch_header_source_local(&path);
        }
    }

    /// 在已打开的文档与本地文件系统中查找 `path` 对应的头文件或源文件并打开。
    fn switch_header_source_local(&mut self, path: &Path) {
        let candidates = header_source_candidates(path);
        let found = candidates
            .iter()
            .find(|candidate| {
                self.editor
                    .documents
                    .iter()
                    .any(|doc| doc.path.as_deref() == Some(candidate.as_path()))
            })
            .or_else(|| {
                candidates
                    .iter()
                    .find(|candidate| winc_backend::fs::exists(candidate))
            })
            .cloned();
        if let Some(target) = found {
            self.open_path(&target);
        } else {
            self.flash(t!("editor-header-source-not-found"));
        }
    }
}

/// 判断 `path` 是否为 C/C++/Objective-C 头文件或源文件，返回其对应的目标后缀与目录映射。
fn header_source_role(
    path: &Path,
) -> Option<(
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
)> {
    const HEADERS: &[&str] = &["h", "hpp", "hh", "hxx", "h++", "inl", "ipp", "tpp"];
    const SOURCES: &[&str] = &["cpp", "cc", "cxx", "c", "c++", "mm", "m"];
    const INCLUDE_DIRS: &[&str] = &["include", "inc"];
    const SOURCE_DIRS: &[&str] = &["src", "source", "sources"];

    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if HEADERS.contains(&ext.as_str()) {
        Some((SOURCES, INCLUDE_DIRS, SOURCE_DIRS))
    } else if SOURCES.contains(&ext.as_str()) {
        Some((HEADERS, SOURCE_DIRS, INCLUDE_DIRS))
    } else {
        None
    }
}

/// 按 C/C++/Objective-C 常见的头文件与源文件后缀及 `include`/`src` 目录映射生成候选路径。
fn header_source_candidates(path: &Path) -> Vec<PathBuf> {
    let Some((targets, from_dirs, to_dirs)) = header_source_role(path) else {
        return Vec::new();
    };
    let Some(stem) = path.file_stem() else {
        return Vec::new();
    };
    let Some(parent) = path.parent() else {
        return Vec::new();
    };

    let mut dirs = vec![parent.to_path_buf()];
    let components: Vec<_> = parent.components().collect();
    if let Some(index) = components.iter().rposition(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|name| from_dirs.iter().any(|d| name.eq_ignore_ascii_case(d)))
    }) {
        let prefix: PathBuf = components[..index].iter().collect();
        let tail: PathBuf = components[index + 1..].iter().collect();
        for &to in to_dirs {
            dirs.push(prefix.join(to).join(&tail));
        }
    }

    let mut out = Vec::with_capacity(dirs.len() * targets.len());
    for dir in dirs {
        for &ext in targets {
            let mut file = stem.to_os_string();
            file.push(".");
            file.push(ext);
            out.push(dir.join(file));
        }
    }
    out
}

/// 返回协议位置及其起点所在行的预览。
fn place_in(path: &Path, relative: &str, text: &Rope, target: ProtocolRange) -> Option<Place> {
    let range = target.range;
    let line = range.start.line;
    // 范围的终点可以指向文件末尾，预览的起点必须位于实际存在的行。
    if line >= text.len_lines() {
        return None;
    }
    let chars = target.encoding.char_range(text, range)?;
    let col = chars.start - text.line_to_char(line);
    let end = chars.end.min(text.line_to_char(line + 1));
    let mut place = local_place(path, relative, text, line, col, end - chars.start);
    place.protocol_range = Some(target);
    Some(place)
}

/// 为尚未打开的文档读取预览行，每个文件只读一次。
///
/// 超过 [`LARGE_FILE`]、读取失败或不是 UTF-8 的文件仍以名字作预览，大小上限同项目搜索。
fn read_previews(items: Vec<Place>) -> Vec<Place> {
    let mut texts: HashMap<PathBuf, Option<Rope>> = HashMap::new();
    items
        .into_iter()
        .map(|place| {
            let Some(target) = place
                .protocol_range
                .as_ref()
                .filter(|_| place.col.is_none())
            else {
                return place;
            };
            let text = texts
                .entry(place.path.clone())
                .or_insert_with(|| read_text(&place.path));
            text.as_ref()
                .and_then(|text| place_in(&place.path, &place.relative, text, target.clone()))
                .unwrap_or(place)
        })
        .collect()
}

/// 读取文件 `path` 的文字；超过 [`LARGE_FILE`] 或不是 UTF-8 时返回 `None`。
fn read_text(path: &Path) -> Option<Rope> {
    if winc_backend::fs::metadata(path).ok()?.len > LARGE_FILE {
        return None;
    }
    let text = winc_backend::fs::read_to_string(path).ok()?;
    Some(Rope::from_str(&text))
}

#[cfg(test)]
mod tests;
