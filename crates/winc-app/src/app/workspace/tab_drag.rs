//! 拖动标签调整顺序：被拖动的标签跟随鼠标横向移动，其边缘越过相邻标签的中线时与该标签交换位置，被换
//! 位的标签滑向新位置。
//!
//! 按在多选的标签上拖动时，选中的各个标签先靠拢到它两边，再作为一块一起移动。
//!
//! 标签栏放不下全部标签时，拖到两端会自动滚动。
//!
//! 拖出标签栏后标签回到原位，一张卡片跟随鼠标；松开后放进鼠标下的窗格或拆出新窗格（见
//! [`App::tab_drop_at`]），按着 `⌥` 松开时原窗格保留这些标签。未命名文档的标签拖到文件树中的
//! 目录上松开，在该目录中输入名字另存（见 [`App::start_save_entry`]）。

use std::time::Instant;

use super::*;
use crate::app::plugins::sidebar_pages::PageTabIcon;
use crate::app::workspace::files::TabGhost;

/// 判定为拖动的移动距离（逻辑像素）：按下后移动不足此距离时仍视为单击。
const THRESHOLD: f32 = 4.0;
/// 触发自动滚动的区域宽度（逻辑像素）：鼠标距标签栏左右两端不足此距离时开始滚动。
const EDGE: f32 = 32.0;
/// 鼠标离开标签栏超过该距离才算拖出了标签栏（逻辑像素，取自调参）。
const OUTSIDE: f32 = 8.0;
/// 鼠标贴着标签栏边缘（或在其外）时每帧的滚动量（逻辑像素，取自调参）。
///
/// 滚动量随鼠标向 [`EDGE`] 区域内侧移动而线性减小，到区域内侧边界时为 0。
const EDGE_SPEED: f32 = 10.0;

/// 被按住的标签的拖动状态。
#[derive(Debug, Clone, Copy)]
pub struct TabDrag {
    /// 被按住的标签对应的文档。
    id: DocumentId,
    /// 按下点到标签左边的距离（逻辑像素）。
    grab: f32,
    /// 按下时鼠标的位置（逻辑像素）。
    start: (f32, f32),
    /// 移动是否已超过 [`THRESHOLD`]，即是否已算作拖动。
    moving: bool,
    /// 是否拖出了标签栏。
    outside: bool,
    /// 按在多选的标签上：拖动时选中的各个标签一起移动；没有拖动就松开时只选这一个。
    grouped: bool,
}

/// 离开原位置的标签：从距新位置 `from` 处滑向新位置。
#[derive(Debug, Clone, Copy)]
pub struct TabSlide {
    /// 滑动的标签对应的文档。
    id: DocumentId,
    /// 起点相对新位置的横向偏移（逻辑像素），负值表示起点在新位置左侧。
    from: f32,
    pub(in crate::app) clock: Clock,
}

/// 关掉第 `index` 个标签以后，右边每个标签（按关掉前的下标）要从多远滑回来：它关掉前、关掉后
/// 在全部标签里的左边之差。
///
/// 关掉以后的宽度去掉这一个，`lock` 给出用鼠标关时锁定的下标和宽度（见 `TabBar::width_lock`），
/// 该下标的宽度改用锁定值。不动的不列出。
fn close_shifts(widths: &[f32], index: usize, lock: Option<(usize, f32)>) -> Vec<(usize, f32)> {
    let slot = |widths: &[f32], i: usize| -> f32 { widths[..i].iter().map(|w| w + TAB_GAP).sum() };
    let mut after = widths.to_vec();
    after.remove(index);
    if let Some((locked, width)) = lock
        && let Some(w) = after.get_mut(locked)
    {
        *w = width;
    }
    (index + 1..widths.len())
        .map(|old| (old, slot(widths, old) - slot(&after, old - 1)))
        .filter(|(_, from)| from.abs() > 0.5)
        .collect()
}

