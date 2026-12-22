//! 文档的语言服务器状态，在同一处捕获编辑并移动诊断和未启用代码范围。

mod inlays;

use std::cell::OnceCell;
use std::ops::Range;
use std::path::Path;

use ropey::Rope;
use winc_core::text::Gaps;
use winc_lsp::{Change, Diagnostic, DocumentChanges, PositionEncoding, SyncKind};

use super::Document;
use super::diagnostics::{Diagnostics, ProblemLines, RangeIndex, char_span, lines_changed};
use super::edits::ByteEdit;
pub use inlays::Inlay;
pub(crate) use inlays::Inlays;

/// 拉取的诊断在索引中与同一服务器发布的诊断分开存放，其来源标识为服务器标识加上这一位。
const PULLED: u64 = 1 << 63;

/// 已接入语言服务器的文档状态。未接入的文档不分配此状态。
pub(crate) struct Attached {
    /// 各服务器的同步状态，按接入顺序排列，至少有一项。
    links: Vec<Link>,
    /// 各服务器的诊断，按当前文本中的字符位置查询。
    diagnostics: Diagnostics,
    /// 各服务器报告的未启用代码范围，仅用于文字淡化。
    inactive: RangeIndex<()>,
    /// 错误和警告起点所在的行，首次查询时由 `diagnostics` 计算；诊断更新或行的划分改变时清空。
    problems: OnceCell<ProblemLines>,
}

/// 文档与一个服务器之间的同步状态。
struct Link {
    /// 服务器的标识，由调用方分配，在同一文档中唯一。
    server: u64,
    /// 服务器协商的位置编码。
    encoding: PositionEncoding,
    /// 服务器接受的文本变更同步方式。
    sync: SyncKind,
    /// 尚未取走的增量改动，按实际编辑顺序排列。
    pending: Vec<Change>,
    /// 下次取走改动时是否返回当前全文。
    full: bool,
    /// 现有拉取诊断的结果标识（`resultId`）。与诊断一同清除。
    result_id: Option<String>,
}

impl Link {
    /// 按修改前的文本记录一处改动。协议端点无法表示时舍弃尚未发送的增量改动，下一次改为发送
    /// 全文。
    fn edit(&mut self, text: Option<&Rope>, start: usize, removed: usize, inserted: &str) {
        if self.sync == SyncKind::Full {
            self.full = true;
        } else if self.sync == SyncKind::Incremental && !self.full {
            let range = text.and_then(|text| {
                let from = self.encoding.position(text, start)?;
                let to = if removed == 0 {
                    from
                } else {
                    self.encoding.position(text, start + removed)?
                };
                Some(winc_lsp::Range {
                    start: from,
                    end: to,
                })
            });
            if let Some(range) = range {
                self.pending.push(Change {
                    range,
                    text: inserted.to_owned(),
                });
            } else {
                // 协议位置不能表示 CRLF 中间的字符边界。
                self.pending.clear();
                self.full = true;
            }
        }
    }
}

impl Attached {
    /// 按修改前的文本为各服务器记录一处改动，并调整诊断和未启用代码范围的端点。
    pub(crate) fn edit(
        &mut self,
        text: Option<&Rope>,
        start: usize,
        removed: usize,
        inserted: &str,
    ) {
        if removed == 0 && inserted.is_empty() {
            return;
        }
        let end = start + removed;
        for link in &mut self.links {
            link.edit(text, start, removed, inserted);
        }
        if lines_changed(text, start, end, inserted) {
            self.problems.take();
        }
        self.diagnostics.edit(start, end, inserted);
        self.inactive.edit(start, end, inserted);
    }

    /// 清除服务器 `server` 发布和拉取的诊断以及未启用代码范围。
    fn forget_ranges(&mut self, server: u64) {
        self.inactive.replace(server, Vec::new());
        let published = self.diagnostics.replace(server, Vec::new());
        let pulled = self.diagnostics.replace(server | PULLED, Vec::new());
        if published || pulled {
            self.problems.take();
        }
    }

    /// 是否有任何服务器的诊断。
    pub(super) fn has_diagnostics(&self) -> bool {
        !self.diagnostics.is_empty()
    }

    /// 返回服务器 `server` 的同步状态。
    fn link_mut(&mut self, server: u64) -> Option<&mut Link> {
        self.links.iter_mut().find(|link| link.server == server)
    }
}

