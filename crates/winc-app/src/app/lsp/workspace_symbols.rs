//! 快速打开中 `#` 模式的工作区符号。
//!
//! 向本窗口使用的、声明了工作区符号能力的每个服务器发出 `workspace/symbol`，各服务器的应答
//! 按服务器顺序合并，并用与面板其余列表相同的匹配规则按输入筛选。每个服务器的上一次结果保留到
//! 它给出新的应答，输入变化后列表即可先行收窄。

use std::time::{Duration, Instant};

use winc_editor::symbols::SymbolKind;
use winc_lsp::{
    InteractiveRequest, InteractiveResponse, Location, PositionEncoding, Request, RequestError,
    RequestId, Response, WorkspaceSymbol,
};

use super::symbols::outline_kind;
use super::*;

/// 输入变化后查询工作区符号的等待时间（毫秒，150）。
///
/// 合并连续的键入，每个服务器在同一时刻最多只有一个查询在途。
const QUERY_DELAY: Duration = Duration::from_millis(150);

/// 一个服务器及其最近一次应答的符号。
struct Source {
    /// 服务器。
    key: ServerKey,
    /// 服务器此次运行的唤醒标识。
    wake: u64,
    /// 服务器协商的位置编码。
    encoding: PositionEncoding,
    /// 尚未应答的查询。
    request: Option<RequestId>,
    /// 最近一次应答的符号，按服务器给出的顺序排列。
    symbols: Vec<WorkspaceSymbol>,
}

/// 正在获取位置范围的符号。
struct Resolving {
    /// 服务器。
    key: ServerKey,
    /// 获取详情的请求。
    id: RequestId,
    /// 服务器此次运行的唤醒标识。
    wake: u64,
    /// 服务器协商的位置编码。
    encoding: PositionEncoding,
    /// 获取失败时按原样打开的符号。
    symbol: WorkspaceSymbol,
}

/// 工作区符号列表的查询状态。
#[derive(Default)]
pub(super) struct WorkspaceSymbols {
    /// 发出下一次查询的时间。
    due: Option<Instant>,
    /// 最近一次发给服务器的查询文字，还没有发出时为 `None`。
    asked: Option<String>,
    /// 最近一次查询所用的各服务器，按服务器顺序排列。
    sources: Vec<Source>,
    /// 回车时正在获取位置范围的符号。
    resolving: Option<Resolving>,
}

impl WorkspaceSymbols {
    /// 返回合并列表中第 `flat` 项及其来源。
    fn item(&self, flat: usize) -> Option<(&Source, &WorkspaceSymbol)> {
        let mut rest = flat;
        for source in &self.sources {
            if let Some(symbol) = source.symbols.get(rest) {
                return Some((source, symbol));
            }
            rest -= source.symbols.len();
        }
        None
    }

    /// 应答 `id` 是否属于进程 `wake` 的当前查询或详情请求。
    pub(super) fn owns(&self, wake: u64, id: RequestId) -> bool {
        self.sources
            .iter()
            .any(|source| source.wake == wake && source.request == Some(id))
            || (self.resolving.as_ref()).is_some_and(|r| r.wake == wake && r.id == id)
    }
}

/// 列表中一行的内容。
pub(crate) struct Row<'a> {
    /// 符号名称。
    pub(crate) name: &'a str,
    /// 大纲使用的符号种类。
    pub(crate) kind: SymbolKind,
    /// 所属容器的名称。
    pub(crate) container: Option<&'a str>,
    /// 符号所在文件相对工作区的路径。
    pub(crate) path: String,
}

impl App {
    /// 是否正在列出工作区符号，即快速打开的输入框以 `#` 开头。
    pub(crate) fn picker_lists_workspace_symbols(&self) -> bool {
        self.picker_in_text_mode() && self.overlays.picker.input.text().starts_with('#')
    }

    /// 输入框中 `#` 之后的查询文字。
    fn workspace_symbol_query(&self) -> &str {
        self.overlays
            .picker
            .input
            .text()
            .trim_start_matches('#')
            .trim()
    }

    /// 没有任何运行中的服务器提供工作区符号时为真。
    pub(crate) fn workspace_symbols_unavailable(&self) -> bool {
        let state = &self.lsp.workspace_symbols;
        state.asked.is_some() && state.sources.is_empty()
    }