impl App {
    /// 处理在第 `index` 个标签上的按下（不含关闭按钮），`x` 为鼠标的横坐标。
    ///
    /// 切换到该标签并记录按住状态；横向移动超过 [`THRESHOLD`] 后才算拖动。按着 `⌘` 时把它加入
    /// 或移出选区，按着 `⇧` 时选到它（见 `App::toggle_tab_selected`、`App::select_tab_range`），
    /// 这两种不拖动。按在多选的标签上时保留选区，拖动时一起移动，没有拖动就松开时再只选它。
    pub(in crate::app) fn press_tab(&mut self, index: usize, (x, y): (f32, f32)) {
        if self.command_held() {
            self.toggle_tab_selected(index);
            return;
        }
        if self.pointer.modifiers.shift_key() {
            self.select_tab_range(index);
            return;
        }
        let Some(id) = self.editor.tabs().get(index).map(|d| d.id) else {
            return;
        };
        let grouped = self.tab_targets(index).nth(1).is_some();
        if !grouped {
            self.tabs.marked.clear();
            self.tabs.anchor = Some(id);
        }
        self.activate_tab(index);
        let Some(hit) = self.hits.tabs.iter().find(|h| h.index == index) else {
            return;
        };
        // 清除该标签上次松开后尚未结束的滑动，使本次拖动不再叠加旧的滑动偏移。
        self.tabs.slides.retain(|s| s.id != id);
        self.tabs.drag = Some(TabDrag {
            id,
            grab: x - hit.tab.x,
            start: (x, y),
            moving: false,
            outside: false,
            grouped,
        });
    }

    /// 处理按住标签时的鼠标移动。
    ///
    /// 移动超过 [`THRESHOLD`] 后进入拖动状态：在标签栏上按鼠标位置调整标签顺序，在其他位置记下
    /// 松开后放到哪里。
    pub(in crate::app) fn drag_tab(&mut self, (x, y): (f32, f32)) {
        let Some(drag) = &mut self.tabs.drag else {
            return;
        };
        let (dx, dy) = (x - drag.start.0, y - drag.start.1);
        if !drag.moving && dx.abs() < THRESHOLD && dy.abs() < THRESHOLD {
            return;
        }
        let gather = (!drag.moving && drag.grouped).then_some(drag.id);
        drag.moving = true;
        self.tabs.rename_pending = None;
        // 双击的第二下按住拖动时只是拖动标签，松开时不切换展开前台窗格。
        self.pointer.expand_tab = None;
        if let Some(id) = gather {
            self.gather_tab_group(id);
        }
        let outside = self.outside_tab_bar((x, y));
        let Some(drag) = &mut self.tabs.drag else {
            return;
        };
        drag.outside = outside;
        let drag = *drag;
        self.panes.drop = None;
        self.tabs.save_into = None;
        if outside {
            let docs = self.dragged_block(drag);
            self.tabs.save_into = self.tab_save_dir_at(&docs, (x, y));
            self.reveal_terminal_drag_panel(&docs);
            let copy = self.pointer.modifiers.alt_key()
                && docs
                    .iter()
                    .any(|id| self.editor.document(*id).is_some_and(|doc| !doc.terminal));
            self.panes.drop = self.tab_drop_at(&docs, (x, y), copy);
        } else {
            self.reorder_dragged_tab();
        }
        self.request_redraw();
    }

    /// `(x, y)` 是否离开了前台窗格的标签栏那一行：上下离开，或进了另一个窗格。左右拖过两端仍算
    /// 在标签栏里。
    fn outside_tab_bar(&self, (x, y): (f32, f32)) -> bool {
        let bar = self.layout.tabs;
        let other = self.pane_at(x, y).map(|r| r.id);
        y < bar.y - OUTSIDE
            || y > bar.bottom() + OUTSIDE
            // 左侧活动栏和侧栏与标签栏并排，文件树靠上的一行可能与标签栏上下重叠，
            // 不能只按纵坐标判断是否还在标签栏上。
            || x < self.layout.top_bar.x
            || other.is_some_and(|id| id != self.editor.panes.focused)
    }

    /// 是否正在拖动标签（已超过 [`THRESHOLD`]）。
    pub(in crate::app) fn tab_dragging(&self) -> bool {
        self.tabs.drag.is_some_and(|d| d.moving)
    }

    /// 拖出了标签栏的标签，按标签顺序；没有时为空。
    pub(crate) fn tabs_dragged_out(&self) -> Vec<DocumentId> {
        match self.tabs.drag {
            Some(drag) if drag.moving && drag.outside => self.dragged_block(drag),
            _ => Vec::new(),
        }
    }

