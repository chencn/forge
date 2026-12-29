//! 文档请求的路由、排队、取消和版本校验。
//!
//! 文档可以同时使用多个服务器。悬停说明逐份显示，补全、代码操作与内联提示等全部应答后合并。
//! 其余请求按顺序交给第一个支持的服务器，签名、导航和符号在结果为空或出错时改问下一个。

use std::time::{Duration, Instant};

use winc_lsp::{InteractiveResponse, PositionEncoding, Request, RequestError, RequestId, Response};

use super::*;

mod plugin;
pub(in crate::app) use plugin::Attached;

/// 交互请求的时限（秒，2）。
///
/// 给正在索引的服务器留出应答时间，同时限制等待回退操作的时长。
pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

/// 重命名、执行命令、拉取诊断与搜索工作区符号的时限（秒，30）。
///
/// 重命名与执行命令要遍历整个工作区，拉取诊断要检查文件及其依赖，搜索工作区符号首次要建立
/// 全工程的符号索引，耗时随项目规模增长，大型
/// 项目常需数秒。重命名等待期间文档只读，用户可按 `Esc` 随时取消，因此取较长的上限，只防止
/// 服务器无应答时一直等待。
pub(in crate::app) const WORKSPACE_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// 待处理请求的键。同一类别的新查询替换旧查询。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Lane {
    /// 定义和引用共享跳转位置。
    Navigation,
    /// 查询鼠标或光标处的说明。
    Hover,
    /// 查询当前调用的签名。
    Signature,
    /// 查询文本补全候选。
    Completion,
    /// 获取补全列表中选中候选的说明。
    CompletionDoc,
    /// 光标处可用的代码操作。
    Actions,
    /// 诊断卡片位置上的代码操作。
    CardActions,
    /// 延迟解析单项操作。
    ResolveAction,
    /// 验证和提交符号名称。
    Rename,
    /// 重命名时符号在文档内的其他出现。
    Highlights,
    /// 光标处的联动编辑范围。
    Linked,
    /// 完整语义标记及增量。
    SemanticFull,
    /// 当前文档的符号。
    Symbols,
    /// 当前文档的折叠范围。
    Folding,
    /// 可见范围的语义标记。
    SemanticRange,
    /// 等待补齐的片段候选。
    ResolveSnippet,
    /// 可见范围的内联提示。
    InlayHints,
    /// 鼠标所停的内联提示的详情。
    ResolveInlay,
    /// 不与其他请求互相替换的单个请求，以请求编号区分。
    Each(RequestId),
}

