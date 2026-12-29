//! 只有已经投递到当前进程的版本才参与排版。失败时保留上一次可读的快照。

use super::*;
use winc_lsp::{Diagnostic, Position, Range, Severity};

/// 预览订阅与最近成功的排版结果。
pub(super) struct Live {
    /// 源文档编号。
    pub doc: DocumentId,
    /// 已进入进程写入队列的当前版本。
    pub delivered: Option<u64>,
    /// 最近一次已发出排版请求的版本和排版编号。
    pub attempted: Option<(u64, u64)>,
    /// 正在显示的快照对应的源版本。
    pub published: Option<u64>,
    /// 正在显示的快照对应的排版编号。
    layout_revision: u64,
    /// 当前版本的位置映射。
    pub map: mapping::Mapping,
    error: Option<Failure>,
}

impl Live {
    /// 错误栏代替首次加载提示。
    pub fn has_error(&self) -> bool {
        self.error.is_some()
    }

    /// 初始状态等待文档投递。
    pub fn new(doc: DocumentId) -> Self {
        Self {
            doc,
            delivered: None,
            attempted: None,
            published: None,
            layout_revision: 0,
            map: Default::default(),
            error: None,
        }
    }

    /// 退回到正在显示的快照，版本或排版编号仍有差异时重新请求。
    pub fn retry(&mut self) {
        self.attempted = self.published.map(|r| (r, self.layout_revision));
    }
}

struct Issue {
    item: Diagnostic,
    file: Option<place::FileRef>,
    label: String,
}

/// 错误栏及可滚动的诊断列表。
pub(super) struct Failure {
    pub(super) title: String,
    issues: Vec<Issue>,
    expanded: bool,
    first: usize,
}

pub(in crate::app::plugins::code) fn message(v: &Json) -> Option<String> {
    Some(
        v.get("message")?
            .as_str()?
            .chars()
            .take(1024)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect(),
    )
}

impl Failure {
    /// 无有效诊断时使用通用提示。
    pub fn generic() -> Self {
        Self {
            title: t!("plugin-view-failed").into(),
            issues: Vec::new(),
            expanded: false,
            first: 0,
        }
    }

    /// 限制诊断数量和每条消息的字符数。
    pub fn read(error: &Json) -> Self {
        let mut result = Self::generic();
        if let Some(title) = message(error) {
            result.title = title;
        }
        let Some(items) = error
            .get("data")
            .and_then(|d| d.get("diagnostics"))
            .and_then(Json::as_array)
        else {
            return result;
        };
        result.issues = items
            .iter()
            .take(100)
            .filter_map(|d| {
                let n = |field| {
                    messages::integer(d.get(field), 1., u32::MAX.into()).map(|n| n as usize - 1)
                };
                let start = Position {
                    line: n("line")?,
                    character: n("column")?,
                };
                let end = Position {
                    line: n("endLine").unwrap_or(start.line),
                    character: n("endColumn").unwrap_or(start.character),
                };
                let severity = match d.get("severity").and_then(Json::as_str) {
                    Some("warning") => Severity::Warning,
                    Some("info" | "information") => Severity::Information,
                    Some("hint") => Severity::Hint,
                    _ => Severity::Error,
                };
                let file = if ["path", "remote"]
                    .iter()
                    .all(|s| d.get(s).is_none_or(|v| v == &Json::Null))
                {
                    None
                } else {
                    Some(place::read_file_ref(d, "winc/viewLayout", None).ok()?)
                };
                let message = message(d)?;
                let label = format!("{}:{}  {message}", start.line + 1, start.character + 1);
                Some(Issue {
                    file,
                    label,
                    item: Diagnostic {
                        range: Range {
                            start,
                            end: end.max(start),
                        },
                        severity: Some(severity),
                        source: None,
                        message,
                        code: None,
                        tags: Default::default(),
                        data: None,
                    },
                })
            })
            .collect();
        result
    }
}

fn local(app: &App, doc: DocumentId, file: &place::FileRef) -> bool {
    let Some(d) = app.editor.active().filter(|d| d.id == doc).or_else(|| {
        app.editor
            .plugin_document_index(doc)
            .and_then(|i| app.editor.documents.get(i))
    }) else {
        return false;
    };
    match file {
        place::FileRef::Local(path) => d.path.as_deref() == Some(Path::new(path)),
        place::FileRef::Remote { .. } => app
            .code_reach(file)
            .ok()
            .is_some_and(|path| d.path.as_ref() == Some(&path)),
    }
}