    /// 拖出标签栏的 `docs` 在 (`x`, `y`) 松开时另存进的目录：只拖一个未命名的文档、鼠标在文件视图
    /// 的文件树上时为鼠标处的目录（见 [`App::tree_dir_at`]），否则为 `None`。
    fn tab_save_dir_at(&self, docs: &[DocumentId], (x, y): (f32, f32)) -> Option<PathBuf> {
        let [id] = docs else {
            return None;
        };
        let doc = self.editor.document(*id)?;
        let untitled = doc.path.is_none() && doc.title.is_none() && !doc.terminal;
        let files = self.panels.sidebar.view == SidebarView::Files;
        let tree = files && self.layout.sidebar.right() > 0.0;
        (untitled && tree && !self.reading_stdin(*id))
            .then(|| self.tree_dir_at(x, y))
            .flatten()
    }

    /// 结束拖动但不放到其他窗格（切到其他应用时收不到松开）。
    pub(in crate::app) fn cancel_tab_drag(&mut self) {
        self.panes.drop = None;
        self.tabs.save_into = None;
        self.tabs.drag = None;
        self.tabs.rename_pending = None;
        self.finish_terminal_drag_panel();
        self.request_redraw();
    }

    /// 处理鼠标松开：拖动中的标签从松开处滑回它在标签栏中的位置。
    ///
    /// 没有形成拖动（仍是单击）时不移动；按在多选的标签上时只选它。
    pub(in crate::app) fn release_tab(&mut self) {
        let rename = self.tabs.rename_pending.take();
        let Some(drag) = self.tabs.drag.take() else {
            return;
        };
        if !drag.moving {
            if drag.grouped {
                self.tabs.marked.clear();
                self.tabs.anchor = Some(drag.id);
                self.request_redraw();
            }
            if rename == Some(drag.id) {
                if self
                    .editor
                    .document(drag.id)
                    .is_some_and(|doc| doc.terminal)
                {
                    self.open_editor_terminal_rename(drag.id);
                } else if !drag.grouped {
                    self.open_tab_rename(drag.id);
                }
            }
            return;
        }
        if drag.outside {
            // 松开前才按下或放开 `⌥` 时，放置目标按松开时的重新计算。
            let docs = self.dragged_block(drag);
            let copy = self.pointer.modifiers.alt_key()
                && docs
                    .iter()
                    .any(|id| self.editor.document(*id).is_some_and(|doc| !doc.terminal));
            self.panes.drop = None;
            self.tabs.save_into = None;
            if let Some(dir) = self.tab_save_dir_at(&docs, self.pointer.mouse) {
                self.start_save_entry(drag.id, dir);
            } else if let Some((mut drop, _)) = self.editor_terminal_panel_drop(&docs) {
                for document in docs {
                    self.move_editor_terminal_tab_to_panel(document, drop);
                    drop = crate::app::terminal::groups::GroupDrop::Into {
                        group: self.terminal.group_at,
                        at: None,
                    };
                }
            } else if let Some((drop, _)) = self.tab_drop_at(&docs, self.pointer.mouse, copy) {
                self.drop_tabs(&docs, drag.id, drop, copy);
            }
            self.finish_terminal_drag_panel();
            self.request_redraw();
            return;
        }
        if let Some(index) = self.tab_index(drag.id) {
            let left = self.dragged_tab_left(index, drag.grab);
            let from = left - self.tab_slot(index);
            self.slide_tab(drag.id, from);
        }
        self.request_redraw();
    }

    /// 返回正在拖动的标签及其左边的横坐标；没有拖动时返回 `None`。
    ///
    /// 横坐标单位为逻辑像素，从第一个标签的左边起算。
    pub(crate) fn dragged_tab(&self) -> Option<(DocumentId, f32)> {
        let drag = self.tabs.drag.filter(|d| d.moving && !d.outside)?;
        let index = self.tab_index(drag.id)?;
        Some((drag.id, self.dragged_tab_left(index, drag.grab)))
    }

