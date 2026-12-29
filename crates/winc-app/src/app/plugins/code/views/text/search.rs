//! 匹配和复制按逻辑页序在后台进行，每次只处理一页。

use super::*;
use std::ops::ControlFlow;
use std::sync::OnceLock;
use winc_editor::{COPY_LIMIT, MAX_MATCHES, TextSearch};

pub(in crate::app::plugins::code::views) struct CopyJob {
    pub index: usize,
    pub range: Selection,
    pub ticket: u64,
    pub result: String,
}

type Batch = Vec<(usize, usize)>;
type Pattern = (String, bool, bool, bool);

type MatchRange = std::cell::Cell<Option<(usize, usize, usize)>>;

pub(in crate::app::plugins::code::views) struct Query {
    key: Pattern,
    matcher: Option<Arc<TextSearch>>,
    page: usize,
    remaining: usize,
    matches: Vec<(usize, usize, usize)>,
    ranges: Box<[MatchRange]>,
    current: Option<usize>,
    jump: bool,
    incomplete: bool,
    invalid: bool,
    skip: usize,
}

impl Query {
    /// 达到保留上限时暂停获取后续页。
    pub fn needed(&self) -> Option<usize> {
        (self.remaining > 0 && self.matches.len() < MAX_MATCHES).then_some(self.page)
    }

    /// 查询字形覆盖的首个匹配是否为当前匹配。
    pub fn hit(&self, index: usize, g: &Glyph, cursor: &mut usize) -> Option<bool> {
        let slot = &self.ranges[index % self.ranges.len()];
        let (start, end) = match slot.get() {
            Some((page, a, b)) if page == index => (a, b),
            _ => {
                let a = self.matches.partition_point(|m| m.0 < index);
                let b = self.matches.partition_point(|m| m.0 <= index);
                slot.set(Some((index, a, b)));
                (a, b)
            }
        };
        if start == end {
            return None;
        }
        *cursor = (*cursor).clamp(start, end);
        let before = |&(i, _, b): &(usize, usize, usize)| (i, b) <= (index, g.start);
        if cursor
            .checked_sub(1)
            .and_then(|n| self.matches.get(n))
            .is_some_and(|m| !before(m))
            || self.matches.get(*cursor + 8).is_some_and(before)
        {
            *cursor = start + self.matches[start..end].partition_point(before);
        } else {
            while self.matches.get(*cursor).is_some_and(before) {
                *cursor += 1;
            }
        }
        let first = *cursor;
        let &(i, a, _) = self.matches.get(first)?;
        (i == index && a < g.end).then_some(self.current == Some(first))
    }

    fn advance(&mut self, batch: Batch, pages: usize) {
        let pos = self.matches.partition_point(|&(i, _, _)| i <= self.page);
        let len = batch.len();
        if len != 0 {
            self.ranges.fill(std::cell::Cell::new(None));
        }
        self.matches
            .splice(pos..pos, batch.into_iter().map(|(a, b)| (self.page, a, b)));
        if let Some(current) = &mut self.current {
            if *current >= pos {
                *current += len
            }
        } else if len > 0 {
            self.current = Some(pos);
            self.jump = true;
        }
        self.page = (self.page + 1) % pages;
        self.remaining -= 1;
        self.skip = 0;
    }
}

enum Output {
    Copy(Option<String>),
    Search(Option<(Arc<TextSearch>, Batch)>),
}

pub(in crate::app::plugins::code::views) struct Work {
    view: u64,
    ticket: u64,
    answer: Arc<OnceLock<Output>>,
}

impl Views {
    pub(in crate::app::plugins::code::views) fn advance_text(
        &mut self,
        app: &mut App,
        due: &mut impl FnMut(Instant),
    ) {
        if let Some(work) = self.work.take() {
            let Work {
                view,
                ticket,
                answer,
            } = work;
            match Arc::try_unwrap(answer) {
                Ok(slot) => {
                    if let Some(output) = slot.into_inner() {
                        self.finish_text(app, view, ticket, output)
                    }
                }
                Err(answer) => {
                    self.work = Some(Work {
                        view,
                        ticket,
                        answer,
                    });
                    due(Instant::now() + Duration::from_millis(20));
                    return;
                }
            }
        }
        self.queue_text(app, due)
    }

