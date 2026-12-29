//! 后退、前进：记录光标去过的位置。
//!
//! 记录的内容是一串位置和当前所在的一项。光标在同一个文件内移动不远（打字、上下移动几行）时，
//! 只把当前项更新为新位置；换了文件，或一次跳出超过 [`FAR`] 行（转到定义、转到行、点击很远的位置、
//! 查找跳到下一处）时，才在当前项之后添加新项，并丢弃其后可前进的项。
//! 编辑引起的光标移动（粘贴一大段、格式化）不算跳转。
//!
//! Markdown 预览中的跳转（链接、标题列表）只滚动，不移动光标，跳转前后的两项各记下预览的阅读
//! 位置。普通的滚动不添加新项。

use std::path::{Path, PathBuf};

use winc_core::text::Lines;
use winc_editor::DocumentId;

use super::*;
use crate::app::preview::markdown::shown_area;

/// 最多记录的位置个数（个，取自调参）；超出时丢弃最早的一个。
const LIMIT: usize = 50;

/// 同一个文件内，光标一次移动、预览一次滚动超过多少行才算跳转（行，取自调参）。
pub(in crate::app) const FAR: usize = 10;

/// 去过的一个位置，按行列而不是字符偏移记录：前面的行被修改后，回来时仍大致在原处。
#[derive(Debug, Clone, PartialEq)]
struct Spot {
    /// 文档的编号。
    id: DocumentId,
    /// 标签关闭后据此重新打开；未命名的文档关闭后无法回到。
    path: Option<PathBuf>,
    /// 行号（从 0 起）。
    line: usize,
    /// 列号（从 0 起）。
    col: usize,
    /// 预览的阅读位置，即预览顶部对应的原文行号（小数）。只按光标回到该位置时为 `None`。
    view: Option<f32>,
}

/// 后退、前进使用的位置历史。
#[derive(Debug, Default)]
pub struct Navigation {
    /// 已记录的位置，按先后顺序排列。
    spots: Vec<Spot>,
    /// 当前所在项在 `spots` 中的下标。
    current: usize,
    /// 上一次观察时的当前文档及其版本号。
    ///
    /// 版本号变化说明光标是随编辑移动的。
    seen: Option<(DocumentId, u64)>,
    /// 上一次观察时的当前文档、光标位置（字符偏移）和版本号。
    ///
    /// 每处理完一批事件（包括鼠标移动）都观察一次，三者都没变时不再换算行列、复制路径。
    last: Option<(DocumentId, usize, u64)>,
    /// 上一次观察时预览的状态（文档、版本号、滚动位置、内容高度）和阅读位置，见
    /// [`App::track_reading`]。
    ///
    /// 状态没变时不再换算阅读位置。
    reading: Option<((DocumentId, u64, f32, f32), f32)>,
    /// 下一次观察到光标移动时，无论远近都算作跳转。
    forced: bool,
}

impl Navigation {
    /// 是否还能向前（`forward` 为 `true`）或向后移动一项。
    pub(in crate::app) fn can_go(&self, forward: bool) -> bool {
        if forward {
            self.current + 1 < self.spots.len()
        } else {
            self.current > 0
        }
    }

    /// 下一次观察到光标移动时，无论远近都添加新项；模态编辑层的跳转命令执行之前调用。
    pub(in crate::app) fn mark_jump(&mut self) {
        self.forced = true;
    }

    /// 清空全部历史。
    pub(in crate::app) fn clear(&mut self) {
        *self = Navigation::default();
    }

    /// 文件或目录从 `from` 移到 `to` 后，同步更新已记录的路径。
    pub(in crate::app) fn relocate(&mut self, from: &Path, to: &Path) {
        for spot in &mut self.spots {
            if let Some(path) = &mut spot.path
                && let Ok(rest) = path.strip_prefix(from)
            {
                *path = if rest.as_os_str().is_empty() {
                    to.to_path_buf()
                } else {
                    to.join(rest)
                };
            }
        }
    }

    /// 记录光标当前位于 `here`，文档版本号为 `revision`。
    ///
    /// 没有发生跳转时只更新当前项；发生跳转时在当前项之后添加新项，并丢弃其后的项。
    fn observe(&mut self, here: Spot, revision: u64) {
        let edited = self
            .seen
            .is_some_and(|(id, seen)| id == here.id && seen != revision);
        self.seen = Some((here.id, revision));

        let Some(current) = self.spots.get(self.current) else {
            self.spots.push(here);
            self.current = 0;
            return;
        };
        let moved = (current.line, current.col) != (here.line, here.col);
        let forced = std::mem::take(&mut self.forced) && moved;
        let left = current.id != here.id || forced;
        // 在预览中跳转后光标留在原处：点在阅读位置附近同样不算跳转。
        let near = |line: usize| line.abs_diff(here.line) <= FAR;
        let far = !near(current.line) && !current.view.is_some_and(|line| near(line as usize));
        if !left && (edited || !far) {
            // 光标移动后以光标为准。
            let view = current.view.filter(|_| !moved);
            self.spots[self.current] = Spot { view, ..here };
            return;
        }
        if left {
            self.leave();
        }
        self.push(here);
    }