    /// 返回标签 `id` 当前相对目标位置的横向偏移（逻辑像素）；没有在滑动时为 0。
    pub(crate) fn tab_slide(&self, id: DocumentId) -> f32 {
        self.tabs
            .slides
            .iter()
            .find(|s| s.id == id)
            .map_or(0.0, |s| s.clock.between(s.from, 0.0))
    }

    /// 拖动到标签栏两端时自动滚动标签栏，返回下一次需要检查的时刻。
    ///
    /// 没有在拖动，或无需继续滚动时返回 `None`。
    pub(in crate::app) fn tab_drag_tick(&mut self, now: Instant) -> Option<Instant> {
        self.tabs.drag.filter(|d| d.moving && !d.outside)?;
        let view = self.tabs.view;
        let x = self.pointer.mouse.0;
        let push = if x < view.x + EDGE {
            x - (view.x + EDGE)
        } else if x > view.right() - EDGE {
            x - (view.right() - EDGE)
        } else {
            0.0
        };
        let max = self.tabs.max_scroll();
        let scroll =
            (self.tabs.scroll + push.clamp(-EDGE, EDGE) / EDGE * EDGE_SPEED).clamp(0.0, max);
        if scroll == self.tabs.scroll {
            return None;
        }
        self.tabs.scroll = scroll;
        // 标签栏滚动后，鼠标位置对应的内容位置改变，拖动的标签可能越过其他标签，需要重新排序。
        self.reorder_dragged_tab();
        self.request_redraw();
        Some(now + self.frame.frame_interval)
    }

    /// 返回第 `index` 个标签左边在内容中的横坐标（逻辑像素）。
    fn tab_slot(&self, index: usize) -> f32 {
        self.tabs.widths[..index].iter().map(|w| w + TAB_GAP).sum()
    }

    /// 返回拖动中的第 `index` 个标签左边在内容中的横坐标（逻辑像素）。
    ///
    /// 横坐标随鼠标移动，但限制在全部标签占据的范围和标签栏的可见范围之内。
    fn dragged_tab_left(&self, index: usize, grab: f32) -> f32 {
        let tabs = &self.tabs;
        let width = tabs.widths.get(index).copied().unwrap_or(0.0);
        let left = self.pointer.mouse.0 - grab - tabs.view.x + tabs.scroll;
        let low = tabs.scroll;
        let high = (tabs.content - TAB_GAP - width).min(tabs.scroll + tabs.view.w - width);
        left.min(high).max(low)
    }

    /// 和拖动的标签一起移动的各个标签（含它自己），按标签顺序：按在多选的标签上时是选中的各个，
    /// 否则只有它。
    fn dragged_block(&self, drag: TabDrag) -> Vec<DocumentId> {
        if drag.grouped
            && let Some(index) = self.tab_index(drag.id)
        {
            return self
                .tab_targets(index)
                .map(|i| self.editor.documents[i].id)
                .collect();
        }
        vec![drag.id]
    }

    /// 在标签栏内排序时，只有与按住的标签固定状态相同的选中项可以一起移动。
    /// 拖到其他窗格时仍使用完整选区。
    fn reorder_group(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        let docs = self.editor.tabs();
        let pinned = docs[index].is_pinned();
        self.tab_targets(index)
            .filter(move |&i| docs[i].is_pinned() == pinned)
    }

    /// 开始拖动多选的标签：选中的各个标签靠拢到被拖的标签 `id` 两边（原来在它左边的靠在左边，
    /// 右边的靠在右边，次序不变），挪了位置的从原处滑过去。
    fn gather_tab_group(&mut self, id: DocumentId) {
        if self.tabs.widths.len() != self.editor.tab_count() {
            return;
        }
        let Some(index) = self.tab_index(id) else {
            return;
        };
        let group: Vec<_> = self
            .reorder_group(index)
            .map(|i| self.editor.documents[i].id)
            .collect();
        if group.len() < 2 {
            return;
        }
        let before: Vec<(DocumentId, f32)> = (0..self.editor.tab_count())
            .map(|i| (self.editor.documents[i].id, self.tab_slot(i)))
            .collect();
        let mut order: Vec<DocumentId> = before
            .iter()
            .map(|&(d, _)| d)
            .filter(|d| *d == id || !group.contains(d))
            .collect();
        let Some(at) = order.iter().position(|d| *d == id) else {
            return;
        };
        order.splice(at..=at, group.iter().copied());

        for (target, want) in order.iter().enumerate() {
            let Some(current) = self.tab_index(*want) else {
                continue;
            };
            if current != target {
                self.editor.move_document(current, target);
                let width = self.tabs.widths.remove(current);
                self.tabs.widths.insert(target, width);
            }
        }
        for (other, slot) in before {
            if other == id {
                continue;
            }
            if let Some(index) = self.tab_index(other) {
                let from = slot - self.tab_slot(index);
                if from.abs() > 0.5 {
                    self.slide_tab(other, from);
                }
            }
        }
    }