    fn finish_text(&mut self, app: &mut App, view: u64, ticket: u64, output: Output) {
        let Some(m) = self.mounts.iter_mut().find(|m| m.view == view) else {
            return;
        };
        let Some(book) = &m.book else { return };
        match output {
            Output::Copy(value) => {
                if !m.text.copy.as_ref().is_some_and(|c| c.ticket == ticket) {
                    return;
                }
                let Some(mut c) = m.text.copy.take() else {
                    return;
                };
                if !app.clipboard.is_current(ticket) {
                    return;
                }
                if let Some(value) = value {
                    if c.index == c.range.1.0 {
                        app.set_clipboard(value, false)
                    } else {
                        c.index += 1;
                        c.result = value;
                        m.text.copy = Some(c);
                    }
                } else {
                    app.notify(NoticeKind::Error, t!("plugin-view-copy"))
                }
            }
            Output::Search(batch) => {
                if ticket != m.text.search_id {
                    return;
                }
                let Some(q) = &mut m.text.query else { return };
                if let Some((matcher, results)) = batch {
                    q.matcher = Some(matcher);
                    q.advance(results, book.pages.len());
                } else {
                    q.invalid = true;
                    q.remaining = 0
                }
                app.request_redraw();
            }
        }
    }

    fn queue_text(&mut self, app: &mut App, due: &mut impl FnMut(Instant)) {
        for m in &mut self.mounts {
            let Some(book) = &m.book else { continue };
            if !m.shown {
                continue;
            }
            if let Some(q) = m.text.query.as_mut()
                && q.jump
                && let Some((i, start, _)) = q.current.and_then(|n| q.matches.get(n)).copied()
            {
                let layer = self.layers.items.get(&(m.snapshot, i)).map(|e| &e.1);
                if let Some(l) = layer.filter(|l| l.geometry) {
                    let at = l.glyphs.partition_point(|g| g.end <= start);
                    let (x, y) = l
                        .glyphs
                        .get(at)
                        .map_or((0., 0.), |g| (g.bounds.x, g.bounds.y));
                    m.port.jump = Some((i, x, y));
                    m.text.urgent = None;
                    q.jump = false;
                    app.request_redraw();
                } else if self.layers.deferred.contains(&(m.snapshot, i)) {
                    m.port.jump = Some((i, 0., 0.));
                    m.text.urgent = None;
                    q.jump = false;
                    app.request_redraw();
                } else if !m.text.unavailable.contains(&i) {
                    m.text.urgent = Some(i)
                } else {
                    q.jump = false;
                    m.text.urgent = None
                }
            }
            let ticket;
            let task: Box<dyn FnOnce() -> Output + Send>;
            if let Some(c) = &mut m.text.copy {
                if !app.clipboard.is_current(c.ticket) {
                    m.text.copy = None;
                    continue;
                }
                if m.text.unavailable.contains(&c.index) {
                    m.text.copy = None;
                    app.notify(NoticeKind::Error, t!("plugin-view-copy"));
                    continue;
                }
                let Some(l) = self
                    .layers
                    .items
                    .get(&(m.snapshot, c.index))
                    .map(|e| e.1.clone())
                else {
                    continue;
                };
                ticket = c.ticket;
                let (i, r, mut result) = (c.index, c.range, std::mem::take(&mut c.result));
                task = Box::new(move || {
                    Output::Copy(l.slice(i, r).and_then(|part| {
                        if i != r.0.0 {
                            result.push('\n')
                        }
                        if result.len() + part.len() > COPY_LIMIT as usize {
                            return None;
                        }
                        result.push_str(part);
                        Some(result)
                    }))
                });
            } else if let Some(q) = &mut m.text.query
                && let Some(i) = q.needed()
            {
                if m.text.unavailable.contains(&i) {
                    q.incomplete = true;
                    q.advance(Vec::new(), book.pages.len());
                    due(Instant::now());
                    continue;
                }
                let Some(l) = self.layers.items.get(&(m.snapshot, i)).map(|e| e.1.clone()) else {
                    continue;
                };
                ticket = m.text.search_id;
                let limit = MAX_MATCHES - q.matches.len();
                let compiled = q.matcher.clone();
                let key = compiled.is_none().then(|| q.key.clone());
                let skip = q.skip;
                task = Box::new(move || {
                    Output::Search((|| {
                        let matcher = if let Some(m) = compiled {
                            m
                        } else {
                            let (s, case, word, re) = key?;
                            Arc::new(TextSearch::new(&s, case, word, re).ok()?)
                        };
                        let mut batch = Vec::new();
                        matcher.visit(&l.raw, |a, b| {
                            let pos = |n: usize| l.offsets.partition_point(|&p| (p as usize) < n);
                            if pos(a) >= skip && a < b {
                                batch.push((pos(a), pos(b)))
                            }
                            if batch.len() >= limit {
                                ControlFlow::Break(())
                            } else {
                                ControlFlow::Continue(())
                            }
                        });
                        Some((matcher, batch))
                    })())
                });
            } else {
                continue;
            }
            let answer = Arc::new(OnceLock::new());
            self.work = Some(Work {
                view: m.view,
                ticket,
                answer: answer.clone(),
            });
            let proxy = app.link.proxy.clone();
            winc_editor::background::spawn(move || {
                let _ = answer.set(task());
                drop(answer);
                if let Some(proxy) = proxy {
                    let _ = proxy.send_event(crate::app::UserEvent::ImageReady);
                }
            });
            due(Instant::now() + Duration::from_millis(20));
            break;
        }
    }
}