/// 语言服务器格式化、全文修复或整理导入任务所处的阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum LspTaskStep {
    /// 直接格式化全文或选区（`textDocument/formatting`、`textDocument/rangeFormatting`）。
    Format,
    /// 查询作用于全文的一类代码操作（`textDocument/codeAction`），以 `only` 限定为所带的类别，
    /// 例如 `source.fixAll`。
    Source(&'static str),
    /// 延迟获取所选操作的编辑内容（`codeAction/resolve`），带有查询时的类别。
    ResolveSource(&'static str),
}

/// 收到应答后要执行的操作。
#[derive(Clone)]
pub(super) enum Feature {
    /// 语言服务器格式化或全文修复任务，携带 `FormatState` 分配的唯一序号。
    FormatTask {
        /// 任务在 `FormatState` 中的唯一标识。
        token: u64,
        /// 当前请求阶段。
        step: LspTaskStep,
    },
    /// 查询鼠标或光标处的说明。
    Hover,
    /// 查询当前调用的签名。
    Signature,
    /// 查询文本补全候选。
    Completion,
    /// 获取已插入候选的附加修改。每次接受候选各自等待应答，继续输入和再次接受都不取消。
    ResolveCompletion(Box<completion::Resolving>),
    /// 获取片段候选缺少的插入内容和附加修改。
    ResolveSnippet(Box<completion::ResolvingSnippet>),
    /// 获取补全列表中选中候选的说明。
    CompletionDoc {
        /// 候选所属列表的序号。
        serial: u64,
        /// 候选在完整列表中的下标。
        index: usize,
    },
    /// 光标处可用的代码操作。
    Actions(actions::Revisions),
    /// 诊断卡片位置（字符偏移）上的代码操作，不要求光标未动。
    CardActions(usize, actions::Revisions),
    /// 延迟解析单项操作。
    ResolveAction(actions::Revisions),
    /// 验证和提交符号名称。
    Rename,
    /// 查询名称的可编辑范围。
    PrepareRename,
    /// 查询名称（当前文本中的字符范围）在文档内的其他出现，应答后开始就地重命名。
    Highlights {
        /// 名称在当前文本中的字符范围。
        span: std::ops::Range<usize>,
        /// 负责重命名的服务器。
        server: ServerKey,
    },
    /// 查询光标处的联动编辑范围，应答后交给文档同步修改。
    LinkedEditing,
    /// 更新完整语义标记。
    SemanticFull,
    /// 当前文档的符号。
    Symbols,
    /// 当前文档的折叠范围。
    Folding,
    /// 更新指定的可见行。
    SemanticRange(std::ops::Range<usize>),
    /// 放入指定行范围（从 0 起，末端不含）内的内联提示。
    InlayHints(std::ops::Range<usize>),
    /// 补充一条内联提示的说明和位置。
    ResolveInlay(crate::app::hits::InlaySpot),
    /// 以服务器拉取的诊断替换它在文档中的诊断。各服务器、各文档的请求互不替换。
    PullDiagnostics,
    /// 查询符号位置，定义和引用失败时执行文本查找。
    Navigate {
        /// 查询的目的。
        goal: super::navigation::Goal,
        /// 发起请求时光标所在的名字。
        name: String,
    },
    /// 切换 C/C++/Objective-C 头文件与源文件（`textDocument/switchSourceHeader`），无结果时回退到本地查找。
    SwitchSourceHeader,
    /// 代码插件经 `winc/lspRequest` 发出的请求，应答交还给该插件。
    Plugin {
        /// 插件标识。
        name: String,
        /// 发出请求时插件进程的启动序号。
        generation: u64,
        /// 请求在该进程中的序号。
        token: u64,
    },
}

impl Feature {
    /// 返回用于取消同类请求的类别。互不替换的请求返回 `None`，以 [`Lane::Each`] 为键保存。
    fn lane(&self) -> Option<Lane> {
        let lane = match self {
            Self::Navigate { .. } | Self::SwitchSourceHeader => Lane::Navigation,
            Self::Hover => Lane::Hover,
            Self::Signature => Lane::Signature,
            Self::Completion => Lane::Completion,
            Self::FormatTask { .. }
            | Self::ResolveCompletion(_)
            | Self::PullDiagnostics
            | Self::Plugin { .. } => {
                return None;
            }
            Self::ResolveSnippet(_) => Lane::ResolveSnippet,
            Self::CompletionDoc { .. } => Lane::CompletionDoc,
            Self::Actions(_) => Lane::Actions,
            Self::CardActions(..) => Lane::CardActions,
            Self::ResolveAction(_) => Lane::ResolveAction,
            Self::PrepareRename | Self::Rename => Lane::Rename,
            Self::Highlights { .. } => Lane::Highlights,
            Self::LinkedEditing => Lane::Linked,
            Self::SemanticFull => Lane::SemanticFull,
            Self::Symbols => Lane::Symbols,
            Self::Folding => Lane::Folding,
            Self::SemanticRange(_) => Lane::SemanticRange,
            Self::InlayHints(_) => Lane::InlayHints,
            Self::ResolveInlay(_) => Lane::ResolveInlay,
        };
        Some(lane)
    }

    /// 被服务器以 `ContentModified` 拒绝时是否重新发出：出错会让结果落到文本查找或空白的查询。
    /// 语义标记和拉取诊断有各自的重试。
    fn retries_content_modified(&self) -> bool {
        matches!(
            self,
            Self::FormatTask { .. }
                | Self::Hover
                | Self::Signature
                | Self::Navigate { .. }
                | Self::Symbols
                | Self::Folding
        )
    }

    /// 返回未指定服务器时请求的分派方式。
    fn mode(&self) -> Mode {
        match self {
            Self::Completion | Self::Actions(_) | Self::CardActions(..) | Self::InlayHints(_) => {
                Mode::All
            }
            Self::Hover => Mode::Stream,
            Self::FormatTask {
                step: LspTaskStep::Format | LspTaskStep::Source(_),
                ..
            }
            | Self::Signature
            | Self::Navigate { .. }
            | Self::Symbols
            | Self::Folding => Mode::One { retry: true },
            _ => Mode::One { retry: false },
        }
    }
}

/// 请求在文档的各服务器之间的分派方式。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// 按顺序交给第一个能构造请求的服务器；`retry` 为真时，结果为空或出错改问之后的服务器。
    One {
        /// 是否改问之后的服务器。
        retry: bool,
    },
    /// 交给每个能构造请求的服务器，全部应答后合并。
    All,
    /// 交给每个能构造请求的服务器，各份应答到达时分别处理。
    Stream,
}

/// 按服务器的能力构造请求；服务器不支持时返回 `None`。
type Make = Rc<dyn Fn(&Document, &Capabilities) -> Option<Request>>;

/// 一份应答及发出请求的服务器。
pub(super) struct Part {
    /// 服务器。
    pub(super) key: ServerKey,
    /// 服务器此次运行的唤醒标识。
    pub(super) wake: u64,
    /// 应答所用的位置编码。
    pub(super) encoding: PositionEncoding,
    /// 应答。
    pub(super) result: Result<Response, RequestError>,
}

/// 交给多个服务器、等待全部应答后合并的查询。
pub(super) struct Group {
    /// 尚未应答的服务器数。
    waiting: usize,
    /// 已收到的应答，按到达顺序排列。
    parts: Vec<Part>,
    /// 各服务器在文档中的顺序，合并时按此排列。
    order: Vec<ServerKey>,
}

/// 服务器因文本刚修改（`ContentModified`）拒绝了请求时，同一个请求最多再发的次数。
///
/// 服务器加载项目或分析刚结束时，头几个请求常被拒绝；重新发出的请求通常立即得到结果。
const CONTENT_RETRIES: u8 = 2;

/// 查询失败后重新请求的首次等待时长（毫秒，360），之后每次加倍。
const RETRY_DELAY: Duration = Duration::from_millis(360);