    /// 按拖动标签的位置调整标签顺序。
    ///
    /// 一起拖动的各个标签（见 [`App::dragged_block`]）算作一块：向右拖动时，这一块的右边越过
    /// 右侧相邻标签的中线；向左拖动时，左边越过左侧相邻标签的中线。越过后该标签换到这一块的
    /// 另一边，一次调用可以连续换多个。换过之后需要反向越过新相邻标签的中线才会换回，因此在
    /// 中线附近不会来回跳动。
    fn reorder_dragged_tab(&mut self) {
        let Some(drag) = self.tabs.drag else {
            return;
        };
        let Some(index) = self.tab_index(drag.id) else {
            // 拖动过程中该标签已被关闭。
            self.tabs.drag = None;
            return;
        };
        // `widths` 尚未按当前标签重新生成（刚打开或关闭了其他标签），待下次绘制之后再计算。
        if self.tabs.widths.len() != self.editor.tab_count() {
            return;
        }

        let pinned = self.editor.documents[index].is_pinned();
        let mut lo = index;
        let mut hi = index;
        if drag.grouped {
            let mut group = self.reorder_group(index);
            // 拖动期间选区或文档可能变化，只有仍连续时才整组移动。
            if let Some(first) = group.next() {
                let (last, count) = group.fold((first, 1), |(_, n), at| (at, n + 1));
                if last - first + 1 == count {
                    (lo, hi) = (first, last);
                }
            }
        }
        let span = |tabs: &TabBar, from: usize, to: usize| -> f32 {
            tabs.widths[from..to].iter().map(|w| w + TAB_GAP).sum()
        };
        let left = self.dragged_tab_left(index, drag.grab);
        let block_left = left - span(&self.tabs, lo, index);
        let block_right = left + span(&self.tabs, index, hi + 1) - TAB_GAP;
        let shift = span(&self.tabs, lo, hi + 1);
        loop {
            let (from, to, offset) = if lo > 0 && block_left < self.tab_center(lo - 1) {
                (lo - 1, hi, -shift)
            } else if hi + 1 < self.tabs.widths.len() && block_right > self.tab_center(hi + 1) {
                (hi + 1, lo, shift)
            } else {
                break;
            };
            // 固定的标签不越过未固定的标签，反之亦然。
            if self.editor.documents[from].is_pinned() != pinned {
                break;
            }
            // 被换位的标签从这一块原来的另一边滑向新位置，起点偏移为这一块的宽度。
            let other = self.editor.documents[from].id;
            self.editor.move_document(from, to);
            let width = self.tabs.widths.remove(from);
            self.tabs.widths.insert(to, width);
            self.slide_tab(other, offset);
            if from < lo {
                (lo, hi) = (lo - 1, hi - 1);
            } else {
                (lo, hi) = (lo + 1, hi + 1);
            }
        }
    }

    fn tab_center(&self, index: usize) -> f32 {
        self.tab_slot(index) + self.tabs.widths[index] / 2.0
    }

    /// 即将关闭第 `index` 个标签：标签内容先在原位淡出（`TabGhost`），之后宽度收起，右侧的标签
    /// 从原位置滑到关闭后的位置（与拖动时让位使用同一种滑动）。
    ///
    /// 在真正从文档列表里删掉之前调用。
    ///
    /// 新位置按关掉以后的宽度计算：用鼠标关闭时，紧邻的标签暂用被关标签的宽度（`width_lock`），
    /// 该标签不动，再往右的标签仍然滑过来。没有窗口、动态效果关闭时不做动画。
    pub(in crate::app) fn animate_tab_close(&mut self, index: usize) {
        if let Some(fade) = self.clock(EXIT_FADE) {
            self.animate_tab_close_with(index, fade);
        }
    }