impl App {
    /// 在当前只读文档内启动查找或移动到相邻匹配。
    pub(in crate::app) fn document_find(&mut self, step: Option<bool>) -> bool {
        let Some(doc) = self.keyboard_page() else {
            return false;
        };
        let Some(view) = self.active_view(doc) else {
            return false;
        };
        let s = &self.bars.search;
        let key = (s.query.clone(), s.case_sensitive, s.whole_word, s.regex);
        let open = self.bars.find.open;
        let Some(m) = self
            .views_mut()
            .and_then(|v| v.mounts.iter_mut().find(|m| m.view == view))
        else {
            return false;
        };
        let Some(book) = m.book.as_ref().filter(|book| book.text) else {
            return false;
        };
        if key.0.is_empty() || !open && step.is_none() {
            m.text.query = None;
            m.text.urgent = None;
        } else if let Some(q) = m.text.query.as_mut().filter(|q| q.key == key)
            && let Some(back) = step
        {
            let n = q.matches.len();
            if n != 0 {
                let i = q.current.unwrap_or(0);
                if !back && i + 1 == MAX_MATCHES {
                    let (page, _, end) = q.matches[i];
                    q.page = page;
                    q.skip = end;
                    q.remaining = book.pages.len();
                    q.current = None;
                    q.matches.clear();
                    q.ranges.fill(std::cell::Cell::new(None));
                    m.text.search_id = serial();
                } else {
                    q.current = Some(if back { (i + n - 1) % n } else { (i + 1) % n });
                    q.jump = true;
                }
            }
        } else {
            m.text.search_id = serial();
            m.text.query = Some(Query {
                key,
                matcher: None,
                page: m.port.first(book, m.port.area.y),
                remaining: book.pages.len(),
                matches: Vec::new(),
                ranges: vec![std::cell::Cell::new(None); 64].into_boxed_slice(),
                current: None,
                jump: false,
                incomplete: false,
                invalid: false,
                skip: 0,
            });
        }
        self.request_redraw();
        true
    }

    /// 返回文档匹配总数、当前序号、未完成标志、截断标志和查询错误标志。
    pub(crate) fn document_count(&self) -> Option<(usize, Option<usize>, bool, bool, bool)> {
        let view = self.active_view(self.keyboard_page()?)?;
        let q = self
            .views()?
            .mounts
            .iter()
            .find(|m| m.view == view)?
            .text
            .query
            .as_ref()?;
        Some((
            q.matches.len(),
            q.current,
            q.needed().is_some(),
            q.incomplete || q.matches.len() == MAX_MATCHES,
            q.invalid,
        ))
    }
}
