//! 在后台分析未打开文件的搜索结果行。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use winc_core::Lines;
use winc_editor::Document;
use winc_syntax::Token;

use crate::app::{App, PICKER_ROW, UserEvent};

/// 后台已分析的文件及其查询代次。
type Done = (u64, PathBuf, Option<Vec<(usize, RowTokens)>>);

/// 搜索结果所用的原文着色范围。
pub(crate) struct RowTokens {
    pub(crate) indent: usize,
    pub(crate) tokens: Vec<Token>,
}

/// 搜索结果的着色数据及其后台任务。
pub(crate) struct RowStates {
    /// 各文件已分析的着色范围。
    states: HashMap<PathBuf, HashMap<usize, RowTokens>>,
    /// 已交给后台、尚未送回的文件。
    pending: HashSet<PathBuf>,
    /// 查询的代次：换了查询后加 1，之前交给后台的结果送回时丢弃。
    generation: u64,
    sender: mpsc::Sender<Done>,
    receiver: mpsc::Receiver<Done>,
}

impl Default for RowStates {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            states: HashMap::new(),
            pending: HashSet::new(),
            generation: 0,
            sender,
            receiver,
        }
    }
}

impl RowStates {
    /// 换了查询：丢掉推算好的状态，之后送回的旧结果不再采用。
    pub(super) fn reset(&mut self) {
        self.states.clear();
        self.pending.clear();
        self.generation += 1;
    }

    /// 返回 `path` 第 `line` 行的着色范围。
    pub(crate) fn tokens(&self, path: &Path, line: usize) -> Option<&RowTokens> {
        self.states.get(path)?.get(&line)
    }
}

impl App {
    /// 每帧调用：收下后台推算好的状态；列表中看得到的行属于没有打开、也还没推算过的文件时，交给
    /// 后台推算该文件中列出的各行。属于已打开的文件、文档尚未推算到时，由文档接着推算。
    pub(super) fn advance_row_states(&mut self, list_h: f32) {
        let rows = &mut self.search_dialog.rows;
        let mut received = false;
        while let Ok((generation, path, lines)) = rows.receiver.try_recv() {
            if generation == rows.generation {
                rows.pending.remove(&path);
                if let Some(lines) = lines {
                    rows.states.insert(path, lines.into_iter().collect());
                }
                received = true;
            }
        }
        if received {
            self.request_redraw();
        }

        let d = &self.search_dialog;
        let Some(places) = &d.places else {
            return;
        };
        let first = (d.scroll / PICKER_ROW).max(0.0) as usize;
        let shown = (list_h / PICKER_ROW).ceil() as usize + 1;
        let (mut wanted, mut opened): (Vec<PathBuf>, Vec<(PathBuf, usize)>) = Default::default();
        for &index in d.hits.iter().skip(first).take(shown) {
            let Some(place) = places.items.get(index) else {
                continue;
            };
            let path = &place.path;
            let open = (self.editor.documents.iter()).find(|doc| doc.path.as_ref() == Some(path));
            if open.is_some() {
                opened.push((path.clone(), place.line));
                continue;
            }
            let known = d.rows.states.contains_key(path) || d.rows.pending.contains(path);
            if !known && !wanted.contains(path) {
                wanted.push(path.clone());
            }
        }
        let jobs: Vec<(PathBuf, Vec<usize>)> = (wanted.into_iter())
            .map(|path| {
                let mut lines: Vec<usize> = (places.items.iter())
                    .filter(|place| place.path == path)
                    .map(|place| place.line)
                    .collect();
                lines.sort_unstable();
                lines.dedup();
                (path, lines)
            })
            .collect();
        // 文档从推算到的位置接着推算并缓存；一次用完预算时留到下一帧，每帧的耗时有上限。
        for (path, line) in opened {
            let open =
                (self.editor.documents.iter_mut()).find(|doc| doc.path.as_ref() == Some(&path));
            if open.is_some_and(|doc| !doc.prepare_highlight(line)) {
                self.request_redraw();
                break;
            }
        }
        for (path, lines) in jobs {
            let rows = &mut self.search_dialog.rows;
            rows.pending.insert(path.clone());
            let (sender, generation) = (rows.sender.clone(), rows.generation);
            let proxy = self.link.proxy.clone();
            winc_editor::background::spawn(move || {
                let states = row_states(&path, &lines);
                if sender.send((generation, path, states)).is_ok()
                    && let Some(proxy) = proxy
                {
                    let _ = proxy.send_event(UserEvent::Searched);
                }
            });
        }
    }
}

/// 以与编辑区相同的方式读取文件并分析指定行。
fn row_states(path: &Path, lines: &[usize]) -> Option<Vec<(usize, RowTokens)>> {
    let Ok(mut doc) = Document::read_search_preview(path) else {
        return Some(Vec::new());
    };
    let count = doc.text().line_count();
    if let Some(&line) = lines.first().filter(|&&line| line < count)
        && !doc.prepare_highlight(line)
    {
        return None;
    }
    Some(
        lines
            .iter()
            .copied()
            .filter(|&line| line < count)
            .map(|line| {
                let indent = indent(&doc, line);
                let mut tokens = Vec::new();
                doc.highlight_tokens(line, &mut tokens);
                (line, RowTokens { indent, tokens })
            })
            .collect(),
    )
}

/// 返回行首空白的字符数，最多检查着色所需的字符。
pub(crate) fn indent(doc: &Document, line: usize) -> usize {
    doc.text()
        .line_prefix(line, winc_core::text::MAX_LINE_BYTES)
        .slice()
        .chars()
        .take_while(|c| c.is_whitespace())
        .count()
}
