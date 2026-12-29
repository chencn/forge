//! 含换行符的纯文本查询：逐行比较各段（见 [`Pieces`]），按时间片推进，不连接整篇文本。
//!
//! 一处匹配从第 `i` 行的末尾部分开始，结束于第 `i + span` 行的开头部分。逐行前进时记下尚未
//! 比较完的候选，每行最多产生一个候选，同时进行的候选不超过 `span` 个。

use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use winc_core::Lines;
use winc_search::{MatchCursor, Pieces, count_chars};

use super::{CHECKPOINT_INTERVAL, CLOCK_BYTES, CLOCK_INTERVAL, Checkpoint, MAX_MATCHES};
use super::{Resume, Search};

/// 尚未比较完的候选匹配。
#[derive(Debug, Clone, Copy)]
pub(super) struct Candidate {
    /// 起点所在的行号（从 0 起）。
    line: usize,
    /// 起点在该行内的字节偏移。
    byte: usize,
    /// 起点的位置（字符偏移）。
    pos: usize,
    /// 下一行要比较的段的下标（1 到 `span`）。
    next: usize,
}

impl Search {
    /// 从断点 `from` 起逐行查找含换行符的纯文本查询，最多耗时 `slice`。
    ///
    /// 暂停时断点是最早的未完成候选的起点，各候选留在 `candidates` 中，下次从还没有比较的一行
    /// 继续，不重新比较。
    pub(super) fn scan_pieces(&mut self, text: &impl Lines, from: Resume, slice: Duration) {
        // 记录匹配需要可变地借用 `self`，查找期间先取出匹配器。
        let Some(matcher) = self.matcher.take() else {
            return;
        };
        if let Some(pieces) = matcher.pieces() {
            self.scan_pieces_with(pieces, text, from, slice);
        }
        self.matcher = Some(matcher);
    }

    fn scan_pieces_with(
        &mut self,
        pieces: &Pieces,
        text: &impl Lines,
        from: Resume,
        slice: Duration,
    ) {
        let span = pieces.span();
        let started = Instant::now();
        // 上次检查时钟以来比较的行数（每个候选各计一次）和字节数。
        let (mut count, mut bytes) = (0, 0);
        let mut paused = None;
        let refilling = self.refilling;
        let mut pending = std::mem::take(&mut self.candidates);
        let first = pending.first().map_or(from.line, |c| c.line + c.next);
        text.visit_lines(first, usize::MAX, |index, start, line| {
            if count >= CLOCK_INTERVAL || bytes >= CLOCK_BYTES {
                (count, bytes) = (0, 0);
                if started.elapsed() >= slice {
                    paused = Some(match pending.first() {
                        Some(c) => Resume {
                            line: c.line,
                            pos: c.pos,
                            cursor: MatchCursor::default(),
                            byte: c.byte,
                        },
                        None => Resume {
                            line: index,
                            pos: start,
                            ..Resume::default()
                        },
                    });
                    return ControlFlow::Break(());
                }
            }
            count += 1 + pending.len();
            bytes += line.len();
            // 本行之内新的匹配不能早于的位置（字节偏移）：断点所在的行从断点起，上一处匹配在
            // 本行结束时从它的终点起。
            let mut floor = if index == from.line { from.byte } else { 0 };

            // 只有最早的候选可能在本行完成：各候选都要再经过 `span` 行，起点晚的完成得也晚。
            let mut flow = ControlFlow::Continue(());
            let mut kept = 0;
            for i in 0..pending.len() {
                let mut c = pending[i];
                if c.next < span {
                    if pieces.middle(c.next, line) {
                        c.next += 1;
                        pending[kept] = c;
                        kept += 1;
                    }
                    continue;
                }
                let Some(end) = pieces.last(line) else {
                    continue;
                };
                let end_pos = start + count_chars(&line.as_bytes()[..end]);
                floor = end;
                // 其余候选的起点都早于这一处的终点，与它重叠。
                kept = 0;
                flow = self.record_piece_match(c, (end_pos, index, end), refilling);
                break;
            }
            pending.truncate(kept);
            if flow.is_break() {
                return flow;
            }
            if let Some(byte) = pieces.first(line, floor) {
                pending.push(Candidate {
                    line: index,
                    byte,
                    pos: start + count_chars(&line.as_bytes()[..byte]),
                    next: 1,
                });
            }
            ControlFlow::Continue(())
        });
        if paused.is_some() {
            self.candidates = pending;
        }
        self.resume = paused;
    }

    /// 记下从候选 `c` 起、终点为 `(end_pos, end_line, end_byte)` 的一处匹配，规则同单行查找：
    /// 计数、检查点和窗口内的匹配。重新填充窗口已满时返回 `Break`。
    fn record_piece_match(
        &mut self,
        c: Candidate,
        (end_pos, end_line, end_byte): (usize, usize, usize),
        refilling: bool,
    ) -> ControlFlow<()> {
        let save = refilling || self.total < MAX_MATCHES;
        if !refilling && self.total.is_multiple_of(CHECKPOINT_INTERVAL) {
            self.checkpoints.push(Checkpoint {
                resume: Resume {
                    line: c.line,
                    pos: c.pos,
                    cursor: MatchCursor::default(),
                    byte: c.byte,
                },
                line_byte: 0,
            });
        }
        if save {
            self.matches.push((c.pos, end_pos));
            if !refilling {
                // 终点恰好在换行之后（末段为空）时，不计入终点所在的行。
                let last = if end_byte == 0 {
                    end_line - 1
                } else {
                    end_line
                };
                for line in c.line..=last {
                    if self.lines.last().is_none_or(|&l| l < line) {
                        self.lines.push(line);
                    }
                }
            }
        }
        if refilling {
            if self.matches.len() == MAX_MATCHES || self.base + self.matches.len() == self.total {
                return ControlFlow::Break(());
            }
        } else {
            self.total += 1;
        }
        ControlFlow::Continue(())
    }

    /// 返回 `ranges` 中仍恰好是匹配的位置及替换文字 `inserted`：在各位置所在的行上重新比较。
    pub(super) fn piece_edits(
        pieces: &Pieces,
        text: &impl Lines,
        ranges: &[(usize, usize)],
        inserted: &str,
    ) -> Vec<((usize, usize), String)> {
        let span = pieces.span();
        let content = |line: usize| text.line_content(line).slice().to_string();
        let mut edits = Vec::new();
        for &(start, end) in ranges {
            let line = text.line_of(start);
            if line + span >= text.line_count() {
                continue;
            }
            let first = content(line);
            let col = start - text.line_start(line);
            let byte = first
                .char_indices()
                .nth(col)
                .map_or(first.len(), |(b, _)| b);
            if pieces.first(&first, byte) != Some(byte) {
                continue;
            }
            if !(1..span).all(|i| pieces.middle(i, &content(line + i))) {
                continue;
            }
            let last = content(line + span);
            let Some(e) = pieces.last(&last) else {
                continue;
            };
            if text.line_start(line + span) + count_chars(&last.as_bytes()[..e]) == end {
                edits.push(((start, end), inserted.to_owned()));
            }
        }
        edits
    }
}