/// 同一文档版本上失败后最多重新请求的次数，与语义标记的全文请求相同。
const RETRIES: u32 = 4;

/// 某一文档版本上连续失败的查询。
#[derive(Default)]
pub(super) struct Failures {
    /// 查询失败的文档和版本。
    source: Option<(DocumentId, u64)>,
    /// 失败的次数。
    count: u32,
    /// 不早于此时重新请求。
    until: Option<Instant>,
}

impl Failures {
    /// 记下 `pending` 失败一次，返回是否应重新请求。
    pub(super) fn retry(&mut self, pending: &Pending) -> bool {
        let source = Some((pending.doc, pending.revision));
        if self.source != source {
            *self = Self {
                source,
                ..Self::default()
            };
        }
        if self.count >= RETRIES {
            return false;
        }
        self.until = Some(Instant::now() + RETRY_DELAY * (1 << self.count));
        self.count += 1;
        true
    }

    /// 返回文档 `id` 的版本 `revision` 可以重新请求的时间，没有失败时为 `None`。
    pub(super) fn until(&self, id: DocumentId, revision: u64) -> Option<Instant> {
        (self.source == Some((id, revision))).then_some(self.until)?
    }

    /// 清除文档 `id` 的失败记录，重新计数。
    pub(super) fn forget(&mut self, id: DocumentId) {
        if self.source.is_some_and(|source| source.0 == id) {
            *self = Self::default();
        }
    }
}

/// 应答是否为服务器报告的错误或超时，稍后重新请求可能成功。
pub(super) fn retryable(result: &Result<Response, RequestError>) -> bool {
    matches!(result, Err(RequestError::Server(_) | RequestError::Timeout))
}

/// 一次待处理的查询及其对应的编辑器状态。
pub(super) struct Pending {
    /// 服务器分配空间内的请求编号。
    pub(super) id: RequestId,
    /// 发起查询的文档。
    pub(super) doc: DocumentId,
    /// 发起查询时的文本版本。
    pub(super) revision: u64,
    /// 发起查询时的选区。
    pub(super) selection: winc_core::Selection,
    /// 查询所用的位置编码。
    pub(super) encoding: PositionEncoding,
    /// 应答对应的操作。
    pub(super) feature: Feature,
    /// 所属的合并组，无需等待其他服务器时为 `None`。
    pub(super) group: Option<u64>,
    /// 结果为空或出错时改问的服务器（按顺序）及构造请求的方式；不改问时为 `None`。
    retry: Option<(Vec<ServerKey>, Make)>,
    /// 构造请求的方式，被服务器以 `ContentModified` 拒绝时据此重新发出。
    make: Make,
    /// 这是同一个请求第几次发出，首次为 0。
    attempt: u8,
}

impl App {
    /// 取消此窗口内该类仍未结束的查询。
    pub(super) fn cancel_lsp(&mut self, lane: Lane) {
        let hub = self.lsp_hub();
        let mut hub = hub.borrow_mut();
        for (key, session) in &mut self.lsp.sessions {
            if let Some(pending) = session.requests.remove(&lane) {
                hub.cancel(key, pending.id);
                if let Some(group) = pending.group {
                    self.lsp.groups.remove(&group);
                }
            }
        }
    }

    /// 清除已分离文档的查询缓存和当前可见界面。
    pub(super) fn forget_lsp_features(&mut self, id: DocumentId) {
        self.forget_semantic(id);
        self.forget_lsp_inlays(id);
        self.forget_lsp_pulls(id);
        self.forget_symbols(id);
        if self.editor.active().is_some_and(|doc| doc.id == id) || self.lsp.active == Some(id) {
            self.forget_detached_hover(id);
            self.lsp.signature = Default::default();
            self.lsp.actions = Default::default();
            self.lsp.card = Default::default();
            self.lsp.folding = Default::default();
            self.lsp.linked = Default::default();
            self.dismiss_lsp_completion();
            self.lsp.completion = Default::default();
            self.cancel_lsp_rename();
            self.caches.sticky_cache.clear();
            self.outline_source_changed();
        }
    }