    /// 在当前项之后添加 `spot` 并移到该项，丢弃其后可前进的项。
    fn push(&mut self, spot: Spot) {
        self.spots.truncate(self.current + 1);
        self.spots.push(spot);
        if self.spots.len() > LIMIT {
            self.spots.remove(0);
        }
        self.current = self.spots.len() - 1;
    }

    /// 离开当前项之前，把上一次观察到的阅读位置记入该项。
    fn leave(&mut self) {
        if let Some(((id, ..), line)) = self.reading {
            self.set_view(id, line);
        }
    }

    /// 当前项属于文档 `id` 时，把它的阅读位置设为 `line`（见 [`Spot::view`]）。
    pub(in crate::app) fn set_view(&mut self, id: DocumentId, line: f32) {
        if let Some(spot) = self.spots.get_mut(self.current).filter(|s| s.id == id) {
            spot.view = Some(line);
        }
    }
}

impl App {
    /// 把当前标签和光标位置记入后退、前进的历史，每处理完一批事件调用一次。
    ///
    /// 尚未读完的标签不记录。
    pub(in crate::app) fn track_navigation(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        // 正在读取或尚有待执行跳转的标签光标仍停在文件开头，此时不记录，避免后退先停在第一行。
        if doc.is_pending() || self.disk.loads.then.iter().any(|(id, _)| *id == doc.id) {
            return;
        }
        let key = (doc.id, doc.selection.head, doc.revision);
        let nav = &self.jumps.navigation;
        // 当前项仍是该文档、路径也没变（另存为不改版本号）：记下的就是现在的位置。
        let current = nav.spots.get(nav.current);
        if nav.last == Some(key) && current.is_some_and(|s| s.id == doc.id && s.path == doc.path) {
            // 光标没有移动：已标记的跳转没有发生。
            self.jumps.navigation.forced = false;
            self.track_reading();
            return;
        }
        self.jumps.navigation.last = Some(key);
        let (line, col) = doc.text().pos_to_line_col(doc.selection.head);
        let here = Spot {
            id: doc.id,
            path: doc.path.clone(),
            line,
            col,
            view: None,
        };
        let revision = doc.revision;
        self.jumps.navigation.observe(here, revision);
        self.track_reading();
    }

    /// 观察预览的阅读位置，离开当前项时记入该项（见 [`Navigation::leave`]）。
    ///
    /// 只看预览时总是观察。分栏时后退以源代码的光标为准，只有当前项来自预览中的跳转时才观察。
    fn track_reading(&mut self) {
        let nav = &self.jumps.navigation;
        let from_preview = (nav.spots.get(nav.current)).is_some_and(|s| s.view.is_some());
        let alone = shown_area(self).is_some_and(|a| a == self.layout.editor);
        let Some(doc) = self.editor.active().filter(|_| alone || from_preview) else {
            self.jumps.navigation.reading = None;
            return;
        };
        let md = &self.preview.markdown;
        let key = (doc.id, doc.revision, md.scroll(), md.height);
        if nav.reading.is_none_or(|(seen, _)| seen != key) {
            self.jumps.navigation.reading = self.markdown_top_line().map(|line| (key, line));
        }
    }

    /// 预览从原文第 `from` 行（小数）跳转之后调用：当前项记下跳转前的阅读位置，其后添加跳到的
    /// 位置。
    pub(in crate::app) fn record_preview_jump(&mut self, from: f32) {
        let view = self.markdown_top_line();
        let nav = &mut self.jumps.navigation;
        let Some(current) = nav.spots.get_mut(nav.current) else {
            return;
        };
        current.view = Some(from);
        let here = Spot {
            view,
            ..current.clone()
        };
        nav.push(here);
        nav.reading = None;
    }

    /// 是否有可后退（`forward` 为 `false`）或可前进的历史记录。
    pub(crate) fn can_navigate_history(&self, forward: bool) -> bool {
        self.can_log_navigate(forward) || self.jumps.navigation.can_go(forward)
    }

    /// 后退或前进：日志标签中先在选过的提交之间移动，否则按位置历史移动。
    pub(in crate::app) fn navigate_history(&mut self, forward: bool) {
        if !self.log_navigate(forward) {
            self.navigate(forward);
        }
    }