impl Document {
    /// 此文档是否可以交给语言服务器：有绝对路径（本机、WSL 发行版或远端主机上的文件）的可编辑
    /// 文本。
    pub fn supports_lsp(&self) -> bool {
        self.path.as_deref().is_some_and(Path::is_absolute)
            && !self.readonly
            && !self.is_pending()
            && self.shows_text()
            && self.text.rope().is_some()
    }

    /// 返回从版本 `revision` 至今的每一次字节改动，从早到晚排列，不合并。
    ///
    /// 服务器的应答晚于后续编辑到达时，据此逐次换算位置：合并成一处会覆盖两次改动之间未变的
    /// 文本。版本未变时返回空表；无法判断时（规则同 [`Document::byte_edit_since`]）返回 `None`。
    pub fn byte_edits_since(&self, revision: u64) -> Option<Vec<ByteEdit>> {
        self.edits.bytes_each_since(revision, self.revision)
    }

    /// 开始为服务器 `server` 跟踪编辑，并返回打开通知所需的文本快照。不支持语言服务器时返回
    /// 空值。
    ///
    /// 同一服务器已有的跟踪状态与诊断由新的连接替换，其他服务器不受影响。初始快照对应当前编辑器
    /// 版本。
    pub fn attach_lsp(
        &mut self,
        server: u64,
        encoding: PositionEncoding,
        sync: SyncKind,
    ) -> Option<Rope> {
        if !self.supports_lsp() {
            return None;
        }
        let link = Link {
            server,
            encoding,
            sync,
            pending: Vec::new(),
            full: false,
            result_id: None,
        };
        match &mut self.lsp {
            Some(lsp) => {
                lsp.links.retain(|link| link.server != server);
                lsp.links.push(link);
                lsp.forget_ranges(server);
                self.recount_run_problems();
            }
            None => {
                self.lsp = Some(Box::new(Attached {
                    links: vec![link],
                    diagnostics: Diagnostics::default(),
                    inactive: RangeIndex::default(),
                    problems: OnceCell::new(),
                }));
            }
        }
        self.text.rope().cloned()
    }

    /// 停止为服务器 `server` 跟踪，清除其待发送的修改与诊断。没有其他服务器时释放全部状态。
    pub fn detach_lsp(&mut self, server: u64) {
        let Some(lsp) = &mut self.lsp else { return };
        lsp.links.retain(|link| link.server != server);
        if lsp.links.is_empty() {
            self.detach_all_lsp();
            return;
        }
        lsp.forget_ranges(server);
        let removed = (self.text.rope()).and_then(|rope| self.inlays.remove(rope, Some(server)));
        if let Some(lines) = removed {
            self.inlays_changed(lines);
        }
        self.recount_run_problems();
    }

    /// 停止为全部服务器跟踪，清除待发送的修改、诊断与内联提示。
    pub fn detach_all_lsp(&mut self) {
        if self.lsp.take().is_none() {
            return;
        }
        self.recount_run_problems();
        if let Some(lines) = (self.text.rope()).and_then(|rope| self.inlays.remove(rope, None)) {
            self.inlays_changed(lines);
        }
    }

    /// 是否已有服务器在跟踪此文档的编辑。
    pub fn lsp_attached(&self) -> bool {
        self.lsp.is_some()
    }

    /// 服务器 `server` 是否在跟踪此文档的编辑。
    pub fn lsp_attached_to(&self, server: u64) -> bool {
        (self.lsp.as_ref()).is_some_and(|lsp| lsp.links.iter().any(|link| link.server == server))
    }

    /// 取走服务器 `server` 截至当前版本的改动。需要发送全文时返回当前文本的快照。
    pub fn drain_lsp_changes(&mut self, server: u64) -> Option<DocumentChanges> {
        let link = self.lsp.as_mut()?.link_mut(server)?;
        if std::mem::take(&mut link.full) {
            self.text.rope().cloned().map(DocumentChanges::Full)
        } else if link.pending.is_empty() {
            None
        } else {
            Some(DocumentChanges::Incremental(std::mem::take(
                &mut link.pending,
            )))
        }
    }