    /// 推进已经启用的语言功能的防抖计时。
    pub(in crate::app) fn lsp_feature_tick(
        &mut self,
        now: std::time::Instant,
    ) -> Option<std::time::Instant> {
        let manifest = (self.manifest_tick(now).into_iter())
            .chain(self.lsp_workspace_symbols_tick(now))
            .min();
        // 就地重命名期间不查询悬停说明、补全等：临时修改不发给服务器。
        if self.lsp_renaming() {
            return manifest;
        }
        let (mut hover, mut signature, mut completion) = (false, false, false);
        let (mut actions, mut semantic, mut symbols) = (false, false, false);
        let (mut inlays, mut linked, mut folding) = (false, false, false);
        self.lsp_find(|_, caps| {
            folding |= caps.interactive.folding;
            inlays |= caps.interactive.inlay_hints.is_some();
            hover |= caps.hover;
            signature |= caps.interactive.signature.is_some();
            completion |= caps.completion.is_some();
            actions |= caps.interactive.code_actions;
            semantic |= caps.interactive.semantic.is_some();
            symbols |= caps.interactive.symbols;
            linked |= caps.interactive.linked_editing;
            None::<()>
        });
        if !linked && let Some(doc) = self.editor.active_mut() {
            doc.clear_linked();
        }
        let completion_active = completion
            || self.snippet_completion_available()
            || self.manifest_active()
            || self.completion_plugin_declared()
            || self.lsp.completion.active();
        let a = (hover || self.config.preview_images_on_hover == Some(true))
            .then(|| self.lsp_hover_tick(now, hover))
            .flatten();
        let b = signature.then(|| self.lsp_signature_tick(now)).flatten();
        let c = completion_active
            .then(|| self.lsp_completion_tick(now))
            .flatten();
        let g = completion_active
            .then(|| self.lsp_completion_doc_tick(now))
            .flatten();
        let j = self.lsp_completion_plugin_tick(now);
        let d = (actions || self.lsp_enabled() && self.active_config_fix().is_some())
            .then(|| self.lsp_action_tick(now))
            .flatten();
        let e = semantic.then(|| self.lsp_semantic_tick(now)).flatten();
        let f = symbols.then(|| self.lsp_symbols_tick(now)).flatten();
        let h = (inlays && self.lsp_inlays_enabled())
            .then(|| self.lsp_inlay_tick(now))
            .flatten();
        let i = self.lsp_pull_tick(now);
        let k = folding.then(|| self.lsp_folding_tick(now)).flatten();
        let l = linked.then(|| self.lsp_linked_tick(now)).flatten();
        a.into_iter()
            .chain(b)
            .chain(c)
            .chain(d)
            .chain(e)
            .chain(f)
            .chain(g)
            .chain(j)
            .chain(h)
            .chain(i)
            .chain(k)
            .chain(l)
            .chain(manifest)
            .min()
    }

    /// 按顺序对文档 `id` 已关联的就绪服务器调用 `f`，返回第一个非空的结果。
    pub(in crate::app) fn lsp_find_in<R>(
        &self,
        id: DocumentId,
        mut f: impl FnMut(&ServerKey, &Capabilities) -> Option<R>,
    ) -> Option<R> {
        let hub = self.link.shared.lsp.borrow();
        if !hub.running() {
            return None;
        }
        let doc = self.editor.document(id).filter(|doc| doc.lsp_attached())?;
        self.lsp.keys(doc.id).find_map(|key| {
            let server = hub.get(key).filter(|server| !server.stopping)?;
            let sent = self.lsp.sessions.get(key)?.documents.get(&doc.id)?;
            doc.lsp_attached_to(sent.server).then_some(())?;
            f(key, server.caps.as_deref()?)
        })
    }

    /// 按顺序对当前文档已关联的就绪服务器调用 `f`，返回第一个非空的结果。
    pub(super) fn lsp_find<R>(
        &self,
        f: impl FnMut(&ServerKey, &Capabilities) -> Option<R>,
    ) -> Option<R> {
        let id = self.editor.active()?.id;
        self.lsp_find_in(id, f)
    }

    /// 格式化/修复请求 `token` 是否仍在等待任一服务器的应答。
    pub(in crate::app) fn lsp_format_task_waiting(&self, token: u64) -> bool {
        self.lsp.sessions.values().any(|session| {
            session.requests.values().any(|pending| {
                matches!(pending.feature, Feature::FormatTask { token: t, .. } if t == token)
            })
        })
    }

    /// 取消格式化/修复请求 `token`，并返回对应的服务器键。
    pub(in crate::app) fn lsp_format_task_cancel(&mut self, token: u64) -> Option<ServerKey> {
        let mut found = None;
        for (key, session) in &mut self.lsp.sessions {
            let lane = session.requests.iter().find_map(|(&lane, pending)| {
                matches!(pending.feature, Feature::FormatTask { token: t, .. } if t == token)
                    .then_some(lane)
            });
            if let Some(pending) = lane.and_then(|lane| session.requests.remove(&lane)) {
                found = Some((key.clone(), pending.id));
                break;
            }
        }
        if let Some((key, id)) = found {
            self.lsp_hub().borrow_mut().cancel(&key, id);
            return Some(key);
        }
        None
    }

    /// 返回服务器 `key` 协商的能力；服务器未就绪或正在关闭时返回 `None`。
    pub(in crate::app) fn lsp_server_caps(&self, key: &ServerKey) -> Option<Rc<Capabilities>> {
        let hub = self.link.shared.lsp.borrow();
        hub.get(key).filter(|s| !s.stopping)?.caps.clone()
    }

    /// 服务器 `key` 是否支持获取补全候选的详情。
    pub(super) fn lsp_server_resolves(&self, key: &ServerKey) -> bool {
        (self.lsp_server_caps(key))
            .is_some_and(|caps| caps.completion.as_ref().is_some_and(|c| c.resolve))
    }

    /// 当前文档是否关联了满足 `f` 的已就绪服务器。
    pub(super) fn lsp_any(&self, f: impl Fn(&Capabilities) -> bool) -> bool {
        self.lsp_find(|_, caps| f(caps).then_some(())).is_some()
    }

    /// 按当前文档的状态构造请求并按功能分派，发送前同步已捕获的修改。
    pub(super) fn request_lsp(
        &mut self,
        feature: Feature,
        make: impl Fn(&Document, &Capabilities) -> Option<Request> + 'static,
    ) -> bool {
        let Some(id) = self.editor.active().map(|doc| doc.id) else {
            return false;
        };
        self.request_lsp_in(id, feature, make)
    }