impl Mount {
    fn diagnostics(&self, app: &mut App, items: &[Diagnostic]) {
        if let Some(l) = &self.live
            && let Some(i) = app.editor.plugin_document_index(l.doc)
        {
            app.editor.documents[i].set_plugin_diagnostics((1u64 << 62) | self.view, items);
            app.plugin_diagnostics_changed();
        }
    }

    /// 只撤回本视图登记的诊断。
    pub(super) fn clear_diagnostics(&mut self, app: &mut App) {
        if self.live.as_mut().is_some_and(|l| l.error.take().is_some()) {
            self.diagnostics(app, &[]);
        }
    }

    /// 当前文件的诊断同时显示在编辑区。
    pub(super) fn layout_error(&mut self, app: &mut App, mut error: Failure) {
        let Some(l) = &self.live else {
            self.failed = true;
            self.error = Some(Arc::from(error.title.as_str()));
            app.notify(NoticeKind::Error, error.title);
            return;
        };
        let mut items = Vec::new();
        for issue in &mut error.issues {
            if issue
                .file
                .as_ref()
                .is_none_or(|file| local(app, l.doc, file))
            {
                issue.file = None;
                let mut item = issue.item.clone();
                item.source = Some(self.plugin.to_string());
                items.push(item);
            }
        }
        self.diagnostics(app, &items);
        error.expanded = l.published.is_none();
        if let Some(revision) = l.published {
            error.title = t!(
                "plugin-preview-earlier",
                revision = revision.to_string(),
                message = error.title.as_str(),
                count = error.issues.len()
            );
        }
        if let Some(l) = &mut self.live {
            l.error = Some(error);
        }
    }

    /// 替换快照时清除旧文字的几何信息和选择范围，`next` 为新版本的页面。
    ///
    /// 尚未替换的旧画面继续保留，没有完整显示过的版本不会代替它。
    pub(super) fn publish(&mut self, app: &mut App, j: &Job, cache: &mut Cache, next: &Book) {
        self.clear_diagnostics(app);
        if self.live.is_none() {
            return;
        }
        if let Some(book) = &self.book {
            app.code_send(
                &self.plugin,
                "winc/releaseView",
                Json::object([
                    ("view", number(self.view)),
                    ("snapshot", number(self.snapshot)),
                ]),
            );
            for port in
                std::iter::once(&mut self.port).chain(self.parked.iter_mut().map(|p| &mut p.1))
            {
                let scene = std::mem::take(&mut port.scene);
                if let Some(old) = &mut port.fallback {
                    old.restart();
                } else if port.shown && scene.iter().any(|s| s.0.is_some()) {
                    port.fallback = Some(tiles::Held::new(scene, port));
                }
                // 未改变的页面的图块已经迁移到新版本，旧画面随之改用新的编号。
                let scene = port.fallback.iter_mut().flat_map(|old| &mut old.scene);
                for tile in scene.filter_map(|s| s.0.as_mut()) {
                    if tile.snapshot == self.snapshot
                        && let Some(index) = book.unchanged(next, tile.index)
                    {
                        (tile.snapshot, tile.index) = (j.snapshot, index);
                    }
                }
                port.visible.clear();
                port.link = None;
                port.jump = None;
                port.area.w = 0.;
            }
            cache.discard(|t| t.snapshot == self.snapshot && !self.holds(t));
        }
        if let Some(l) = &mut self.live {
            l.published = j.revision;
            l.layout_revision = j.layout_revision;
            l.map.reset();
        }
        self.snapshot = j.snapshot;
        self.raster = Raster::default();
        self.text = Default::default();
        self.visible.clear();
    }

    /// 按投递进度撤销过期排版和映射。
    pub(super) fn sync_live(
        &mut self,
        app: &mut App,
        jobs: &mut [Job],
        layers: &text::Layers,
        now: Instant,
        due: &mut impl FnMut(Instant),
    ) {
        let Some(l) = &self.live else { return };
        let doc = l.doc;
        let delivered = app.editor.plugin_document_index(doc).and_then(|i| {
            let d = app.editor.documents.get(i)?;
            let proc = app.plugins.as_ref()?.code.running.get(&*self.plugin)?;
            let f = proc.followed.get(&doc)?;
            (d.id == doc
                && d.plugin_attached(self.launch)
                && f.path == d.path
                && f.language == d.highlighter.language().id
                && f.sent.back()?.0 == d.revision
                && proc.opened.contains(&self.doc))
            .then_some(d.revision)
        });
        if delivered != l.delivered {
            self.clear_diagnostics(app);
            let Some(l) = &mut self.live else { return };
            self.failed = false;
            self.retry = None;
            l.delivered = delivered;
            l.retry();
            l.map.reset();
            for job in jobs.iter_mut().filter(|j| {
                j.view == self.view && !j.cancelled && matches!(j.kind, Kind::Layout | Kind::Map(_))
            }) {
                job.cancel(app, now);
            }
        }
        if delivered.is_none()
            && self.live.as_ref().is_some_and(|l| l.error.is_none())
            && app
                .plugins
                .as_ref()
                .is_some_and(|p| p.code.documents.denied(&self.plugin, doc))
        {
            self.layout_error(
                app,
                Failure {
                    title: t!("plugin-preview-denied").into(),
                    ..Failure::generic()
                },
            );
            app.request_redraw();
        }
        self.sync_mapping(app, layers, now, due);
    }
}