    /// 同 [`App::animate_tab_close`]，内容淡出按给定的时钟 `fade` 计时，宽度收起与右侧标签的滑动
    /// 在 `fade` 结束后开始。测试中使用固定时刻的时钟。
    pub(in crate::app) fn animate_tab_close_with(&mut self, index: usize, fade: Clock) {
        let clock = fade.then(TAB_SLIDE);
        let widths = self.tabs.widths.clone();
        if index >= widths.len() || widths.len() != self.editor.tab_count() {
            return;
        }
        let doc = &self.editor.documents[index];
        let slot =
            |widths: &[f32], i: usize| -> f32 { widths[..i].iter().map(|w| w + TAB_GAP).sum() };
        let name = doc.name().into_owned();
        let (icon, page) = if crate::app::plugins::page_input::is_page(doc) {
            match self.page_tab_icon(doc) {
                PageTabIcon::File(file) => (file.to_owned(), None),
                PageTabIcon::Symbol(symbol) => (String::new(), Some(symbol)),
            }
        } else {
            let icon = doc
                .diff
                .as_deref()
                .and_then(|v| v.disk_path())
                .and_then(|p| p.file_name())
                .map_or_else(
                    || name.split(" · ").next().unwrap_or(&name).to_owned(),
                    |n| n.to_string_lossy().into_owned(),
                );
            (icon, None)
        };
        self.tabs.closing.push(TabGhost {
            left: slot(&widths, index),
            width: widths[index],
            name,
            icon,
            log: doc.log.is_some(),
            terminal: doc.terminal,
            run_pane: doc.run_pane,
            page,
            active: self.editor.active == Some(index),
            fade,
            clock,
        });
        let moved: Vec<(DocumentId, f32)> = close_shifts(&widths, index, self.tabs.width_lock)
            .into_iter()
            .map(|(old, from)| (self.editor.documents[old].id, from))
            .collect();
        for (id, from) in moved {
            self.tabs.slides.retain(|s| s.id != id);
            self.tabs.slides.push(TabSlide {
                id,
                from: from + self.tab_slide(id),
                clock,
            });
        }
    }

    /// 绘制标签栏前调用：和上一帧比，正好多出一个标签（新建、打开文件、打开差异、日志……）时，
    /// 它从零宽过渡到原来的宽度并淡入，右边的标签和新建按钮跟着让开（`tab_grow`）。
    ///
    /// 一次多出多个标签（启动时恢复现场、切换目录）、第一次画、动态效果关闭时不做，直接到位。
    pub(crate) fn note_opened_tabs(&mut self) {
        let ids: Vec<DocumentId> = self.editor.tabs().iter().map(|d| d.id).collect();
        if let Some(known) = &self.tabs.known {
            let new: Vec<DocumentId> = ids
                .iter()
                .filter(|id| !known.contains(id))
                .copied()
                .collect();
            if let [id] = new[..]
                && let Some(clock) = self.clock(TAB_SLIDE)
            {
                self.tabs.opening.retain(|(o, _)| *o != id);
                self.tabs.opening.push((id, clock));
            }
        }
        self.tabs.opening.retain(|(id, _)| ids.contains(id));
        self.tabs.known = Some(ids);
    }

    /// 标签 `id` 展开的程度（0 到 1）：刚打开时从 0 过渡到 1，其余的标签一直是 1。
    pub(crate) fn tab_grow(&self, id: DocumentId) -> f32 {
        self.tabs
            .opening
            .iter()
            .find(|(o, _)| *o == id)
            .map_or(1.0, |(_, c)| c.progress())
    }

    /// 让标签 `id` 从距新位置 `from`（逻辑像素）处滑向新位置。
    ///
    /// 已有未结束的滑动时，从该滑动当前的偏移处继续，位置不会突变。
    fn slide_tab(&mut self, id: DocumentId, from: f32) {
        let from = from + self.tab_slide(id);
        self.tabs.slides.retain(|s| s.id != id);
        if let Some(clock) = self.clock(TAB_SLIDE) {
            self.tabs.slides.push(TabSlide { id, from, clock });
        }
    }
}