    /// 服务器 `key` 返回的文档编辑 `(uri, version)` 是否作用于当前仍保持已同步版本的文档 `id`。
    pub(in crate::app) fn lsp_edit_targets_doc(
        &self,
        key: &ServerKey,
        id: DocumentId,
        uri: &str,
        version: Option<i32>,
    ) -> bool {
        let Some(doc) = self.editor.document(id) else {
            return false;
        };
        let Some(sent) = self
            .lsp
            .sessions
            .get(key)
            .and_then(|s| s.documents.get(&id))
        else {
            return false;
        };
        let same_uri = sent.uri == uri
            || (doc.path.is_some()
                && winc_editor::shell::lsp_path(&key.root, uri).is_some_and(|given| {
                    Some(&self.editor.document_path(&given)) == doc.path.as_ref()
                }));
        same_uri && !sent.has_unsent_edits(doc) && !sent.version_stale(version)
    }

    /// 按文档 `id` 发出语言服务器格式化或全文修复任务请求。
    pub(in crate::app) fn request_lsp_format_task(
        &mut self,
        id: DocumentId,
        token: u64,
        step: LspTaskStep,
        make: impl Fn(&Document, &Capabilities) -> Option<Request> + 'static,
    ) -> bool {
        self.request_lsp_in(id, Feature::FormatTask { token, step }, make)
    }

    /// 向指定服务器 `key` 发出文档 `id` 的格式化或全文修复后续请求（如 `codeAction/resolve`）。
    pub(in crate::app) fn request_lsp_format_task_to(
        &mut self,
        id: DocumentId,
        key: ServerKey,
        token: u64,
        step: LspTaskStep,
        make: impl Fn(&Document, &Capabilities) -> Option<Request> + 'static,
    ) -> bool {
        self.request_lsp_to(id, key, Feature::FormatTask { token, step }, make)
    }

    /// 按文档 `id` 的状态构造请求并按功能分派，发送前同步已捕获的修改。
    pub(super) fn request_lsp_in(
        &mut self,
        id: DocumentId,
        feature: Feature,
        make: impl Fn(&Document, &Capabilities) -> Option<Request> + 'static,
    ) -> bool {
        let keys = self.lsp.keys(id).cloned().collect();
        let mode = feature.mode();
        self.send_lsp(id, keys, mode, feature, Rc::new(make), 0)
    }

    /// 只向服务器 `key` 发出文档 `id` 的请求，例如补充该服务器给出的候选或操作。
    pub(super) fn request_lsp_to(
        &mut self,
        id: DocumentId,
        key: ServerKey,
        feature: Feature,
        make: impl Fn(&Document, &Capabilities) -> Option<Request> + 'static,
    ) -> bool {
        let mode = Mode::One { retry: false };
        self.send_lsp(id, vec![key], mode, feature, Rc::new(make), 0)
    }

    /// 按 `mode` 把请求交给 `keys` 中的服务器，返回是否至少发出一个。`attempt` 是这个请求第几次
    /// 发出（见 [`CONTENT_RETRIES`]）。
    ///
    /// 临时修改不发给服务器：处于临时编辑中的文档只发出确认重命名的请求，且不同步修改，服务器的
    /// 文本仍是开始重命名之前的内容。
    fn send_lsp(
        &mut self,
        id: DocumentId,
        keys: Vec<ServerKey>,
        mode: Mode,
        feature: Feature,
        make: Make,
        attempt: u8,
    ) -> bool {
        let owner = self.lsp_owner();
        let hub = self.lsp_hub();
        let mut hub = hub.borrow_mut();
        let renaming = matches!(feature, Feature::Rename);
        let Some(doc) = (self.editor.document_mut(id))
            .filter(|doc| doc.lsp_attached() && (renaming || !doc.in_provisional()))
        else {
            return false;
        };
        let lane = feature.lane();
        // 重新请求一台服务器的悬停说明时，保留其他服务器对同一位置的查询。
        if let Some(lane) = lane
            && (attempt == 0 || lane != Lane::Hover)
        {
            for (key, session) in &mut self.lsp.sessions {
                if let Some(old) = session.requests.remove(&lane) {
                    hub.cancel(key, old.id);
                    if let Some(group) = old.group {
                        self.lsp.groups.remove(&group);
                    }
                }
            }
        }
        let mut sent = Vec::new();
        for (index, key) in keys.iter().enumerate() {
            let Some(caps) = (hub.get(key))
                .filter(|s| !s.stopping)
                .and_then(|s| s.caps.clone())
            else {
                continue;
            };
            let Some(record) = (self.lsp.sessions.get_mut(key))
                .and_then(|session| session.documents.get_mut(&doc.id))
                .filter(|record| doc.lsp_attached_to(record.server))
            else {
                continue;
            };
            let Some(request) = make(doc, &caps) else {
                continue;
            };
            if record.revision != doc.revision
                && !doc.in_provisional()
                && let Some(client) = hub.get(key).and_then(|s| s.client.as_ref())
            {
                send_changes(client, doc, record);
            }
            let uri = record.uri.clone();
            let Some(request) = hub.request(key, owner, uri, doc.revision, request) else {
                continue;
            };
            sent.push((index, request, caps.encoding));
            if matches!(mode, Mode::One { .. }) {
                break;
            }
        }
        let group = (mode == Mode::All && sent.len() > 1).then(|| {
            self.lsp.last_group += 1;
            let order = sent
                .iter()
                .map(|(index, ..)| keys[*index].clone())
                .collect();
            let group = Group {
                waiting: sent.len(),
                parts: Vec::new(),
                order,
            };
            self.lsp.groups.insert(self.lsp.last_group, group);
            self.lsp.last_group
        });
        let found = !sent.is_empty();
        for (index, request, encoding) in sent {
            let retry = (mode == Mode::One { retry: true })
                .then(|| (keys[index + 1..].to_vec(), Rc::clone(&make)))
                .filter(|(rest, _)| !rest.is_empty());
            let pending = Pending {
                id: request,
                doc: doc.id,
                revision: doc.revision,
                selection: doc.selection,
                encoding,
                feature: feature.clone(),
                group,
                retry,
                make: Rc::clone(&make),
                attempt,
            };
            if let Some(session) = self.lsp.sessions.get_mut(&keys[index]) {
                session
                    .requests
                    .insert(lane.unwrap_or(Lane::Each(request)), pending);
            }
        }
        found
    }