    /// 文本从磁盘重读或追加后，清除旧诊断、未启用代码范围、增量改动、内联提示和颜色色块，
    /// 按各服务器的同步方式安排全文。
    ///
    /// 换入的内容不再符合接入条件时解除跟踪。
    pub(super) fn reset_lsp_text(&mut self) {
        self.inlays = Inlays::default();
        self.swatch_scan = Default::default();
        if self.lsp.is_none() {
            return;
        }
        if !self.supports_lsp() {
            self.detach_all_lsp();
        } else if let Some(lsp) = &mut self.lsp {
            for link in &mut lsp.links {
                link.pending.clear();
                link.full = link.sync != SyncKind::None;
                link.result_id = None;
            }
            lsp.diagnostics = Diagnostics::default();
            lsp.inactive = RangeIndex::default();
            lsp.problems.take();
            self.recount_run_problems();
        }
    }

    /// 替换服务器 `server` 报告的未启用代码范围。版本不符或服务器未跟踪此文档时返回 `false`。
    pub fn set_inactive_regions(
        &mut self,
        server: u64,
        revision: u64,
        regions: Vec<winc_lsp::Range>,
    ) -> bool {
        if revision != self.revision {
            return false;
        }
        let (Some(lsp), Some(text)) = (&mut self.lsp, self.text.rope()) else {
            return false;
        };
        let Some(encoding) = lsp.link_mut(server).map(|link| link.encoding) else {
            return false;
        };
        let items = regions.into_iter().filter_map(|region| {
            let range = encoding.char_range(text, region)?;
            (!range.is_empty()).then_some((range, ()))
        });
        lsp.inactive.replace(server, items.collect());
        true
    }

    /// 按起点升序返回与字符范围 `span` 相交的未启用代码范围。
    pub fn inactive_regions(&self, span: Range<usize>) -> impl Iterator<Item = Range<usize>> {
        self.lsp.iter().flat_map(move |lsp| {
            lsp.inactive
                .intersect(span.start, span.end, false)
                .map(|(range, ())| range)
        })
    }

    /// 安装服务器 `server` 发布的、与指定编辑器版本对应的诊断，替换它此前发布的诊断，拉取的诊断和
    /// 其他服务器的诊断保留。版本落后或该服务器未跟踪此文档时返回 `false`。
    ///
    /// 调用方根据服务器的文档版本确定编辑器版本。未带版本的诊断以最近发送的文本版本为准。
    pub fn set_lsp_diagnostics(
        &mut self,
        server: u64,
        revision: u64,
        items: Vec<Diagnostic>,
    ) -> bool {
        self.install_diagnostics(server, server, revision, items)
    }

    /// 以服务器 `server` 的完整拉取结果替换它此前拉取的诊断并记下结果标识，发布的诊断保留。返回值
    /// 同 [`Document::set_lsp_diagnostics`]。
    ///
    /// 两类结果分开保存：有的服务器同时使用两种方式，各自给出不同的一部分。
    pub fn set_pulled_diagnostics(
        &mut self,
        server: u64,
        revision: u64,
        result_id: Option<String>,
        items: Vec<Diagnostic>,
    ) -> bool {
        let installed = self.install_diagnostics(server, server | PULLED, revision, items);
        if installed {
            self.keep_pulled_diagnostics(server, result_id);
        }
        installed
    }

    /// 返回服务器 `server` 现有拉取诊断的结果标识。
    pub fn pulled_result_id(&self, server: u64) -> Option<&str> {
        let links = &self.lsp.as_ref()?.links;
        let link = links.iter().find(|link| link.server == server)?;
        link.result_id.as_deref()
    }

    /// 服务器 `server` 的拉取结果未变：保留现有诊断，记下新的结果标识。
    pub fn keep_pulled_diagnostics(&mut self, server: u64, result_id: Option<String>) {
        if let Some(link) = self.lsp.as_mut().and_then(|lsp| lsp.link_mut(server)) {
            link.result_id = result_id;
        }
    }

    /// 把服务器 `server` 按版本 `revision` 给出的 `items` 装入索引中的来源 `source`。
    fn install_diagnostics(
        &mut self,
        server: u64,
        source: u64,
        revision: u64,
        items: Vec<Diagnostic>,
    ) -> bool {
        if revision != self.revision {
            return false;
        }
        let (Some(lsp), Some(text)) = (&mut self.lsp, self.text.rope()) else {
            return false;
        };
        let Some(encoding) = lsp.link_mut(server).map(|link| link.encoding) else {
            return false;
        };
        let items = items.into_iter().filter_map(|item| {
            let range = encoding.char_range(text, item.range)?;
            Some((range, item))
        });
        lsp.diagnostics.replace(source, items.collect());
        lsp.problems.take();
        self.recount_run_problems();
        true
    }