    /// 返回面板结果列表中的元素 `hit`（合并列表的序号）对应的行。
    pub(crate) fn workspace_symbol_row(&self, hit: usize) -> Option<Row<'_>> {
        let (source, symbol) = self.lsp.workspace_symbols.item(hit)?;
        let path = match winc_editor::shell::lsp_path(&source.key.root, &symbol.uri) {
            Some(path) => winc_editor::display_path(&path, self.editor.root()),
            None => symbol.uri.clone(),
        };
        Some(Row {
            name: &symbol.name,
            kind: outline_kind(symbol.kind),
            container: symbol.container.as_deref(),
            path,
        })
    }

    /// 输入变化后刷新列表：先用已有的结果筛选，再安排向服务器发出新的查询。
    pub(in crate::app) fn workspace_symbols_refresh(&mut self) {
        self.cancel_workspace_resolve();
        let changed =
            self.lsp.workspace_symbols.asked.as_deref() != Some(self.workspace_symbol_query());
        let state = &mut self.lsp.workspace_symbols;
        state.due = changed.then(|| match state.asked {
            Some(_) => Instant::now() + QUERY_DELAY,
            None => Instant::now(),
        });
        self.workspace_symbols_filter();
    }

    /// 按输入筛选各服务器已给出的符号，保持服务器的排序，并限制列出的行数。
    ///
    /// 服务器给出的名称不含限定部分（`ns::name` 的 `ns`）和查询标记（`#`、`*` 等），只按最后一段
    /// 名称筛选。
    fn workspace_symbols_filter(&mut self) {
        let query = self.workspace_symbol_query();
        let name = (query.rsplit(['.', ':']).next().unwrap_or(query))
            .trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
        let needle = crate::app::input::palette::needle(name);
        let hits: Vec<usize> = (self.lsp.workspace_symbols.sources.iter())
            .flat_map(|source| source.symbols.iter())
            .enumerate()
            .filter(|(_, symbol)| {
                needle.is_empty()
                    || crate::app::input::palette::rate(&needle, &symbol.name).is_some()
            })
            .map(|(flat, _)| flat)
            .take(winc_editor::PICKER_MAX_RESULTS)
            .collect();
        let picker = &mut self.overlays.picker;
        picker.selected = picker.selected.min(hits.len().saturating_sub(1));
        picker.hits = hits;
    }

    /// 推进查询的防抖计时，到时向服务器发出查询。
    pub(super) fn lsp_workspace_symbols_tick(&mut self, now: Instant) -> Option<Instant> {
        let due = self.lsp.workspace_symbols.due?;
        if now < due {
            return Some(due);
        }
        self.lsp.workspace_symbols.due = None;
        if self.overlays.picker.open && self.picker_lists_workspace_symbols() {
            self.ask_workspace_symbols();
        }
        None
    }

    /// 进程退出或重启时，移除旧结果及已由服务器取消的请求。
    pub(super) fn workspace_symbols_detached(&mut self, key: &ServerKey) {
        let state = &mut self.lsp.workspace_symbols;
        if state.resolving.as_ref().is_some_and(|r| &r.key == key) {
            state.resolving = None;
        }
        let Some(index) = state.sources.iter().position(|source| &source.key == key) else {
            return;
        };
        state.sources.remove(index);
        self.workspace_symbols_filter();
        self.relayout();
    }

    /// 进度通知也会触发状态变化，只在新进程就绪后补查当前输入。
    pub(super) fn workspace_symbols_server_changed(&mut self, key: &ServerKey) {
        let state = &self.lsp.workspace_symbols;
        if state.asked.is_none() || state.due.is_some() {
            return;
        }
        let hub = self.lsp_hub();
        let hub = hub.borrow();
        if let Some(server) = hub.get(key)
            && server.live()
            && server
                .caps
                .as_ref()
                .is_some_and(|c| c.interactive.workspace_symbols)
            && !state.sources.iter().any(|s| s.wake == server.wake)
        {
            self.lsp.workspace_symbols.due = Some(Instant::now());
        }
    }

    /// 输入变化时更新所有来源，否则只查询新加入的服务器，保留其他服务器的结果和在途请求。
    fn ask_workspace_symbols(&mut self) {
        let query = self.workspace_symbol_query().to_owned();
        let owner = self.lsp_owner();
        let hub = self.lsp_hub();
        let mut hub = hub.borrow_mut();
        let state = &mut self.lsp.workspace_symbols;
        let changed = state.asked.as_ref() != Some(&query);
        let mut targets: Vec<_> = hub
            .servers()
            .filter(|(key, server)| server.live() && hub.uses(key, owner))
            .filter_map(|(key, server)| {
                let caps = server.caps.as_ref()?;
                caps.interactive
                    .workspace_symbols
                    .then(|| (key.clone(), server.wake, caps.encoding))
            })
            .collect();
        targets.sort_by(|a, b| {
            (&a.0.root, &a.0.program, &a.0.args).cmp(&(&b.0.root, &b.0.program, &b.0.args))
        });
        let mut previous = std::mem::take(&mut state.sources);
        for (key, wake, encoding) in targets {
            let old = previous
                .iter()
                .position(|s| s.wake == wake)
                .map(|i| previous.swap_remove(i));
            if !changed && let Some(source) = old {
                state.sources.push(source);
                continue;
            }
            if let Some(id) = old.as_ref().and_then(|s| s.request) {
                hub.cancel(&key, id);
            }
            let request = Request::Interactive(InteractiveRequest::WorkspaceSymbols(query.clone()));
            let Some(id) = hub.request(&key, owner, String::new(), 0, request) else {
                continue;
            };
            state.sources.push(Source {
                key,
                wake,
                encoding,
                request: Some(id),
                symbols: old.map(|source| source.symbols).unwrap_or_default(),
            });
        }
        state.asked = Some(query);
    }

    /// 工作区查询没有文档版本，以服务器进程和请求编号区分当前应答。
    pub(super) fn workspace_symbols_answered(
        &mut self,
        wake: u64,
        id: RequestId,
        result: Result<Response, RequestError>,
    ) {
        let state = &mut self.lsp.workspace_symbols;
        if state
            .resolving
            .as_ref()
            .is_some_and(|r| r.wake == wake && r.id == id)
        {
            self.workspace_symbol_resolved(result);
            return;
        }
        let Some(source) = (state.sources.iter_mut())
            .find(|source| source.wake == wake && source.request == Some(id))
        else {
            return;
        };
        source.request = None;
        source.symbols = match result {
            Ok(Response::Interactive(InteractiveResponse::WorkspaceSymbols(symbols))) => symbols,
            _ => Vec::new(),
        };
        if self.overlays.picker.open && self.picker_lists_workspace_symbols() {
            self.workspace_symbols_filter();
            self.relayout();
            self.request_redraw();
        }
    }

    /// 回车：打开选中的符号。只给出文档的符号先向支持详情的服务器获取位置范围。
    pub(in crate::app) fn workspace_symbols_accept(&mut self) {
        if self.lsp.workspace_symbols.resolving.is_some() {
            return;
        }
        let Some(&hit) = (self.overlays.picker.hits).get(self.overlays.picker.selected) else {
            return;
        };
        let Some((source, symbol)) = self.lsp.workspace_symbols.item(hit) else {
            return;
        };
        let (key, wake, encoding) = (source.key.clone(), source.wake, source.encoding);
        let symbol = symbol.clone();
        if symbol.range.is_none() && symbol.resolvable() {
            let owner = self.lsp_owner();
            let request = Request::Interactive(InteractiveRequest::ResolveWorkspaceSymbol(
                Box::new(symbol.clone()),
            ));
            let hub = self.lsp_hub();
            let id = (hub.borrow_mut()).request(&key, owner, String::new(), 0, request);
            if let Some(id) = id {
                self.lsp.workspace_symbols.resolving = Some(Resolving {
                    key,
                    id,
                    wake,
                    encoding,
                    symbol,
                });
                return;
            }
        }
        self.open_workspace_symbol(wake, encoding, symbol);
    }

    /// 详情请求结束：用补全了范围的符号打开，失败时按原符号打开。
    fn workspace_symbol_resolved(&mut self, result: Result<Response, RequestError>) {
        let Some(resolving) = self.lsp.workspace_symbols.resolving.take() else {
            return;
        };
        let symbol = match result {
            Ok(Response::Interactive(InteractiveResponse::ResolvedWorkspaceSymbol(symbol))) => {
                *symbol
            }
            _ => resolving.symbol,
        };
        self.open_workspace_symbol(resolving.wake, resolving.encoding, symbol);
    }

    /// 关闭面板并打开符号所在的文件：有范围时定位到范围，没有时停在文件开头。
    fn open_workspace_symbol(
        &mut self,
        wake: u64,
        encoding: PositionEncoding,
        symbol: WorkspaceSymbol,
    ) {
        self.close_picker();
        let source = self.lsp_source(wake);
        let Some(range) = symbol.range else {
            if let Some(path) = self.lsp_source_path(source.as_ref(), &symbol.uri) {
                self.open_lsp_path_then(&path, source, |app| app.jump_to(0, 0, 0));
            }
            return;
        };
        let location = Location {
            uri: symbol.uri,
            range,
            selection: range,
            origin: None,
        };
        if let Some(place) = self.lsp_place(location, source, encoding, &symbol.name) {
            self.open_place(&place, &symbol.name);
        }
    }

    /// 放弃尚未应答的详情请求。
    fn cancel_workspace_resolve(&mut self) {
        if let Some(resolving) = self.lsp.workspace_symbols.resolving.take() {
            self.lsp_hub().borrow_mut().cancel_current(
                &resolving.key,
                resolving.wake,
                resolving.id,
            );
        }
    }

    /// 离开 `#` 模式（关闭面板或改用其他前缀）：取消在途的请求并清除查询状态。
    pub(in crate::app) fn drop_workspace_symbols(&mut self) {
        let state = &self.lsp.workspace_symbols;
        if state.asked.is_none() && state.due.is_none() {
            return;
        }
        self.cancel_workspace_resolve();
        let hub = self.lsp_hub();
        let mut hub = hub.borrow_mut();
        let state = &mut self.lsp.workspace_symbols;
        for source in &state.sources {
            if let Some(id) = source.request {
                hub.cancel_current(&source.key, source.wake, id);
            }
        }
        *state = WorkspaceSymbols::default();
    }
}