    /// 处理服务器 `key` 对请求 `pending` 的应答：计入合并组，结果为空时改问下一个服务器，
    /// 否则交给对应的功能。
    pub(super) fn lsp_answered(
        &mut self,
        key: ServerKey,
        wake: u64,
        pending: Pending,
        result: Result<Response, RequestError>,
    ) {
        if let Some(id) = pending.group {
            let Some(group) = self.lsp.groups.get_mut(&id) else {
                return;
            };
            let encoding = pending.encoding;
            group.parts.push(Part {
                key,
                wake,
                encoding,
                result,
            });
            group.waiting -= 1;
            if group.waiting == 0
                && let Some(mut group) = self.lsp.groups.remove(&id)
            {
                let order = |part: &Part| group.order.iter().position(|k| *k == part.key);
                group.parts.sort_by_key(order);
                self.lsp_gathered(pending, group.parts);
            }
            return;
        }
        if self.resend_content_modified(&key, &pending, &result) {
            return;
        }
        if let Some((rest, make)) = &pending.retry
            && unanswered(&pending.feature, &result)
            && let Some(doc) = self.editor.document(pending.doc)
            && doc.revision == pending.revision
            && (doc.selection == pending.selection
                || !matches!(
                    pending.feature,
                    Feature::Navigate { .. } | Feature::Signature
                ))
        {
            let mode = Mode::One { retry: true };
            let feature = pending.feature.clone();
            if self.send_lsp(pending.doc, rest.clone(), mode, feature, Rc::clone(make), 0) {
                return;
            }
        }
        let part = Part {
            key,
            wake,
            encoding: pending.encoding,
            result,
        };
        self.lsp_response(pending, part);
    }

    /// 服务器 `key` 因文本刚修改拒绝了 `pending` 时，在文档和光标都没有变化的前提下向它重新发出
    /// 同一个请求，返回是否已重发。按当前文档重新构造请求，不沿用旧位置；用尽 [`CONTENT_RETRIES`]
    /// 次后按失败处理（改问其他服务器或文本查找）。
    fn resend_content_modified(
        &mut self,
        key: &ServerKey,
        pending: &Pending,
        result: &Result<Response, RequestError>,
    ) -> bool {
        let Err(RequestError::Server(error)) = result else {
            return false;
        };
        let unchanged = (self.editor.document(pending.doc)).is_some_and(|doc| {
            (doc.revision, doc.selection) == (pending.revision, pending.selection)
        });
        if error.code != winc_lsp::CONTENT_MODIFIED
            || pending.attempt >= CONTENT_RETRIES
            || !pending.feature.retries_content_modified()
            || !unchanged
        {
            return false;
        }
        // 之后还要改问的服务器仍排在后面。
        let mut keys = vec![key.clone()];
        let mode = match &pending.retry {
            Some((rest, _)) => {
                keys.extend(rest.iter().cloned());
                Mode::One { retry: true }
            }
            None => Mode::One { retry: false },
        };
        let feature = pending.feature.clone();
        let make = Rc::clone(&pending.make);
        self.send_lsp(pending.doc, keys, mode, feature, make, pending.attempt + 1)
    }

    /// 处理合并组的全部应答：`parts` 按服务器在文档中的顺序排列，`pending` 是最后一份的请求。
    fn lsp_gathered(&mut self, pending: Pending, parts: Vec<Part>) {
        if let Feature::InlayHints(_) = pending.feature {
            self.lsp_inlays_result(&pending, parts);
            return;
        }
        if let Feature::CardActions(at, revisions) = pending.feature {
            let key = (pending.doc, pending.revision, at);
            self.lsp_card_actions_result(key, code_actions(parts, revisions));
            return;
        }
        let completion =
            matches!(pending.feature, Feature::Completion) && self.lsp.completion.has_lsp_pending();
        if !self.editor.active().is_some_and(|doc| {
            doc.id == pending.doc
                && (completion
                    || (doc.revision, doc.selection) == (pending.revision, pending.selection))
        }) {
            return;
        }
        match pending.feature {
            Feature::Completion => {
                let lists = (parts.into_iter())
                    .filter_map(|part| match part.result {
                        Ok(Response::Completion(Some(list))) => {
                            Some((part.key, part.encoding, list))
                        }
                        _ => None,
                    })
                    .collect();
                self.lsp_completion_result(lists);
            }
            Feature::Actions(revisions) => self.lsp_actions_result(code_actions(parts, revisions)),
            _ => {}
        }
    }

