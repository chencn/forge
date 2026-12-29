//! 语言服务器给出的折叠范围：保存最近一次应答，有应答时取代按缩进划分的范围。

use std::cmp::Reverse;
use std::rc::Rc;

use winc_core::Lines;
use winc_lsp::FoldingRange;

use crate::document::Document;
use crate::editing::scopes::FoldRange;

/// 一个服务器对某一版本文档的应答。
struct Answer {
    /// 给出范围的服务器标识。
    server: u64,
    /// 应答对应的编辑器版本。
    revision: u64,
    /// 已换算的范围，按开头行排序，开头行互不相同。
    ranges: Rc<[FoldRange]>,
    /// `ranges` 中最大的末行。
    max_end: usize,
    /// 文档行数减少后去掉末行越界的范围的结果，及其对应的行数。
    clamped: Option<(usize, Rc<[FoldRange]>)>,
}

/// 文档上的服务器折叠范围及请求记录。
#[derive(Default)]
pub(super) struct ServerFolds {
    /// 最近一次应答。
    answer: Option<Answer>,
    /// 最近一次发出请求时的编辑器版本。
    asked: Option<u64>,
}

impl ServerFolds {
    /// 服务器 `server` 的跟踪结束或重建：丢弃它的应答，并允许在当前版本上重新请求。
    pub(super) fn forget(&mut self, server: u64) {
        self.drop_answer(server);
        self.asked = None;
    }

    /// 丢弃服务器 `server` 的应答，返回是否有应答被丢弃。
    fn drop_answer(&mut self, server: u64) -> bool {
        let mine = self.answer.as_ref().is_some_and(|a| a.server == server);
        if mine {
            self.answer = None;
        }
        mine
    }
}

/// 把服务器的折叠范围换算为 [`FoldRange`]。
///
/// 一行或以内的范围和超出最后一行 `lines - 1` 的范围舍去。开头行相同的只留最外层的一个。
/// 嵌套层级按范围的包含关系计算，最外层为 1。
fn convert(lines: usize, given: &[FoldingRange]) -> Vec<FoldRange> {
    let mut spans: Vec<(usize, usize)> = (given.iter())
        .map(|r| (r.start_line, r.end_line))
        .filter(|&(start, end)| start < end && end < lines)
        .collect();
    spans.sort_by_key(|&(start, end)| (start, Reverse(end)));
    spans.dedup_by_key(|span| span.0);
    // 包住当前范围的各范围的末行，从外到内。
    let mut open: Vec<usize> = Vec::new();
    (spans.into_iter())
        .map(|(start, end)| {
            while open.last().is_some_and(|&outer| outer < end) {
                open.pop();
            }
            open.push(end);
            FoldRange {
                start,
                end,
                level: open.len(),
            }
        })
        .collect()
}

impl Document {
    /// 是否应当向服务器请求当前版本的折叠范围：文档可以折叠、已有服务器跟踪，当前版本既没有应答
    /// 也没有请求过。
    pub fn wants_lsp_folds(&self) -> bool {
        let Some(lsp) = &self.lsp else { return false };
        self.can_fold()
            && self.lsp_attached()
            && !self.in_provisional()
            && lsp.folds.asked != Some(self.revision)
            && lsp
                .folds
                .answer
                .as_ref()
                .is_none_or(|a| a.revision != self.revision)
    }

    /// 记下已在当前版本上请求过折叠范围。请求失败时不再重复，直到下一次修改。
    pub fn mark_lsp_folds_asked(&mut self) {
        let revision = self.revision;
        if let Some(lsp) = &mut self.lsp {
            lsp.folds.asked = Some(revision);
        }
    }

    /// 当前版本上的请求没有得到应答就被取消，允许再次请求。
    pub fn reset_lsp_folds_asked(&mut self) {
        if let Some(lsp) = &mut self.lsp {
            lsp.folds.asked = None;
        }
    }

    /// 装入服务器 `server` 按版本 `revision` 给出的折叠范围，取代上一次的应答。版本落后、该服务器
    /// 未跟踪此文档或文档不能折叠时返回 `false`。
    ///
    /// 已折叠的块按位置记录，不受新范围影响。应答在下一次应答到达、请求失败或服务器解除跟踪之前
    /// 一直使用，编辑造成的行号偏差只舍去末行越界的范围。
    pub fn set_lsp_folds(&mut self, server: u64, revision: u64, given: &[FoldingRange]) -> bool {
        if revision != self.revision || !self.can_fold() || !self.lsp_attached_to(server) {
            return false;
        }
        let found = convert(self.text.line_count(), given);
        let Some(lsp) = &mut self.lsp else {
            return false;
        };
        lsp.folds.answer = Some(Answer {
            server,
            revision,
            max_end: found.iter().map(|r| r.end).max().unwrap_or(0),
            ranges: found.into(),
            clamped: None,
        });
        true
    }

    /// 服务器 `server` 的折叠请求失败：丢弃它的应答，改用按缩进划分的范围。
    pub fn drop_lsp_folds(&mut self, server: u64) {
        if let Some(lsp) = &mut self.lsp {
            lsp.folds.drop_answer(server);
        }
    }

    /// 返回服务器最近一次应答的折叠范围，没有应答时返回 `None`。末行已超出文档的范围不含在内。
    pub(crate) fn lsp_fold_ranges(&mut self) -> Option<Rc<[FoldRange]>> {
        let lines = self.text.line_count();
        let answer = self.lsp.as_mut()?.folds.answer.as_mut()?;
        if answer.max_end < lines {
            return Some(Rc::clone(&answer.ranges));
        }
        if let Some((at, kept)) = &answer.clamped
            && *at == lines
        {
            return Some(Rc::clone(kept));
        }
        let kept: Rc<[FoldRange]> = (answer.ranges.iter())
            .filter(|r| r.end < lines)
            .copied()
            .collect();
        answer.clamped = Some((lines, Rc::clone(&kept)));
        Some(kept)
    }
}