    /// 后退或前进一项（`forward` 为 `true` 时前进；macOS 上后退为 `⌃-`，前进为 `⌃⇧-`）。
    ///
    /// 目标标签已关闭时按路径重新打开；文件已不存在时跳过该项，继续向同一方向查找。
    pub(in crate::app) fn navigate(&mut self, forward: bool) {
        self.track_navigation();
        self.jumps.navigation.leave();

        while self.jumps.navigation.can_go(forward) {
            let target = if forward {
                self.jumps.navigation.current + 1
            } else {
                self.jumps.navigation.current - 1
            };
            let spot = self.jumps.navigation.spots[target].clone();

            if !self.show_spot(&spot) {
                self.jumps.navigation.spots.remove(target);
                if target < self.jumps.navigation.current {
                    self.jumps.navigation.current -= 1;
                }
                continue;
            }

            self.jumps.navigation.current = target;
            self.jumps.navigation.reading = None;
            if let Some(doc) = self.editor.active() {
                self.jumps.navigation.spots[target].id = doc.id;
                self.jumps.navigation.seen = Some((doc.id, doc.revision));
            }
            return;
        }
    }

    /// 显示近期跳转历史浮窗（借鉴 IDEA Recent Locations）：按最近顺序展示跳转过的文件名、
    /// 行号和该行内容预览，选中后直接跳转到对应位置。
    pub(in crate::app) fn list_jump_history(&mut self) {
        use crate::app::editor::definition::{Place, PlacesKind};

        self.track_navigation();
        let active_id = self.editor.active().map(|d| d.id);
        let mut seen: Vec<(Option<PathBuf>, usize)> = Vec::new();
        let mut items: Vec<Place> = Vec::new();

        for spot in self.jumps.navigation.spots.iter().rev() {
            let doc = self.editor.document(spot.id).or_else(|| {
                let path = spot.path.as_deref()?;
                self.editor
                    .documents
                    .iter()
                    .find(|d| d.path.as_deref() == Some(path))
            });
            let (path, relative) = match spot.path.as_deref() {
                Some(path) if doc.is_some() || self.may_be_file(path) => {
                    let rel = match self.editor.workspace.as_ref() {
                        Some(ws) => ws.labelled_path(path),
                        None => winc_editor::display_name(path).into_owned(),
                    };
                    (path.to_path_buf(), rel)
                }
                None if active_id == Some(spot.id) => {
                    let Some(doc) = doc else {
                        continue;
                    };
                    (PathBuf::new(), doc.name().into_owned())
                }
                _ => continue,
            };
            let key = (spot.path.clone(), spot.line);
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            let preview = doc
                .filter(|d| d.unsupported.is_none() && !d.is_pending())
                .map(|d| d.bookmark_preview(spot.line))
                .unwrap_or_default();
            items.push(Place {
                path,
                relative,
                line: spot.line,
                col: Some(spot.col),
                protocol_range: None,
                preview,
                marks: Vec::new(),
            });
        }

        if items.is_empty() {
            self.flash(winc_i18n::t!("editor-jump-history-none"));
            return;
        }
        self.show_places(PlacesKind::JumpHistory, String::new(), items);
        self.request_redraw();
    }

    /// 是否已回到 `spot`：切换到对应标签（已关闭则按路径重新打开），并把光标放回该位置。
    ///
    /// 目标行不在可见范围内时，滚动到该行位于可见区域顶部起约 1/3 处。记有阅读位置时滚动到该
    /// 位置。无法回到时返回 `false`。
    fn show_spot(&mut self, spot: &Spot) -> bool {
        let index = self.editor.index_of(spot.id).or_else(|| {
            let path = spot.path.as_ref()?;
            self.editor
                .documents
                .iter()
                .position(|d| d.path.as_ref() == Some(path))
        });

        match (index, &spot.path) {
            (Some(index), _) => self.activate_tab(index),
            (None, Some(path)) if self.may_be_file(path) => self.open_path(path),
            _ => return false,
        }
        if self.editor.active().is_none() {
            return false;
        }
        self.set_focus(Focus::Editor);

        // 标签还没读（刚重新打开、恢复现场后没去过）时，读好再放回光标（`loading.rs`）。
        let (line, col, view) = (spot.line, spot.col, spot.view);
        self.when_loaded(move |app| {
            if let Some(doc) = app.editor.active().filter(|d| d.edits_text()) {
                let pos = doc.text().line_col_to_pos(line, col);
                let line = doc.text().line_of(pos);
                app.scroll_to_line(line, 1.0 / 3.0, true);
                app.select(pos, pos);
                if view.is_none() {
                    app.reveal_in_preview(pos);
                }
            }
            if let Some(view) = view {
                app.restore_reading(view);
            }
        });
        true
    }
}