    /// 只处理当前可见文档上仍与查询匹配的应答。
    fn lsp_response(&mut self, pending: Pending, part: Part) {
        if let Feature::InlayHints(_) = pending.feature {
            self.lsp_inlays_result(&pending, vec![part]);
            return;
        }
        let Part {
            key,
            wake,
            encoding,
            result,
        } = part;
        let feature = match pending.feature {
            Feature::ResolveInlay(spot) => {
                if let Ok(Response::Interactive(InteractiveResponse::ResolvedInlay(hint))) = result
                {
                    self.lsp_inlay_resolved(spot, *hint);
                }
                return;
            }
            Feature::PullDiagnostics => {
                self.lsp_pulled(&key, wake, &pending, result);
                return;
            }
            Feature::Plugin {
                name,
                generation,
                token,
            } => {
                self.code_language_answer(&name, (generation, token), result);
                return;
            }
            Feature::Symbols => {
                if retryable(&result) {
                    self.lsp_symbols_failed(&pending);
                } else if let Ok(Response::Interactive(InteractiveResponse::Symbols(symbols))) =
                    result
                {
                    self.accept_lsp_symbols(pending.doc, pending.revision, encoding, symbols);
                }
                return;
            }
            Feature::Folding => {
                let part = Part {
                    key,
                    wake,
                    encoding,
                    result,
                };
                self.lsp_folding_result(pending.doc, pending.revision, part);
                return;
            }
            // 卡片位置与光标无关，由卡片的查询依据核对。
            Feature::CardActions(at, revisions) => {
                let place = (pending.doc, pending.revision, at);
                let parts = vec![Part {
                    key,
                    wake,
                    encoding,
                    result,
                }];
                self.lsp_card_actions_result(place, code_actions(parts, revisions));
                return;
            }
            // 主编辑已经插入，附加修改映射过此后的输入，不要求版本和选区未变。
            Feature::ResolveCompletion(resolving) => {
                let item = match result {
                    Ok(Response::Resolved(item)) => Some(*item),
                    _ => None,
                };
                self.lsp_completion_resolved(*resolving, encoding, item);
                return;
            }
            Feature::ResolveSnippet(pending) => {
                let item = match result {
                    Ok(Response::Resolved(item)) => Some(*item),
                    _ => None,
                };
                self.lsp_snippet_resolved(*pending, encoding, item);
                return;
            }
            // 说明属于候选列表，由列表序号核对；列表随输入本地筛选时版本已变，说明仍然有效。
            Feature::CompletionDoc { serial, index } => {
                let item = match result {
                    Ok(Response::Resolved(item)) => Some(*item),
                    _ => None,
                };
                self.lsp_completion_doc_result(serial, index, item);
                return;
            }
            // 查询失败时只编辑名称本身；文档、版本或选区已变时放弃重命名。
            Feature::Highlights { span, server } => {
                let ranges = match result {
                    Ok(Response::Interactive(InteractiveResponse::Highlights(ranges))) => ranges,
                    _ => Vec::new(),
                };
                if self.editor.active().is_some_and(|doc| {
                    (doc.id, doc.revision, doc.selection)
                        == (pending.doc, pending.revision, pending.selection)
                }) {
                    self.lsp_rename_highlights(server, span, encoding, ranges);
                }
                return;
            }
            // 由等待应答的重命名核对文档；失败、拒绝和超时都按没有编辑处理。
            Feature::Rename => {
                let edit = match result {
                    Ok(Response::Interactive(InteractiveResponse::Rename(edit))) => edit,
                    _ => None,
                };
                self.lsp_rename_response(wake, pending.doc, edit);
                return;
            }
            Feature::FormatTask { token, step } => {
                self.lsp_format_task_answered(key, token, step, encoding, result);
                return;
            }
            feature => feature,
        };
        let pending = Pending { feature, ..pending };
        let viewport = match &pending.feature {
            Feature::SemanticFull => Some(None),
            Feature::SemanticRange(range) => Some(Some(range.clone())),
            _ => None,
        };
        if let Some(range) = viewport {
            let current = (self.editor.document(pending.doc))
                .is_some_and(|doc| doc.revision == pending.revision);
            match result {
                Ok(Response::Interactive(
                    InteractiveResponse::SemanticFull(tokens)
                    | InteractiveResponse::SemanticRange(tokens),
                )) if current => self.lsp_semantic_result(wake, &pending, tokens, range),
                // 可见范围在滚动时重新请求；全文只在编辑后请求，失败时需要重试。
                Err(RequestError::Server(_) | RequestError::Timeout) if range.is_none() => {
                    self.lsp_semantic_failed(&pending);
                }
                _ => {}
            }
            return;
        }
        // 差异的光标在右侧文件中时，请求来自该文件的文档（见 `App::in_diff_navigation`）。
        let in_diff = self.diff_navigation_doc();
        let from_diff = in_diff.is_some();
        let completion =
            matches!(pending.feature, Feature::Completion) && self.lsp.completion.has_lsp_pending();
        if !in_diff.or_else(|| self.editor.active()).is_some_and(|doc| {
            doc.id == pending.doc
                && (completion
                    || (doc.revision == pending.revision && doc.selection == pending.selection))
        }) {
            return;
        }
        // 从差异中发起的只有导航：结果在该文件的文档中处理。
        if from_diff {
            if let Feature::Navigate { goal, name } = pending.feature {
                self.in_active_diff(|app| {
                    app.in_diff_navigation(|app| {
                        app.lsp_navigation_result(key, goal, name, wake, encoding, result)
                    })
                });
            }
            return;
        }
        match pending.feature {
            Feature::SemanticFull
            | Feature::SemanticRange(_)
            | Feature::Symbols
            | Feature::Folding
            | Feature::CardActions(..)
            | Feature::ResolveCompletion(_)
            | Feature::ResolveSnippet(_)
            | Feature::CompletionDoc { .. }
            | Feature::Highlights { .. }
            | Feature::InlayHints(_)
            | Feature::ResolveInlay(_)
            | Feature::PullDiagnostics
            | Feature::Plugin { .. }
            | Feature::FormatTask { .. }
            | Feature::Rename => unreachable!(),
            Feature::PrepareRename => {
                let target = match result {
                    Ok(Response::Interactive(InteractiveResponse::PrepareRename(target))) => target,
                    _ => None,
                };
                self.lsp_rename_target(key, encoding, target);
            }
            Feature::LinkedEditing => {
                if let Ok(Response::Interactive(InteractiveResponse::LinkedEditing(linked))) =
                    result
                {
                    self.lsp_linked_result(encoding, linked);
                }
            }
            Feature::Actions(revisions) => {
                let parts = vec![Part {
                    key,
                    wake,
                    encoding,
                    result,
                }];
                self.lsp_actions_result(code_actions(parts, revisions));
            }
            Feature::ResolveAction(revisions) => {
                if let Ok(Response::Interactive(InteractiveResponse::ResolvedAction(action))) =
                    result
                {
                    self.apply_lsp_action(wake, *action, revisions);
                } else {
                    self.hint_at_name(t!("lsp-edit-failed"));
                }
            }

            Feature::Completion => {
                let lists = match result {
                    Ok(Response::Completion(Some(list))) => vec![(key, encoding, list)],
                    _ => Vec::new(),
                };
                self.lsp_completion_result(lists);
            }

            Feature::Signature => {
                let signature = match result {
                    Ok(Response::Interactive(InteractiveResponse::Signature(signature))) => {
                        signature
                    }
                    _ => None,
                };
                self.lsp_signature_result(wake, signature);
            }

            Feature::Hover => {
                if let Ok(Response::Hover(hover)) = result {
                    self.lsp_hover_result(wake, encoding, hover);
                }
            }

            Feature::Navigate { goal, name } => {
                self.lsp_navigation_result(key, goal, name, wake, encoding, result);
            }
            Feature::SwitchSourceHeader => {
                self.switch_header_source_result(result);
            }
        }
    }
}