    /// 以 `inlays` 替换服务器 `server` 在 `lines` 行范围（从 0 起，末端不含）内的内联提示，范围外
    /// 的提示保留。编辑器版本不是 `revision` 或该服务器未跟踪此文档时返回 `false`。
    ///
    /// 提示有变化时按新的显示宽度重新断开所在的行。
    pub fn set_inlays(
        &mut self,
        server: u64,
        revision: u64,
        lines: Range<usize>,
        inlays: Vec<Inlay>,
    ) -> bool {
        if revision != self.revision || !self.lsp_attached_to(server) {
            return false;
        }
        let Some(rope) = self.text.rope() else {
            return false;
        };
        let inlays = (inlays.into_iter())
            .map(|inlay| Inlay { revision, ..inlay })
            .collect();
        if let Some(changed) = self.inlays.replace(rope, server, lines, inlays) {
            self.inlays_changed(changed);
        }
        true
    }

    /// 清除服务器 `server`（`None` 为全部服务器）的内联提示，例如关闭内联提示时。
    pub fn clear_inlays(&mut self, server: Option<u64>) {
        let Some(rope) = self.text.rope() else {
            return;
        };
        if let Some(lines) = self.inlays.remove(rope, server) {
            self.inlays_changed(lines);
        }
    }

    /// 以服务器补充了说明和位置的 `hint` 更新第 `line` 行第 `nth` 条内联提示（序号同
    /// [`Document::inlays`]）；提示已不存在或文字有变化时返回 `false`。
    pub fn resolve_inlay(&mut self, line: usize, nth: usize, hint: winc_lsp::InlayHint) -> bool {
        self.inlays.resolve(line, nth, hint)
    }

    /// 返回第 `line` 行内联提示和颜色色块占用的虚拟宽度。
    pub fn inlay_gaps(&self, line: usize) -> Gaps<'_> {
        self.inlays.gaps(line)
    }

    /// 按位置依次返回第 `lines` 行范围内的内联提示及其（行号，行内列）。
    pub fn inlays(&self, lines: Range<usize>) -> impl Iterator<Item = (&Inlay, (usize, usize))> {
        self.inlays.within(lines)
    }

    /// 返回内联提示和颜色色块的变化计数：每变化一次加 1。
    pub fn inlay_epoch(&self) -> u64 {
        self.inlay_epoch
    }

    /// 内联提示或颜色色块有变化：重新断开 `lines` 范围内的行，缓存的行宽随版本号之外的显示变化
    /// 失效。
    pub(super) fn inlays_changed(&mut self, lines: Range<usize>) {
        let inlays = Some(&self.inlays);
        let last = lines.end.saturating_sub(1).max(lines.start);
        (self.parked).edit_wraps(&self.text, (lines.start, last, last), (&self.whole, inlays));
        (self.folds).rewrap_lines(&self.text, lines, &self.whole, inlays);
        self.invalidate_pending_wrap();
        self.inlay_epoch += 1;
    }

    /// 返回服务器诊断中错误和警告起点所在的行。未跟踪此文档时返回 `None`。
    ///
    /// 结果在诊断更新或编辑改变行的划分后的首次调用时重新统计，耗时与诊断数成正比；
    /// 其余调用直接返回缓存。
    pub fn lsp_problem_lines(&self) -> Option<&ProblemLines> {
        let lsp = self.lsp.as_ref()?;
        let text = self.text.rope()?;
        Some(lsp.problems.get_or_init(|| {
            ProblemLines::collect(text, lsp.diagnostics.intersect(0, text.len_chars(), true))
        }))
    }

    /// 返回与可见行范围相交的服务器诊断，按字符起点排序。行范围从 0 起，末端不含。
    ///
    /// 只含语言服务器发布的诊断，供需要发回服务器的请求使用。显示和导航使用
    /// [`Document::diagnostics`]。
    pub fn lsp_diagnostics(
        &self,
        lines: Range<usize>,
    ) -> impl Iterator<Item = (Range<usize>, &Diagnostic)> {
        let visible =
            (self.lsp.as_ref().and(self.text.rope())).and_then(|text| char_span(text, &lines));
        self.lsp.iter().flat_map(move |lsp| {
            visible
                .into_iter()
                .flat_map(move |(start, end, eof)| lsp.diagnostics.intersect(start, end, eof))
        })
    }
}

#[cfg(test)]
mod tests;