const ROW: f32 = 26.;
fn rows(area: Rect) -> usize {
    ((area.h / ROW) as usize).saturating_sub(1).min(100)
}

impl App {
    /// 错误栏只绘制视口内的诊断。
    pub(crate) fn preview_errors(
        &self,
        tab: DocumentId,
        id: &str,
        mut paint: impl FnMut(Rect, &str),
    ) {
        let Some(m) = self.views().and_then(|v| {
            v.mounts
                .iter()
                .find(|m| m.doc == tab && &*m.id == id && !m.retired)
        }) else {
            return;
        };
        let Some(error) = m.live.as_ref().and_then(|l| l.error.as_ref()) else {
            return;
        };
        let area = m.port.clip;
        let mut r = Rect::new(area.x, area.y, area.w, ROW);
        paint(r, &error.title);
        if error.expanded {
            for issue in error.issues.iter().skip(error.first).take(rows(area)) {
                r.y += ROW;
                paint(r, &issue.label);
            }
        }
    }

    /// 错误栏可展开，诊断只在对应的文档版本中响应点击。
    pub(in crate::app) fn preview_error_input(
        &mut self,
        tab: DocumentId,
        pos: (f32, f32),
        wheel: Option<f32>,
    ) -> bool {
        if self.preview_page() != Some(tab) {
            return false;
        }
        let Some(doc) = self.editor.active() else {
            return false;
        };
        let (id, revision) = (doc.id, doc.revision);
        let Some(v) = self.views_mut() else {
            return false;
        };
        let Some((m, l)) = v.mounts.iter_mut().find_map(|m| {
            if m.doc != tab || !m.port.shown || m.retired || !m.port.clip.contains(pos.0, pos.1) {
                return None;
            }
            let l = m.live.as_mut()?;
            (l.doc == id && l.delivered == Some(revision) && l.error.is_some())
                .then_some(((m.port.clip, m.plugin.clone()), l))
        }) else {
            return false;
        };
        let Some(e) = &mut l.error else { return false };
        let row = ((pos.1 - m.0.y) / ROW) as usize;
        let count = rows(m.0).min(e.issues.len());
        if row > 0 && (!e.expanded || row > count) {
            return false;
        }
        if let Some(dy) = wheel {
            if !e.expanded || count >= e.issues.len() {
                return false;
            }
            e.first = e
                .first
                .saturating_add_signed(-dy.signum() as isize)
                .min(e.issues.len() - count);
        } else if row == 0 {
            e.expanded = !e.expanded;
        } else if let Some(issue) = e.issues.get(e.first + row - 1) {
            let p = issue.item.range.start;
            let file = issue.file.clone();
            self.code_interacted(&m.1);
            self.jump_preview_location(&m.1, p.line, p.character, file.as_ref());
        }
        self.request_redraw();
        true
    }

    /// 当前文件直接定位，其他文件沿用插件的文件访问检查。
    pub(super) fn jump_preview_location(
        &mut self,
        plugin: &str,
        line: usize,
        col: usize,
        file: Option<&place::FileRef>,
    ) {
        if let Some(file) = file {
            if let Some(p) = &self.plugins {
                let receipt = p.code.source.capture();
                self.code_open_file(
                    plugin,
                    file,
                    (Some(line + 1), Some(col + 1)),
                    true,
                    (Instant::now(), &receipt),
                );
            }
        } else {
            if self.display_mode() == Some(winc_editor::PreviewMode::Preview) {
                self.choose_preview_mode(winc_editor::PreviewMode::Split);
            }
            self.focus_preview(false);
            self.jump_to(line, col, 0);
        }
    }
}