/// 应答是否没有可用的结果，可以改问下一个服务器：服务器出错、不支持，或结果为空。
///
/// 超时不改问：已经等待了一个请求时限，再问下一个会使等待加倍。
fn unanswered(feature: &Feature, result: &Result<Response, RequestError>) -> bool {
    match result {
        Err(RequestError::Timeout) => false,
        Err(_) => true,
        Ok(
            Response::Definition(places)
            | Response::Navigation(places)
            | Response::References(places)
            | Response::Interactive(InteractiveResponse::Locations(places)),
        ) => places.is_empty(),
        Ok(Response::Interactive(InteractiveResponse::TypeHierarchyItems(items))) => {
            items.is_empty()
        }
        Ok(Response::Interactive(InteractiveResponse::Signature(signature))) => signature.is_none(),
        Ok(Response::Interactive(InteractiveResponse::Symbols(symbols))) => symbols.is_empty(),
        Ok(Response::Interactive(InteractiveResponse::Folding(ranges))) => ranges.is_empty(),
        Ok(Response::Interactive(InteractiveResponse::Actions(actions))) => match feature {
            Feature::FormatTask {
                step: LspTaskStep::Source(kind),
                ..
            } => !(actions.iter()).any(|action| action.edits_within(kind, true)),
            _ => actions.is_empty(),
        },
        Ok(_) => false,
    }
}

/// 把各服务器的代码操作按顺序合在一起，每项带有给出它的服务器此次运行的唤醒标识。
fn code_actions(parts: Vec<Part>, revisions: actions::Revisions) -> actions::Found {
    let actions = parts.into_iter().flat_map(|part| {
        let actions = match part.result {
            Ok(Response::Interactive(InteractiveResponse::Actions(actions))) => actions,
            _ => Vec::new(),
        };
        actions.into_iter().map(move |action| (part.wake, action))
    });
    actions::Found {
        items: actions.collect(),
        revisions,
    }
}
