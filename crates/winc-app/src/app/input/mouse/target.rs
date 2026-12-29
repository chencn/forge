//! 鼠标位置的目标判断：点击与悬停共用的目标判断、悬停高亮和指针样式。

use super::*;
use crate::app::BarButtonId;
use crate::app::diff::DIFF_HSCROLL;
use crate::app::lsp::tip::TipCard;

impl App {
    /// 把顶栏当前的命中测试区域同步给窗口过程。
    ///
    /// 窗口过程只读取同步后的副本，不借用 [`App`]；系统拖动窗口的模态循环期间重入窗口过程时，
    /// 不会与应用状态的借用冲突。
    #[cfg(windows)]
    pub(crate) fn sync_window_input(&self) {
        if let Some(input) = &self.input.touch.window_input {
            input.update(self.window_hit_test());
        }
    }

    /// 返回提供给系统命中测试的顶栏区域划分。
    ///
    /// 系统在落指时即按命中测试的结果决定是否接管窗口拖动，因此该划分必须在落指前同步；
    /// 顶栏中的控件按客户区处理，接收常规输入事件。浮层或设置页打开、已有接触点时返回
    /// 空划分，整个窗口按客户区处理。
    #[cfg(windows)]
    pub(in crate::app) fn window_hit_test(&self) -> crate::windows::WindowHitTest {
        if self.touch_intercepted() || self.settings.open || self.input.touch.active() {
            return Default::default();
        }
        // 窗口过程只除以系统 DPI；布局区域需先乘应用缩放，与其输入坐标保持一致。
        let zoom = self.zoom();
        let new_file_area = (self.config.new_file_on_double_click == Some(true))
            .then_some(self.layout.tabs)
            .filter(|r| r.w > 0.0 && r.h > 0.0)
            .map(|r| cpui_render::Rect::new(r.x * zoom, r.y * zoom, r.w * zoom, r.h * zoom));
        crate::windows::WindowHitTest {
            caption_height: crate::theme::TOOLBAR_H * zoom,
            resize_border: self.resize_border() * zoom,
            control_gap: TAB_GAP * zoom,
            client: self
                .caption_controls()
                .into_iter()
                .map(|r| cpui_render::Rect::new(r.x * zoom, r.y * zoom, r.w * zoom, r.h * zoom))
                .collect(),
            new_file_area,
        }
    }

    /// 是否位于顶栏的空白处：点 (`x`, `y`)（逻辑像素）在顶栏范围内，且不属于任何控件。
    pub(in crate::app) fn over_title_bar(&self, x: f32, y: f32) -> bool {
        matches!(self.target_at(x, y), Target::TitleBar)
    }

    /// 是否在双击顶栏空白处横坐标 `x`（逻辑像素）的位置时切换窗口的最大化。
    ///
    /// 位于某个控件所在的列时不切换，见 [`in_control_column`](crate::layout::in_control_column)；
    /// 相邻控件的间距不超过 `TAB_GAP`，按该宽度把间隙并入两侧的列。
    pub(in crate::app) fn title_bar_double_click_zooms(&self, x: f32) -> bool {
        !crate::layout::in_control_column(&self.caption_controls(), TAB_GAP, x)
    }

    /// 返回 Git 面板及其上沿的间距中 (`x`, `y`) 处的目标：上沿、标题行的按钮和标签、日志的滚动条
    /// 和可点击的部分、详情中的文字，都不是时为面板本身；不在面板中时为 `None`。
    fn git_panel_target(&self, x: f32, y: f32) -> Option<Target> {
        use crate::app::git::panel::PanelHit;
        if self.layout.git_divider.contains(x, y) {
            return Some(Target::GitPanel(PanelHit::Divider));
        }
        if !self.in_git_panel(x, y) {
            return None;
        }
        Some(self.git_panel_part(x, y))
    }

    /// 返回 Git 面板中 (`x`, `y`) 处的部分，见 [`Self::git_panel_target`]。
    fn git_panel_part(&self, x: f32, y: f32) -> Target {
        use crate::app::git::panel::PanelHit;
        if let Some(hit) = hit(&self.hits.git_panel, x, y) {
            return Target::GitPanel(hit);
        }
        let log_bar = |bar| matches!(bar, Scrollbar::GitPanel | Scrollbar::LogBranches);
        if let Some((bar, grab)) = self.scrollbar_at(x, y).filter(|(bar, _)| log_bar(*bar)) {
            return Target::Scrollbar(bar, grab);
        }
        if let Some(target) = hit(&self.hits.log, x, y) {
            return Target::Log(target);
        }
        if self.log_parts().details.contains(x, y) {
            return Target::LogText;
        }
        Target::GitPanel(PanelHit::Body)
    }

    /// 返回顶栏范围内按客户区处理的控件矩形（逻辑像素）。
    ///
    /// 结果为布局坐标；交给窗口过程前由 `window_hit_test` 乘以界面缩放倍数。
    /// 顶栏中其余部分由系统按标题栏处理。结果必须覆盖 `target_at` 在顶栏内返回的全部
    /// 控件目标（顶栏空白与窗口边缘除外），由测试 `caption_controls_cover_top_bar_targets`
    /// 检查。
    pub(in crate::app) fn caption_controls(&self) -> Vec<cpui_render::Rect> {
        let l = &self.layout;
        let mut client = vec![
            l.sidebar_button,
            l.plugin_panel,
            l.plugin_panel_divider,
            l.terminal_divider,
            l.other_terminal_divider,
            l.split_divider,
            l.search,
            self.hits.project,
            self.outline_divider(),
        ];
        client.extend((0..self.panels.sections.placed.len()).map(|i| self.section_divider(i)));
        // 不由应用绘制标题栏时没有窗口按钮，`window_control_areas` 返回的矩形不对应任何控件。
        if self.window.controls {
            client.extend(self.window_control_areas().map(|(r, _)| r));
        }
        client.extend(self.tab_bar_controls());
        client.extend(self.background_tab_controls());
        client.extend(self.pane_divider_grips());
        client.extend(self.sidebar_tabs().map(|(r, _)| r));
        client.extend(self.hits.tree_tools.iter().map(|(r, _)| *r));
        client.extend(self.hits.toolbar.iter().map(|(r, _)| *r));
        client.extend(self.hits.terminal.iter().map(|(r, _)| *r));
        client.extend(self.hits.terminal_groups.iter().flatten().map(|(r, _)| *r));
        client.extend(self.hits.merge.iter().map(|(r, _)| *r));
        client.extend(self.hits.crumbs.iter().map(|(r, _)| *r));
        client.extend(self.hits.status.iter().map(|(r, _)| *r));
        client.extend(self.hits.plugin_sidebar.iter().map(|(r, _)| *r));
        client.extend(self.hits.notices.iter().map(|hit| hit.card));
        client.extend(
            [
                self.hits.changes_card,
                self.hits.merge_card,
                self.hits.conflict_card.as_ref().map(|(r, _)| *r),
                self.hits.tree_more,
            ]
            .into_iter()
            .flatten(),
        );
        if self.panels.sidebar.visible {
            client.push(l.splitter);
        }
        client.retain(|r| {
            r.w > 0.0 && r.h > 0.0 && r.y < crate::theme::TOOLBAR_H && r.bottom() > 0.0
        });
        client
    }

    /// 前台窗格标签栏中的控件，包括终端和日志的「移至面板」按钮。
    pub(in crate::app) fn tab_bar_controls(&self) -> Vec<cpui_render::Rect> {
        let l = &self.layout;
        let mut controls = vec![self.tabs.new_tab];
        controls.extend(self.tabs.nav.into_iter().flatten());
        controls.extend(self.tabs.list);
        controls.extend(self.bar_button_rects());
        controls.extend(
            self.hits
                .tabs
                .iter()
                .map(|h| h.tab.intersect(self.tabs.view)),
        );
        if l.plugin_toolbar.w > 0.0 {
            controls.push(l.plugin_toolbar);
        }
        if self.can_show_preview() {
            controls.push(l.preview);
        }
        if l.terminal_return.w > 0.0 {
            controls.push(l.terminal_return);
        }
        controls
    }

    /// 是否有对话框、弹出菜单等浮层打开；此时触摸由浮层接收，不开始窗口操作或控件拖动。
    pub(in crate::app) fn touch_intercepted(&self) -> bool {
        self.overlays.alert.is_some()
            || self.popup().is_some()
            || self.overlays.has_dialog()
            || self.overlays.picker.open
            || self.panels.name_input.is_some()
    }

    /// 窗口内的提示框或菜单是否处于打开状态；二者位于最上层且为模态，打开期间下方的部件不响应鼠标。
    pub(in crate::app) fn modal_open(&self) -> bool {
        self.overlays.alert.is_some() || self.popup().is_some()
    }

    /// 返回在 (`x`, `y`) 落指时立即开始的窗口操作：顶栏空白处移动窗口，窗口边缘调整大小。
    ///
    /// 窗口操作不参与内容滚动与长按菜单的识别。浮层或设置页打开时返回 `None`。
    pub(in crate::app) fn touch_window_at(
        &self,
        x: f32,
        y: f32,
    ) -> Option<crate::app::input::touch::WindowTouch> {
        use crate::app::input::touch::WindowTouch;
        if self.touch_intercepted() || self.settings.open {
            return None;
        }
        match self.target_at(x, y) {
            Target::TitleBar => Some(WindowTouch::Move),
            Target::ResizeEdge(direction) => Some(WindowTouch::Resize(direction)),
            _ => None,
        }
    }

    /// 是否在 (`x`, `y`) 落指后立即开始拖动，适用于滚动条、缩略图、分隔条和设置卡片的顶部一条。
    ///
    /// 列表、按钮和文字需要先区分点按与滑动，不在落指时开始拖动。
    pub(in crate::app) fn touch_drag_at(&self, x: f32, y: f32) -> bool {
        if self.touch_intercepted() {
            return false;
        }
        if self.settings.open {
            let layout = self.settings_layout();
            return self.settings_part_at(x, y).is_none()
                && (self.settings_scrollbar_at(x, y).is_some()
                    || layout.title_strip().contains(x, y));
        }
        if self.on_diagram_view(x, y) {
            return false;
        }
        matches!(
            self.target_at(x, y),
            Target::Scrollbar(..)
                | Target::MarkdownHandle(_)
                | Target::Minimap
                | Target::Splitter
                | Target::MavenDivider
                | Target::TerminalDivider(_)
                | Target::PluginPanelDivider
                | Target::GitPanel(crate::app::git::panel::PanelHit::Divider)
                | Target::OutlineDivider
                | Target::SectionDivider(_)
                | Target::CommitDrawerDivider(_)
                | Target::SplitDivider
                | Target::PaneDivider(_)
                | Target::TerminalSplit(_)
                | Target::TerminalGroupSplit(_)
                | Target::TerminalListEdge(_)
                | Target::Log(crate::app::git::log::LogTarget::Divider)
                | Target::Log(crate::app::git::log::LogTarget::BranchesEdge)
                | Target::Log(crate::app::git::log::LogTarget::AuthorEdge)
                | Target::Log(crate::app::git::log::LogTarget::RefsEdge)
                | Target::Diff(crate::app::DiffTarget::FilesEdge | crate::app::DiffTarget::Split)
        )
    }

    /// 返回窗口坐标 (`x`, `y`)（逻辑像素）处的悬停目标。
    pub(in crate::app) fn hover_at(&self, x: f32, y: f32) -> Hover {
        let l = &self.layout;
        // 窗口内的提示框、菜单和项目图标弹窗位于最上层，打开期间下方的部件不产生悬停。
        if self.modal_open() || self.overlays.project_icon_dialog.is_some() {
            return Hover::None;
        }
        // 颜色选择器浮窗覆盖在编辑区上方，指针位于浮窗内时不触发下方部件悬停。
        if self
            .overlays
            .color_picker
            .as_ref()
            .is_some_and(|p| p.parts(l.window.w, l.window.h).panel.contains(x, y))
        {
            return Hover::None;
        }
        // 提交完整引用弹窗覆盖在日志列表上方，指针位于弹窗内时不触发下方行与提示框悬停。
        if self
            .git
            .log
            .refs_popover
            .as_ref()
            .is_some_and(|p| p.rect.contains(x, y) && !self.covered_by_overlay(x, y))
        {
            return Hover::None;
        }
        // 诊断卡片中有选区时指针可以离开卡片，仍指着该诊断。
        if let hover @ Hover::LspDiagnostic(_) = self.pointer.hover
            && self.lsp_tip_holds(TipCard::Diagnostic)
        {
            return hover;
        }

        // 拖动滚动条时鼠标会经过文件树的行和编辑区，悬停保持在这根滚动条上，下方的内容不高亮。
        // 拖动文件树中的项或标签时没有悬停目标；文件树中高亮的是放置目标目录，而不是鼠标所在的行。
        match self.pointer.drag {
            Drag::Scrollbar { bar, .. } => return Hover::Scrollbar(bar),
            Drag::MarkdownTocDivider { .. } => {
                return Hover::MarkdownToc(crate::app::preview::markdown::TocTarget::Divider);
            }
            Drag::DiffSplit { .. } => return Hover::None,
            _ if self.tree_dragging().is_some()
                || self.commit_dragging().is_some()
                || self.tab_dragging() =>
            {
                return Hover::None;
            }
            _ => {}
        }

        match self.target_at(x, y) {
            Target::WindowControl(control) => Hover::WindowControl(control),
            Target::ResizeEdge(direction) => Hover::ResizeEdge(direction),
            Target::Notice(id) => Hover::Notice(id),
            Target::NoticeButton(id, secondary) => Hover::NoticeButton(id, secondary),
            Target::NoticeClose(id) => Hover::NoticeClose(id),
            Target::Change(target) => Hover::Change(target),
            Target::Merge(target) => Hover::Merge(target),
            Target::Conflict(action) => Hover::ConflictButton(action),
            Target::SearchDialog(part) => Hover::SearchDialog(part),
            Target::SearchDock(part) => Hover::SearchDock(part),
            Target::Picker
                if let Some(&(_, part)) =
                    (self.hits.picker_parts.iter()).find(|(rect, _)| rect.contains(x, y)) =>
            {
                Hover::PickerPart(part)
            }
            Target::Picker => crate::app::workspace::picker::picker_parts(self, l.picker)
                .row_at(y, self.overlays.picker.scroll)
                .filter(|&i| i < self.overlays.picker.hits.len())
                .map_or(Hover::None, Hover::PickerRow),
            Target::TreeMore => Hover::TreeMore,
            Target::Scrollbar(bar, _) => Hover::Scrollbar(bar),
            Target::Minimap => Hover::Minimap,
            Target::Panel(hover) => hover,
            Target::Search => l
                .search_parts()
                .button_at(x, y)
                .map_or(Hover::None, Hover::Search),
            Target::Splitter => Hover::Splitter,
            Target::MavenDivider => Hover::MavenDivider,
            Target::TreeTool(tool) => Hover::TreeTool(tool),
            Target::Toolbar(button) => Hover::Toolbar(button),
            Target::Rail(button) => Hover::Rail(button),
            Target::ProjectName => Hover::ProjectName,
            Target::SidebarButton => Hover::SidebarButton,
            Target::TabNav(forward) => Hover::TabNav(forward),
            Target::NewTab => Hover::NewTab,
            Target::TabList => Hover::TabList,
            Target::PreviewProviders => Hover::Preview(winc_editor::PreviewMode::Preview),
            Target::Preview(mode) => Hover::Preview(mode),
            Target::BarButton(id) => Hover::BarButton(id),
            Target::MarkdownLink(link) => Hover::MarkdownLink(link),
            Target::Suggest(row) => Hover::Suggest(row),
            Target::SelectionTool(tool) => Hover::SelectionTool(tool),
            Target::MarkdownToc(target) => Hover::MarkdownToc(target),
            Target::MarkdownText(Some(MarkdownTip::Link(link))) => Hover::MarkdownLinkText(link),
            Target::MarkdownText(Some(MarkdownTip::Image(image))) => Hover::MarkdownImage(image),
            Target::ImageHandle => Hover::ImageHandle,
            Target::MarkdownHandle(_) => Hover::None,
            Target::MarkdownInsert(element, side) => Hover::MarkdownInsert(element, side),
            Target::MarkdownText(None) | Target::PdfThumb(_) | Target::Picture | Target::Table => {
                Hover::None
            }
            Target::GifToggle => Hover::GifToggle,
            Target::PdfTool(tool) => Hover::PdfTool(tool),
            Target::LatexStatus => Hover::LatexStatus,
            Target::LatexProblem(line) => Hover::LatexProblem(line),
            Target::LatexSource => Hover::None,
            Target::Tab(index, on_close) => Hover::Tab(index, on_close),
            Target::RulerChange(hunk) => Hover::RulerChange(hunk),
            // 指针从诊断移到诊断卡片上时仍指着该诊断，卡片保持显示。
            Target::LspCopy | Target::LspFix | Target::LspTip(_) => match self.pointer.hover {
                hover @ Hover::LspDiagnostic(_) if self.lsp_tip_holds(TipCard::Diagnostic) => hover,
                _ => Hover::None,
            },
            Target::Crumb(index) => Hover::Crumb(index),
            Target::Status(item) => Hover::Status(item),
            Target::StatusMessage => Hover::StatusMessage,
            Target::Tree(row) => row.map_or(Hover::None, Hover::TreeRow),
            Target::Placeholder(action) => Hover::Placeholder(action),
            Target::PluginPage(index) => Hover::PluginPage(index),
            Target::Diff(target) => Hover::Diff(target),
            Target::Combined(target) => Hover::Combined(target),
            Target::Log(target) => Hover::Log(target),
            Target::Start(action) => Hover::Start(action),
            Target::Sticky(row) => Hover::Sticky(row.depth),
            Target::Folded(line) => Hover::Folded(line),
            Target::HttpRun(line) => Hover::HttpRun(line),
            Target::PluginNote(key) => Hover::PluginNote(key),
            Target::LongLine(line) => Hover::LongLine(line),
            Target::Blame(line) => Hover::Blame(line),
            Target::InlineBlame(line) => Hover::InlineBlame(line),
            // 指针从标注移到追溯卡片上时仍指着该标注，卡片保持显示。
            Target::BlameCard | Target::BlameOpen(_) => match self.pointer.hover {
                hover @ Hover::InlineBlame(_) => hover,
                _ => Hover::None,
            },
            Target::ChangeMark(hunk) => Hover::ChangeMark(hunk),
            Target::Editor if let Some(hit) = self.inlay_hit(x, y) => Hover::Inlay(hit.spot),
            Target::Editor | Target::Gutter | Target::CombinedBody | Target::Breakpoint(_)
                if let Some(index) = self
                    .hits
                    .lsp_diagnostics
                    .iter()
                    .position(|hit| hit.rect.contains(x, y)) =>
            {
                Hover::LspDiagnostic(index)
            }
            Target::CombinedBody => Hover::None,
            Target::Gutter => Hover::Gutter,
            Target::Breakpoint(line) => Hover::Breakpoint(line),
            Target::TerminalDivider(dock) => Hover::TerminalDivider(dock),
            Target::PluginPanelDivider => Hover::PluginPanelDivider,
            Target::GitPanel(hit) => Hover::GitPanel(hit),
            Target::Maven(_) => Hover::None,
            Target::OutlineDivider => Hover::OutlineDivider,
            Target::SectionDivider(index) => Hover::SectionDivider(index),
            Target::CommitDrawerDivider(drawer) => Hover::CommitDrawerDivider(drawer),
            Target::SplitDivider => Hover::SplitDivider,
            Target::PaneDivider(index) => Hover::PaneDivider(index),
            Target::TerminalSplit(index) => Hover::TerminalSplit(index),
            Target::TerminalGroupSplit(index) => Hover::TerminalGroupSplit(index),
            Target::TerminalListEdge(group) => Hover::TerminalListEdge(group),
            Target::TerminalHeader(hit) => Hover::TerminalHeader(hit),
            Target::TerminalBlock(hit) => Hover::TerminalBlock(hit),
            Target::Terminal => (self.terminal.pointed.as_ref()).map_or(Hover::None, |link| {
                Hover::TerminalLink(link.line, link.start)
            }),
            // 遮挡下方但没有按钮的区域，以及没有悬停效果的部件：输入条、顶栏空白、编辑区文字。
            Target::Blocked
            | Target::Prompt
            | Target::TitleBar
            | Target::LogText
            | Target::Editor
            | Target::None => Hover::None,
        }
    }

    /// 返回窗口坐标 (`x`, `y`)（逻辑像素）处最上层的可交互目标。
    ///
    /// 悬停（[`App::hover_at`]）与左键按下（[`App::on_mouse_down`]）都以此为准。判断顺序与绘制
    /// 层次相反，上层的部件先判断；顺序只在此处定义，新增部件只需在此处放到正确的位置。
    ///
    /// 只依据位置，不区分按键；设置浮层、右键和中键由调用方先行处理。
    /// 鼠标是否在编辑区显示的文字上（没有被浮层、面板挡住）。
    pub(in crate::app) fn over_editor_text(&self) -> bool {
        let (x, y) = self.pointer.mouse;
        self.active_shows_text() && matches!(self.target_at(x, y), Target::Editor)
    }

    /// 返回指针处要查询释义的文字、它的起点与基线（逻辑像素）和字号：指针在选区上时为选中的文字，
    /// 否则为所在的词，中文等连写的文字由系统分词。不在编辑区或终端的文字上时返回 `None`。
    #[cfg(target_os = "macos")]
    pub(in crate::app) fn look_up_target(&self) -> Option<(String, (f32, f32), f32)> {
        // 选区更长时（字符）按词查询，词更长时不查询，不把大段文字交给系统。
        const LIMIT: usize = 256;
        if self.settings.open || self.overlays.has_dialog() {
            return None;
        }
        let (x, y) = self.pointer.mouse;
        let (text, row, size, metrics) = if self.over_editor_text() {
            let doc = self.editor.active()?;
            let at = self.pos_under(x, y)?;
            let picked = Some((doc.selection.from(), doc.selection.to()))
                .filter(|&(from, to)| (from..to).contains(&at) && to - from <= LIMIT);
            let (mut from, mut to) =
                picked.unwrap_or_else(|| winc_core::movement::word_at(doc.text(), at));
            // 行尾之后的空白处归到行末，不在词上。
            if !(from..to).contains(&at) || to - from > LIMIT {
                return None;
            }
            if picked.is_none()
                && let Some(word) =
                    crate::macos::system_word_at(&doc.text_range(from, to)?, at - from)
            {
                (from, to) = (from + word.start, from + word.end);
            }
            let (left, top) = self.anchor_point(from)?;
            let row = cpui_render::Rect::new(left, top, 0.0, self.fonts.line_height);
            let text = doc.text_range(from, to)?;
            (text, row, self.fonts.code, &self.metrics.mono)
        } else if matches!(self.target_at(x, y), Target::Terminal) {
            let (text, row) = self.terminal_text_under(x, y)?;
            (text, row, self.fonts.terminal, &self.metrics.terminal)
        } else {
            return None;
        };
        let baseline = crate::view::baseline_in(row, metrics.ascent, metrics.descent);
        text.contains(char::is_alphanumeric)
            .then_some((text, (row.x, baseline), size))
    }

    /// 鼠标在 `(x, y)` 时交不交给「未提交的更改」中的段：落在某一段的正文上，上面没有面板、
    /// 对话框、查找栏、滚动条等；按着鼠标拖动时一直交给按下的那一段。
    pub(in crate::app) fn combined_takes_pointer(&self, x: f32, y: f32) -> bool {
        if self.combined_dragging() {
            return true;
        }
        !self.settings.open
            && !self.overlays.has_dialog()
            && matches!(self.target_at(x, y), Target::CombinedBody | Target::Diff(_))
    }

    /// `(x, y)` 是否在浮于编辑区和侧栏之上的快速打开面板或在文件中查找的对话框上。
    pub(in crate::app) fn on_floating_panel(&self, x: f32, y: f32) -> bool {
        (self.overlays.picker.open && self.layout.picker.contains(x, y))
            || self.search_dialog_part_at(x, y).is_some()
    }

    /// `(x, y)` 是否在盖住窗格和终端的面板上：快速打开面板、查找对话框或最大化的 Git 面板。
    pub(in crate::app) fn panel_covers(&self, x: f32, y: f32) -> bool {
        self.on_floating_panel(x, y)
    }

    pub(super) fn target_at(&self, x: f32, y: f32) -> Target {
        if self.picker_chooses_form_base() {
            if let Some(target) = self.list_scrollbar_at(Scrollbar::Picker, x, y) {
                return target;
            }
            return if self.layout.picker.contains(x, y) {
                Target::Picker
            } else {
                Target::Blocked
            };
        }
        let l = &self.layout;
        // 提示框和菜单自身的悬停与点击由调用方先行处理。
        if self.modal_open() {
            return Target::Blocked;
        }
        // 窗口最外圈的细边用于改变窗口大小，位于所有部件之上；窗口按钮位于顶栏两端。
        if let Some(direction) = self.resize_edge_at(x, y) {
            return Target::ResizeEdge(direction);
        }
        if let Some(control) = self.window_control_at(x, y) {
            return Target::WindowControl(control);
        }
        // 窗口最上方的 IDE 工具栏：有按钮的落在按钮上，其余空白处仍可拖动窗口。
        if l.toolbar.contains(x, y) {
            if l.sidebar_button.contains(x, y) {
                return Target::SidebarButton;
            }
            return hit(&self.hits.toolbar, x, y).map_or(Target::TitleBar, Target::Toolbar);
        }
        // 左侧活动栏上的图标按钮。
        if let Some(button) = hit(&self.rail_buttons(), x, y) {
            return Target::Rail(button);
        }
        // 选区工具、改动卡片和冲突标记行上的按钮还画在快速打开面板和查找对话框下面。
        // Forge 的 Git 面板不盖住编辑区（底部全宽与编辑区页签二选一），故不含最大化 Git 面板一项。
        let covered = || self.on_floating_panel(x, y);
        // 链接地址的补全列表浮在文字上。
        if let Some(card) = self.hits.suggest_card
            && card.contains(x, y)
        {
            return hit(&self.hits.suggest, x, y).map_or(Target::Blocked, Target::Suggest);
        }
        // 候选的说明卡片：滚动、选择其中的文字，遮挡下方的文字。
        if self
            .hits
            .suggest_doc
            .is_some_and(|card| card.contains(x, y))
        {
            return self
                .lsp_tip_at(x, y)
                .map_or(Target::Blocked, Target::LspTip);
        }
        if let Some(card) = self.hits.selection_card
            && card.contains(x, y)
            && !covered()
        {
            let tool = hit(&self.hits.selection_tools, x, y);
            return tool.map_or(Target::Blocked, Target::SelectionTool);
        }
        // 浮于编辑区之上的卡片和提示条：只响应其中的按钮，卡片的其余区域遮挡下方的部件。
        if let Some(card) = self.hits.changes_card
            && card.contains(x, y)
            && !covered()
        {
            return hit(&self.hits.changes, x, y).map_or(Target::Blocked, Target::Change);
        }
        if let Some(hit) = self.hits.notices.iter().find(|hit| hit.card.contains(x, y)) {
            let at = |rect: Option<cpui_render::Rect>| rect.is_some_and(|rect| rect.contains(x, y));
            if at(hit.button) {
                return Target::NoticeButton(hit.id, crate::app::NoticeButton::Primary);
            }
            if at(hit.secondary) {
                return Target::NoticeButton(hit.id, crate::app::NoticeButton::Secondary);
            }
            if at(hit.fix) {
                return Target::NoticeButton(hit.id, crate::app::NoticeButton::MoveOptions);
            }
            if at(hit.close) {
                return Target::NoticeClose(hit.id);
            }
            return Target::Notice(hit.id);
        }
        // 编辑区与右侧 Maven 工具窗口之间的分隔条：先于工具窗口内部和编辑区内容判定。
        if l.maven_divider.h > 0.0 && l.maven_divider.contains(x, y) {
            return Target::MavenDivider;
        }
        // Maven 工具窗口的按钮、输入框、树行和分组开关。
        if let Some(index) = self
            .hits
            .maven
            .iter()
            .position(|(rect, _)| rect.contains(x, y))
        {
            return Target::Maven(index);
        }
        // 诊断卡片右上角的复制按钮。
        if let Some(copy) = self.hits.lsp_diagnostic_card.and_then(|card| card.copy)
            && copy.contains(x, y)
        {
            return Target::LspCopy;
        }
        // 诊断卡片中的「快速修复」打开代码操作菜单。
        if let Some(fix) = self.hits.lsp_diagnostic_card.and_then(|card| card.fix)
            && fix.contains(x, y)
        {
            return Target::LspFix;
        }
        // 行尾追溯卡片：「查看提交」可点，其余部分遮挡下方的文字。
        if let Some(card) = self.hits.blame_card
            && card.holds(x, y)
        {
            return match card.open.contains(x, y) {
                true => Target::BlameOpen(card.line),
                false => Target::BlameCard,
            };
        }
        // 语言提示卡片：滚动、选择其中的文字和点击链接，遮挡下方的文字。
        if let Some(index) = self.lsp_tip_at(x, y) {
            return Target::LspTip(index);
        }
        // 合并冲突的按钮既位于卡片上，也位于冲突标记行上。卡片画在快速打开面板和查找对话框上面。
        let on_merge_card = self.hits.merge_card.is_some_and(|card| card.contains(x, y));
        if let Some(target) = hit(&self.hits.merge, x, y)
            && (on_merge_card || !covered())
        {
            return Target::Merge(target);
        }
        if on_merge_card {
            return Target::Blocked;
        }
        if let Some((card, buttons)) = &self.hits.conflict_card
            && card.contains(x, y)
        {
            return buttons
                .iter()
                .find(|(rect, _)| rect.contains(x, y))
                .map_or(Target::Blocked, |&(_, action)| Target::Conflict(action));
        }
        // 快速打开面板位于编辑区和侧栏之上；结果列表的滚动条位于行的右端，先于行判断。
        if self.overlays.picker.open && l.picker.contains(x, y) {
            return (self.list_scrollbar_at(Scrollbar::Picker, x, y)).unwrap_or(Target::Picker);
        }
        // 在文件中查找的对话框浮在编辑区和侧栏之上。
        if let Some(part) = self.search_dialog_part_at(x, y) {
            return self
                .search_preview_scrollbar_at(x, y)
                .or_else(|| self.list_scrollbar_at(Scrollbar::SearchResults, x, y))
                .unwrap_or(Target::SearchDialog(part));
        }
        // Git 面板最大化时盖在侧栏、编辑区和终端上面：先于它们判断。
        if let Some(target) = self.git_panel_target(x, y) {
            return target;
        }
        // 编辑区模式下的 Git 日志工具窗口标题栏按钮。
        if !self.git.panel.docked
            && let Some(hit) = hit(&self.hits.git_panel, x, y)
        {
            return Target::GitPanel(hit);
        }
        if self.hits.tree_more.is_some_and(|more| more.contains(x, y)) {
            return Target::TreeMore;
        }
        // 搜索结果、改动列表的滚动条位于行的右端，先于行判断。显示全名的那一行覆盖在滚动条
        // 之上：鼠标移到这一行的右端时全名保持显示，按下作用于这一行。
        let over_commit_row = self.over_commit_overflow_row(y);
        let over_result_row = self.over_result_overflow_row(y);
        let side = |bar| {
            matches!(
                bar,
                Scrollbar::Panel
                    | Scrollbar::Commit
                    | Scrollbar::CommitHistory
                    | Scrollbar::GitPanel
                    | Scrollbar::Outline
                    | Scrollbar::LogBranches
                    | Scrollbar::Debug(_)
            )
        };
        if let Some((bar, grab)) = self.scrollbar_at(x, y).filter(|(bar, _)| side(*bar))
            && !(over_commit_row && bar == Scrollbar::Commit)
            && !(over_result_row && bar == Scrollbar::Panel)
        {
            return Target::Scrollbar(bar, grab);
        }
        // 大纲标题行的上沿跨在文件树和大纲之间，先于两者判定。
        if self.outline_divider().contains(x, y) {
            return Target::OutlineDivider;
        }
        if let Some(index) = self.section_divider_at(x, y) {
            return Target::SectionDivider(index);
        }
        // 提交视图中提交历史、工作树与储藏区域的上沿分隔线，先于标题行和相邻列表判定。
        if let Some(drawer) = self.commit_drawer_divider_at(x, y) {
            return Target::CommitDrawerDivider(drawer);
        }
        if let Some(hover) = self.panel_hover_at(x, y) {
            return Target::Panel(hover);
        }
        // 跳转条绘制在查找条之上（窄窗口中两者会重叠）；正在输入名称的行位于文件树中。
        if (self.bars.goto_input.is_some()
            && self.hits.prompt_bar.is_some_and(|r| r.contains(x, y)))
            || self.name_input_rect().is_some_and(|r| r.contains(x, y))
        {
            return Target::Prompt;
        }
        if l.search.contains(x, y) {
            return Target::Search;
        }
        // 写全名的那一行画在分隔条之上，在这一行的高度内按下作用于这一行；其他高度拖动分隔条。
        let over_row = self.over_tree_overflow_row(y);
        if self.on_sidebar_splitter(x, y) {
            return Target::Splitter;
        }
        if let Some(tool) = hit(&self.hits.tree_tools, x, y) {
            return Target::TreeTool(tool);
        }
        if self.hits.project.contains(x, y) {
            return Target::ProjectName;
        }
        if l.sidebar_button.contains(x, y) {
            return Target::SidebarButton;
        }
        // 不再显示的按钮在收起的动画过程中不响应点击。
        if let Some(id) = self.bar_button_at(x, y) {
            return Target::BarButton(id);
        }
        if let Some([back, forward]) = self.tabs.nav {
            if back.contains(x, y) {
                return Target::TabNav(false);
            }
            if forward.contains(x, y) {
                return Target::TabNav(true);
            }
        }
        if self.tabs.new_tab.contains(x, y) {
            return Target::NewTab;
        }
        if self.tabs.list.is_some_and(|r| r.contains(x, y)) {
            return Target::TabList;
        }
        // 切换到不可预览的文件后，三段切换收起的动画过程中不响应点击。
        if l.preview.contains(x, y) && self.can_show_preview() {
            use winc_editor::PreviewMode::*;
            let mut group = l.preview;
            group.w = (group.w - self.provider_width()).max(0.);
            if x >= group.right() && self.provider_width() > 0. {
                return Target::PreviewProviders;
            }
            let segments = crate::layout::preview_segments(group);
            // 按钮之间的空隙归属于距离较近的一段，否则点击空隙时没有响应。
            let gap = |s: &cpui_render::Rect| (s.x - x).max(x - s.right()).max(0.0);
            let at = (0..3)
                .min_by(|&a, &b| gap(&segments[a]).total_cmp(&gap(&segments[b])))
                .unwrap_or(0);
            return Target::Preview([Source, Split, Preview][at]);
        }
        if l.terminal_return.contains(x, y) && self.editor.active().is_some_and(|doc| doc.terminal)
        {
            return Target::TerminalHeader(crate::app::terminal::HeaderHit::Panel);
        }
        if l.terminal_return.contains(x, y)
            && self.editor.active().is_some_and(|doc| doc.log.is_some())
        {
            return Target::GitPanel(crate::app::git::panel::PanelHit::ToPanel);
        }
        if self.field_at(x, y) == Some(Focus::TerminalRename)
            && self.editor.active().is_some_and(|doc| doc.terminal)
        {
            return Target::TerminalHeader(crate::app::terminal::HeaderHit::Tab(
                self.terminal.active,
            ));
        }
        if self.field_at(x, y) == Some(Focus::TabRename) {
            return Target::Prompt;
        }
        if let Some((index, on_close)) = self.tab_at(x, y) {
            return Target::Tab(index, on_close);
        }
        // 概览标尺上的 Git 改动标记位于滑块左侧，先于滚动条判断。滚动条叠在文件树最下一行和
        // 编辑区右侧文字之上，在这些区域内按下时拖动的是滚动条。
        if let Some((hunk, _)) = self.ruler_change_at(x, y) {
            return Target::RulerChange(hunk);
        }
        // 展开的行覆盖文件树的滚动条，鼠标进入滚动条时该行不收起；展开的标题列表覆盖宽表格的
        // 水平滚动条，鼠标经过该滚动条时列表同样不收起。下方判定标题列表时沿用此处的命中结果。
        let toc = (self.preview.markdown.area.contains(x, y))
            .then(|| hit(&self.hits.markdown_toc, x, y))
            .flatten();
        let over_toc = toc.is_some();
        if let Some((bar, grab)) = self.scrollbar_at(x, y).filter(|(bar, _)| {
            !(over_row && *bar == Scrollbar::Tree
                || over_commit_row && *bar == Scrollbar::Commit
                || over_toc && *bar == Scrollbar::MarkdownTable)
        }) {
            return Target::Scrollbar(bar, grab);
        }
        if l.minimap.contains(x, y) {
            return Target::Minimap;
        }
        if let Some(index) = hit(&self.hits.crumbs, x, y) {
            return Target::Crumb(index);
        }
        if let Some(item) = hit(&self.hits.status, x, y) {
            return Target::Status(item);
        }
        if self.hits.status_message.is_some_and(|r| r.contains(x, y)) {
            return Target::StatusMessage;
        }
        // 终端面板位于右侧时，其标签栏和分隔间距位于顶栏所在的行，需要先于「按下拖动窗口」判断。
        if l.terminal_divider.contains(x, y) {
            return Target::TerminalDivider(crate::app::terminal::Dock::Primary);
        }
        if l.other_terminal_divider.contains(x, y) {
            return Target::TerminalDivider(crate::app::terminal::Dock::Other);
        }
        if l.plugin_panel_divider.contains(x, y) {
            return Target::PluginPanelDivider;
        }
        if l.split_divider.contains(x, y) {
            return Target::SplitDivider;
        }
        if let Some(index) = self.pane_divider_at(x, y) {
            return Target::PaneDivider(index);
        }
        if let Some(index) = self.terminal_group_split_at(x, y) {
            return Target::TerminalGroupSplit(index);
        }
        if let Some(index) = self.terminal_split_at(x, y) {
            return Target::TerminalSplit(index);
        }
        if let Some(hit) = hit(self.terminal_hits_at(x, y), x, y) {
            return Target::TerminalHeader(hit);
        }
        if let Some(group) = self.terminal_list_edge_at(x, y) {
            return Target::TerminalListEdge(group);
        }
        // 插件面板在顶栏所在的一行里也不拖动窗口。
        if y < TOP_BAR_END + crate::theme::TOOLBAR_H && !l.plugin_panel.contains(x, y) {
            // 前台以外窗格的标签栏控件：按下时先切换到该窗格（见 `on_mouse_down`）。
            if self.background_tab_controls().any(|r| r.contains(x, y)) {
                return Target::Blocked;
            }
            return Target::TitleBar;
        }
        if let Some(part) = self.docked_part_at(x, y) {
            return self
                .search_preview_scrollbar_at(x, y)
                .or_else(|| self.list_scrollbar_at(Scrollbar::SearchResults, x, y))
                .unwrap_or(Target::SearchDock(part));
        }
        if self.terminal_contains(x, y) {
            if self
                .terminal_tab_list()
                .is_some_and(|list| list.contains(x, y))
            {
                return Target::Blocked;
            }
            return match self.terminal_block_hit(x, y) {
                Some(hit) => Target::TerminalBlock(hit),
                None => Target::Terminal,
            };
        }
        if l.tree.contains(x, y) || self.in_tree_overflow(x, y) {
            return Target::Tree(self.tree_row_at(y));
        }
        if let Some(action) = hit(&self.hits.placeholder, x, y) {
            return Target::Placeholder(action);
        }
        if let Some((_, range)) = self.hits.page_popover_at(x, y) {
            if let Some(index) = range.into_iter().find(|&i| {
                self.hits.plugin_page.get(i).is_some_and(|(rect, _)| {
                    rect.contains(x, y) && self.page_hit_at(i, (x, y)).is_some()
                })
            }) {
                return Target::PluginPage(index);
            }
            return Target::Blocked;
        }
        if let Some(index) = self
            .hits
            .plugin_page
            .iter()
            .enumerate()
            .find_map(|(i, (rect, _))| {
                (rect.contains(x, y) && self.page_hit_at(i, (x, y)).is_some()).then_some(i)
            })
        {
            return Target::PluginPage(index);
        }
        if let Some(target) = hit(&self.hits.diff, x, y) {
            return Target::Diff(target);
        }
        if let Some(target) = hit(&self.hits.combined, x, y) {
            return Target::Combined(target);
        }
        // 「未提交的更改」标签下面是一个空文档：点在别处不落到它上面。在某一段的部件上时按
        // 差异的部件悬停（显示行勾选框、加深展开按钮）。
        if self.combined_active() && self.layout.editor.contains(x, y) {
            return match self.combined_section_target(x, y) {
                Some(target) => Target::Diff(target),
                None => Target::CombinedBody,
            };
        }
        if let Some(target) = hit(&self.hits.log, x, y) {
            return Target::Log(target);
        }
        if let Some(action) = hit(&self.hits.start, x, y) {
            return Target::Start(action);
        }
        if let Some(row) = self.sticky_at(x, y) {
            return Target::Sticky(row);
        }
        if let Some(line) = self.folded_at(x, y) {
            return Target::Folded(line);
        }
        if let Some(line) = hit(&self.hits.long_lines, x, y) {
            return Target::LongLine(line);
        }
        if let Some((rect, line)) = self.hits.inline_blame
            && rect.contains(x, y)
        {
            return Target::InlineBlame(line);
        }
        if let Some(key) = hit(&self.hits.plugin_notes, x, y) {
            return Target::PluginNote(key);
        }
        if let Some(line) = self.latex_problem_at(x, y) {
            return Target::LatexProblem(line);
        }
        if let Some(line) = self.blame_at(x, y) {
            return Target::Blame(line);
        }
        if let Some(hunk) = self.change_mark_at(x, y) {
            return Target::ChangeMark(hunk);
        }
        if self.line_numbers_shown()
            && let Some(line) = hit(&self.hits.http_runs, x, y)
        {
            return Target::HttpRun(line);
        }
        if let Some(line) = self.breakpoint_slot_at(x, y) {
            return Target::Breakpoint(line);
        }
        if self.editor.active.is_some()
            && self.active_shows_text()
            && l.gutter.contains(x, y)
            && y >= l.text.y
        {
            return Target::Gutter;
        }
        if self.log_active() && self.log_parts().details.contains(x, y) {
            return Target::LogText;
        }
        // 块的拖动把手和上下插入按钮位于正文左侧的留白中，先于标题指示条判断：窄窗口中两者的
        // 点击范围可能重叠。展开的标题列表已在 `MarkdownPreview::element_at` 中排除。
        if let Some((element, side)) = self.markdown_insert_at(x, y) {
            return Target::MarkdownInsert(element, side);
        }
        if let Some(block) = self.markdown_handle_at(x, y) {
            return Target::MarkdownHandle(block);
        }
        // 标题指示条和展开的标题列表覆盖在预览文字之上，先于文字判断。
        if let Some(target) = toc {
            return Target::MarkdownToc(target);
        }
        // 图片的把手优先于图片上的链接。
        if self.image_handle_at(x, y).is_some() {
            return Target::ImageHandle;
        }
        // 可编辑的预览中单击文字用于放置光标，便于编辑链接文本；按住 `⌘`（其他平台为 `Ctrl`）
        // 点击才打开链接。复制按钮、折叠块的标题仍然单击生效。
        if let Some(link) = self.markdown_link_at(x, y)
            && (!self.markdown_live()
                || self.markdown_link_is_control(link)
                || if cfg!(target_os = "macos") {
                    self.pointer.modifiers.super_key()
                } else {
                    self.pointer.modifiers.control_key()
                })
        {
            return Target::MarkdownLink(link);
        }
        if self.hits.gif_toggle.contains(x, y) && self.gif_playing().is_some() {
            return Target::GifToggle;
        }
        if let Some(tool) = hit(&self.hits.pdf_tools, x, y) {
            return Target::PdfTool(tool);
        }
        if self.hits.latex_status.contains(x, y) {
            return Target::LatexStatus;
        }
        let command = if cfg!(target_os = "macos") {
            self.pointer.modifiers.super_key()
        } else {
            self.pointer.modifiers.control_key()
        };
        if command && self.preview.pdf.area.contains(x, y) && self.latex_pdf().is_some() {
            return Target::LatexSource;
        }
        if self.preview.pdf.strip.contains(x, y) {
            let thumb = self
                .hits
                .pdf_thumbs
                .iter()
                .find(|(rect, _)| rect.contains(x, y));
            return thumb.map_or(Target::Blocked, |&(_, to)| Target::PdfThumb(to));
        }
        // 在预览上按下时选择文字并获得焦点，以便用键盘滚动和复制。可编辑的预览中停在链接上时
        // 记下是哪个链接，用来提示地址。
        if self.preview.markdown.area.contains(x, y) {
            let tip = self
                .markdown_link_at(x, y)
                .map(MarkdownTip::Link)
                .or_else(|| self.markdown_image_title_at(x, y).map(MarkdownTip::Image));
            return Target::MarkdownText(tip);
        }
        if self.picture_at(x, y) {
            return Target::Picture;
        }
        if self.active_shows_text() && self.table_at(x, y) {
            return Target::Table;
        }
        if (l.editor.contains(x, y)
            || (self.merge_panes_placed()
                && self.git.merge.pane_rects.iter().any(|r| r.contains(x, y))))
            && self.editor.active.is_some()
        {
            return Target::Editor;
        }
        Target::None
    }

    /// 鼠标在结果列表 `bar` 的滚动条上时返回它，见 [`Self::list_scrollbar_grab`]。
    fn list_scrollbar_at(&self, bar: Scrollbar, x: f32, y: f32) -> Option<Target> {
        (self.list_scrollbar_grab(bar, x, y)).map(|grab| Target::Scrollbar(bar, grab))
    }

    /// 鼠标在搜索预览底部的水平滚动条上时返回它及抓取位置。
    fn search_preview_scrollbar_at(&self, x: f32, y: f32) -> Option<Target> {
        let preview = self.hits.search_preview.filter(|p| p.max > 0.0)?;
        let track = preview.area;
        if !track.contains(x, y) || y < track.bottom() - SCROLLBAR_HIT {
            return None;
        }
        let thumb = hscrollbar_thumb(track, preview.scroll, track.w + preview.max)?;
        Some(Target::Scrollbar(
            Scrollbar::SearchPreview,
            scrollbar_grab(x, thumb.x, thumb.w),
        ))
    }

    /// 返回鼠标所在的可点击滚动条，以及此时按下后抓住滑块的位置。
    ///
    /// 抓取位置为到滑块起点的距离（逻辑像素）；点在滑块之外时抓住滑块中点，滑块跳到鼠标处。
    ///
    /// 滚动条紧贴区域的右边和下边，可点击范围为从该边向内 `SCROLLBAR_HIT`，宽于绘制的滑块。
    /// 只在区域内判断，区域外的标签和状态栏不受影响。内容无需滚动、没有滑块时返回 `None`。
    fn scrollbar_at(&self, x: f32, y: f32) -> Option<(Scrollbar, f32)> {
        let grab = scrollbar_grab;
        if self.plugins.is_some()
            && let Some(doc) = self.page_at(x, y).or_else(|| self.docked_page_at(x, y))
        {
            let popover = self.hits.page_popover_at(x, y).map(|(rect, _)| rect);
            let (revision, view, ..) = self.page_hit_stamp(doc);
            return self
                .preview
                .pages
                .bars(doc, revision, view)
                .find(|b| {
                    b.clip.contains(x, y)
                        && x >= b.track.right() - SCROLLBAR_HIT
                        && popover.is_none_or(|pop| pop.contains(b.clip.x + 1.0, b.clip.y + 1.0))
                })
                .map(|b| (b.bar, grab(y, b.thumb.y, b.thumb.h)));
        }
        // 搜索视图的结果列表与文件树占用侧栏中的同一区域，先判断结果列表。
        if self.panel_shown() {
            let results = self.panel_parts().results;
            if results.contains(x, y) && x >= results.right() - SCROLLBAR_HIT {
                let content = (self.panels.global.rows().len() as f32 + 1.0) * TREE_ROW;
                let thumb = scrollbar_thumb(results, self.panels.global.scroll, content)?;
                return Some((Scrollbar::Panel, grab(y, thumb.y, thumb.h)));
            }
        }
        // Git 面板中日志的提交列表。
        if self.git_panel_shown() {
            let list = self.log_parts().list;
            if list.contains(x, y) && x >= list.right() - SCROLLBAR_HIT {
                let (scroll, content) = self.panel_log_extent();
                let thumb = scrollbar_thumb(list, scroll, content)?;
                return Some((Scrollbar::GitPanel, grab(y, thumb.y, thumb.h)));
            }
        }
        // 日志左侧的分支面板。
        if self.log_active() {
            let list = self.log_parts().branches;
            if list.w > 0.0 && list.contains(x, y) && x >= list.right() - SCROLLBAR_HIT {
                let content = self.git.log.branches_max + list.h;
                let thumb = scrollbar_thumb(list, self.git.log.branches_scroll, content)?;
                return Some((Scrollbar::LogBranches, grab(y, thumb.y, thumb.h)));
            }
        }
        // 大纲的符号列表。
        if self.outline_shown() {
            let list = self.outline_list();
            if list.contains(x, y) && x >= list.right() - SCROLLBAR_HIT {
                let content = self.outline_max_scroll() + list.h;
                let thumb = scrollbar_thumb(list, self.panels.outline.scroll, content)?;
                return Some((Scrollbar::Outline, grab(y, thumb.y, thumb.h)));
            }
        }
        // 调试面板的三个列表。
        if let Some(pane) = self.debug_pane_at(x, y) {
            let list = self.debug_parts().list(pane);
            if x >= list.right() - SCROLLBAR_HIT {
                let (scroll, content) = (self.debug_scroll(pane), self.debug_content(pane));
                let thumb = scrollbar_thumb(list, scroll, content)?;
                return Some((Scrollbar::Debug(pane), grab(y, thumb.y, thumb.h)));
            }
        }
        // 问题面板的列表。
        if self.problems_tab_shown() {
            let list = self.problems_list();
            if list.contains(x, y) && x >= list.right() - SCROLLBAR_HIT {
                let thumb = scrollbar_thumb(list, self.problems_scroll(), self.problems_content())?;
                return Some((Scrollbar::Problems, grab(y, thumb.y, thumb.h)));
            }
        }
        // 提交视图中提交历史一组的各行。
        if self.commit_shown()
            && let Some(rows) = self.history_rows_area()
            && rows.contains(x, y)
            && x >= rows.right() - SCROLLBAR_HIT
        {
            let content = self.history_max_scroll() + rows.h;
            let thumb = scrollbar_thumb(rows, self.git.commit.history.drawer.scroll, content)?;
            return Some((Scrollbar::CommitHistory, grab(y, thumb.y, thumb.h)));
        }
        // Git 侧栏里正在显示的改动列表。
        if self.commit_shown() {
            let list = self.commit_parts().list;
            if list.contains(x, y) && x >= list.right() - SCROLLBAR_HIT {
                let content = self.commit_max_scroll() + list.h;
                let thumb = scrollbar_thumb(list, self.git.commit.scroll, content)?;
                return Some((Scrollbar::Commit, grab(y, thumb.y, thumb.h)));
            }
        }

        let tree = self.layout.tree;
        if self.panels.sidebar.visible && tree.contains(x, y) {
            let rows = self.editor.workspace.as_ref().map_or(0, |w| w.rows().len());
            let content = (rows as f32 + 1.0) * TREE_ROW;

            if x >= tree.right() - SCROLLBAR_HIT
                && let Some(thumb) = scrollbar_thumb(tree, self.panels.tree.scroll, content)
            {
                return Some((Scrollbar::Tree, grab(y, thumb.y, thumb.h)));
            }
            if y >= tree.bottom() - SCROLLBAR_HIT
                && let Some(thumb) =
                    hscrollbar_thumb(tree, self.panels.tree.scroll_x, self.panels.tree.content_w)
            {
                return Some((Scrollbar::TreeHorizontal, grab(x, thumb.x, thumb.w)));
            }
            return None;
        }

        if let Some((track, scroll, content)) = self.terminal_scrollbar()
            && track.contains(x, y)
            && self.terminal_shown_at(x, y)
            && x >= track.right() - SCROLLBAR_HIT
        {
            let thumb = scrollbar_thumb(track, scroll, content)?;
            return Some((Scrollbar::Terminal, grab(y, thumb.y, thumb.h)));
        }

        // 预览先于编辑区判断，因为仅预览时两者重叠。
        let preview = self.preview.markdown.area;
        // 标题列表覆盖在预览之上，先于预览判断；图钉按钮所在的位置不属于滚动条。
        let list = &self.preview.markdown.toc_list;
        let pin = crate::app::preview::markdown::TocTarget::Pin;
        if list.track.contains(x, y)
            && x >= list.track.right() - SCROLLBAR_HIT
            && hit(&self.hits.markdown_toc, x, y) != Some(pin)
            && let Some((scroll, content)) = list.scrollbar()
        {
            let thumb = scrollbar_thumb(list.track, scroll, content)?;
            return Some((Scrollbar::MarkdownToc, grab(y, thumb.y, thumb.h)));
        }
        if preview.contains(x, y) {
            // 比正文宽的表格的水平滚动条：位于表格显示区域的底边。
            if let Some(bar) = self.hits.markdown_table_bar
                && bar.track.contains(x, y)
                && y >= bar.track.bottom() - SCROLLBAR_HIT
                && let Some(thumb) =
                    hscrollbar_thumb(bar.track, self.markdown_table_scroll(bar.key), bar.content)
            {
                return Some((Scrollbar::MarkdownTable, grab(x, thumb.x, thumb.w)));
            }
            if x < preview.right() - SCROLLBAR_HIT {
                return None;
            }
            let scroll = self.preview.markdown.scroll();
            let thumb = scrollbar_thumb(preview, scroll, self.preview.markdown.height)?;
            return Some((Scrollbar::Markdown, grab(y, thumb.y, thumb.h)));
        }

        // 表格预览的滚动条位于单元格区域的右边和下边。
        if self.table_at(x, y) {
            let layout = &self.preview.table_layout;
            let (body, scroll) = (layout.body, self.table_scroll());
            if !body.contains(x, y) {
                return None;
            }
            let content = (
                body.w + layout.max_scroll.0,
                body.h + layout.max_scroll.1 as f32,
            );
            if x >= body.right() - SCROLLBAR_HIT {
                let thumb = scrollbar_thumb(body, scroll.1 as f32, content.1)?;
                return Some((Scrollbar::Table, grab(y, thumb.y, thumb.h)));
            }
            if y >= body.bottom() - SCROLLBAR_HIT {
                let thumb = hscrollbar_thumb(body, scroll.0, content.0)?;
                return Some((Scrollbar::TableHorizontal, grab(x, thumb.x, thumb.w)));
            }
            return None;
        }

        let strip = self.preview.pdf.strip;
        if strip.contains(x, y) {
            if x < strip.right() - SCROLLBAR_HIT {
                return None;
            }
            let (scroll, content) = (self.preview.pdf.strip_scroll, self.preview.pdf.strip_height);
            let thumb = scrollbar_thumb(strip, scroll, content)?;
            return Some((Scrollbar::PdfStrip, grab(y, thumb.y, thumb.h)));
        }
        let pdf = self.preview.pdf.area;
        if pdf.contains(x, y) {
            if x < pdf.right() - SCROLLBAR_HIT {
                return None;
            }
            let thumb = scrollbar_thumb(pdf, self.preview.pdf.scroll, self.preview.pdf.height)?;
            return Some((Scrollbar::Pdf, grab(y, thumb.y, thumb.h)));
        }

        let editor = self.scroll_track();
        let doc = self.editor.active()?;
        if editor.contains(x, y) && x >= editor.right() - SCROLLBAR_HIT {
            let scroll = (doc.scroll_line * f64::from(self.fonts.line_height)) as f32;
            let thumb = scrollbar_thumb(editor, scroll, self.content_height())?;
            return Some((Scrollbar::Editor, grab(y, thumb.y, thumb.h)));
        }

        // 差异的横向滚动条都在编辑区底部，合并差异计算其范围要遍历各段。
        if (self.combined_active() || doc.diff.is_some())
            && y < self.layout.editor.bottom() - SCROLLBAR_HIT
        {
            return None;
        }
        if let Some(bars) = self.diff_hscroll() {
            return DIFF_HSCROLL
                .iter()
                .enumerate()
                .find_map(|(side, &(_, bar))| {
                    let (track, thumb) = bars.thumb(side, doc.scroll_x)?;
                    (track.contains(x, y) && y >= track.bottom() - SCROLLBAR_HIT)
                        .then(|| (bar, grab(x, thumb.x, thumb.w)))
                });
        }

        if self.merge_panes_placed()
            && let Some(found) = DIFF_HSCROLL
                .iter()
                .enumerate()
                .find_map(|(side, &(_, bar))| {
                    let (track, scroll_x, max_x) = self.merge_side_hscroll(side)?;
                    let thumb = hscrollbar_thumb(track, scroll_x, track.w + max_x)?;
                    (track.contains(x, y) && y >= track.bottom() - SCROLLBAR_HIT)
                        .then(|| (bar, grab(x, thumb.x, thumb.w)))
                })
        {
            return Some(found);
        }

        let track = self.text_hscroll_track();
        if track.contains(x, y)
            && y >= track.bottom() - SCROLLBAR_HIT
            && let Some(thumb) = hscrollbar_thumb(track, doc.scroll_x, self.text_content_w)
        {
            return Some((Scrollbar::EditorHorizontal, grab(x, thumb.x, thumb.w)));
        }

        None
    }

    /// 滚动条滑块是否以加深的颜色绘制：鼠标位于滑块上，或正在拖动滑块。
    pub(crate) fn scrollbar_active(&self, bar: Scrollbar) -> bool {
        self.pointer.hover == Hover::Scrollbar(bar)
            || matches!(self.pointer.drag, Drag::Scrollbar { bar: dragged, .. } if dragged == bar)
    }

    /// 纵坐标 `y` 是否位于正在显示完整名称的行上；该行位于最上层，覆盖分隔条和文件树的滚动条。
    ///
    /// 只有已展开的行优先。沿边缘上下移动到其他行时，该行尚未展开，滚动条正常响应。
    pub(in crate::app) fn over_tree_overflow_row(&self, y: f32) -> bool {
        self.panels.sidebar.view == SidebarView::Files
            && self
                .panels
                .tree
                .overflow
                .is_some_and(|(rect, _)| (rect.y..rect.bottom()).contains(&y))
    }

    /// 窗口坐标 (`x`, `y`)（逻辑像素）是否位于文件树中显示不全的文件名
    /// 向右展开、覆盖到编辑区上方的区域内。
    pub(in crate::app) fn in_tree_overflow(&self, x: f32, y: f32) -> bool {
        self.panels.sidebar.view == SidebarView::Files
            && self
                .panels
                .tree
                .overflow
                .is_some_and(|(rect, _)| rect.contains(x, y))
    }

    /// 按鼠标当前位置重新判断悬停目标和指针样式；每绘制完一帧调用一次。
    ///
    /// 悬停通常只在鼠标移动时判断。界面因按键而变化（`Esc` 关闭面板、提示条到时消失、输入使
    /// 文字滚动）而鼠标未动时，原悬停目标可能已不存在或已换成其他部件；不重新判断时，下次打开
    /// 面板会高亮上次的行。判断依据刚绘制完的一帧记录的各矩形；悬停变化时再绘制一帧后即稳定。
    pub(in crate::app) fn refresh_hover(&mut self) {
        if !self.pointer.cursor_inside || self.settings.open || self.overlays.has_dialog() {
            return;
        }
        let (x, y) = self.pointer.mouse;
        self.track_markdown_drag_hover(x, y);
        let hover = self.hover_at(x, y);
        if hover != self.pointer.hover {
            self.set_hover(hover);
            self.update_cursor_icon();
        }
        if self.link_modifier() {
            self.update_text_link();
        }
        self.track_tree_segment();
    }

    /// `(x, y)` 处最上层的部件是否遮挡下方且自身没有右键菜单：卡片、补全列表、工具栏、标题
    /// 列表、在文件中查找的对话框和辅助栏的「搜索」标签，以及输入条。右键点在这些部件上时
    /// 不弹出下方部件的菜单。
    pub(in crate::app) fn blocks_context_menu(&self, x: f32, y: f32) -> bool {
        use crate::app::git::merge::MergeTarget;
        let target = self.target_at(x, y);
        // 三栏审阅两侧的逐行追溯在已提交的行上有自己的菜单。
        if matches!(target, Target::Merge(MergeTarget::BlameCell(..))) {
            return self.blamed_line_at(x, y).is_none();
        }
        matches!(
            target,
            Target::Blocked
                | Target::Notice(_)
                | Target::NoticeButton(..)
                | Target::NoticeClose(_)
                | Target::Change(_)
                | Target::Merge(_)
                | Target::Conflict(_)
                | Target::Suggest(_)
                | Target::SelectionTool(_)
                | Target::MarkdownToc(_)
                | Target::SearchDialog(_)
                | Target::SearchDock(_)
                | Target::Prompt
                | Target::Search
        )
    }
}

/// 窗口中某一点上最上层的可交互目标，见 [`App::target_at`]。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Target {
    /// 在文件中查找的对话框中的部位。
    SearchDialog(crate::app::workspace::search_dialog::DialogPart),
    /// 辅助栏的「搜索」标签中的部位。
    SearchDock(crate::app::workspace::search_dialog::DialogPart),
    /// 遮挡下方但此处没有按钮的区域：提示条、卡片的空白处，以及前台以外窗格的标签栏控件。
    ///
    /// 点击时不做任何操作，也不传给下方的部件。
    Blocked,
    /// 提示条上没有按钮的部位，参数是提示的编号；点击时不做任何操作，悬停时推迟提示到期。
    Notice(u64),
    /// 提示条上的按钮，参数是提示的编号。
    NoticeButton(u64, crate::app::NoticeButton),
    /// 提示条上的关闭按钮，参数是提示的编号。
    NoticeClose(u64),
    Change(crate::app::ChangeTarget),
    Merge(crate::app::git::merge::MergeTarget),
    Conflict(crate::app::editor::conflict::ConflictAction),
    /// 快速打开面板内。
    Picker,
    TreeMore,
    /// 滚动条，以及按下时抓住滑块的位置。
    Scrollbar(Scrollbar, f32),
    /// 侧栏中由视图切换、项目名、分支、搜索和提交面板处理的区域，参数为悬停目标。
    Panel(Hover),
    /// PDF 预览缩略图栏中的一页，参数为点击后正文滚动到的位置（逻辑像素）。
    PdfThumb(f32),
    /// 图片标签右下角的 GIF 播放与暂停按钮。
    GifToggle,
    /// PDF 预览右下角工具栏上的按钮。
    PdfTool(crate::app::preview::pdf::PdfTool),
    /// LaTeX 预览右上角的编译状态：点击列出各处错误。
    LatexStatus,
    /// 行号栏里 LaTeX 编译出错的红点：悬停说明错误，点击把光标移到这一行。
    LatexProblem(usize),
    /// 按住 ⌘ 点击编译出的 PDF：回到源码。
    LatexSource,
    /// 跳转条，或正在输入名称的行。
    Prompt,
    Search,
    Splitter,
    /// 编辑区和右侧 Maven 工具窗口之间的间距。
    MavenDivider,
    TreeTool(crate::layout::TreeTool),
    ProjectName,
    /// 窗口最上方 IDE 工具栏上的按钮。
    Toolbar(crate::app::ToolbarButton),
    /// 左侧活动栏上的按钮。
    Rail(crate::app::RailButton),
    SidebarButton,
    /// 标签栏最左端的「后退」（`false`）或「前进」（`true`）按钮。
    TabNav(bool),
    NewTab,
    /// 标签栏无法容纳全部标签时显示在最右端的「⌄」。
    TabList,
    /// 打开预览提供者列表。
    PreviewProviders,
    /// 标签栏右端「源代码 / 分栏 / 预览」三段切换中的一段。
    Preview(winc_editor::PreviewMode),
    /// 栏上的内置按钮或插件按钮。
    BarButton(BarButtonId),
    /// Markdown 预览中的链接，参数为其在本帧 `links` 中的下标。
    MarkdownLink(usize),
    /// 链接地址补全列表的一行，参数为行号。
    Suggest(usize),
    /// 格式工具栏中的按钮。
    SelectionTool(crate::app::preview::markdown::toolbar::Tool),
    MarkdownToc(crate::app::preview::markdown::TocTarget),
    /// Markdown 预览中可以选择文字的区域；参数为鼠标下的链接或带标题的图片。
    MarkdownText(Option<MarkdownTip>),
    /// Markdown 预览中可拖动单元的把手。
    MarkdownHandle(crate::app::preview::markdown::drag::Element),
    /// Markdown 预览中拖动把手上方或下方的插入块按钮。
    MarkdownInsert(
        crate::app::preview::markdown::drag::Element,
        crate::app::preview::markdown::drag::InsertSide,
    ),
    /// 可编辑的预览中图片的把手。
    ImageHandle,
    /// 标签，参数为标签下标与是否位于关闭按钮上。
    Tab(usize, bool),
    /// 概览标尺上的改动，参数为改动块的序号。
    RulerChange(usize),
    /// 诊断卡片中的「快速修复」。
    LspFix,
    /// 诊断卡片中的复制按钮。
    LspCopy,
    /// 语言提示卡片及其与所附一行之间的空隙，参数为卡片在本帧命中范围中的序号。
    LspTip(usize),
    /// 状态栏路径中的一段，参数为段号（从 0 起）。
    Crumb(usize),
    /// 状态栏右侧的一项。
    Status(crate::app::StatusItem),
    /// 状态栏中被截短的消息：悬停时提示全文，点击时不做任何操作。
    StatusMessage,
    /// 顶栏空白处，按下后拖动窗口。
    TitleBar,
    /// 应用绘制的标题栏上的窗口按钮。
    WindowControl(WindowControl),
    /// 可拖动以改变窗口大小的边缘，参数为方向。
    ResizeEdge(winit::window::ResizeDirection),
    /// 文件树（含向右展开显示全名的区域），参数为鼠标所在的行。
    Tree(Option<usize>),
    Placeholder(crate::app::PlaceholderAction),
    /// 插件页面中的按钮，参数是按钮在本帧命中范围中的序号。
    PluginPage(usize),
    Diff(crate::app::DiffTarget),
    Log(crate::app::git::log::LogTarget),
    Start(crate::app::StartAction),
    Sticky(crate::app::editor::sticky::StickyRow),
    /// 折叠处，参数为行号（从 0 起）。
    Folded(usize),
    /// 超长行截断说明中的「显示整行」，参数为行号（从 0 起）。
    LongLine(usize),
    /// 逐行追溯的标注，参数为行号（从 0 起）。
    Blame(usize),
    /// 行尾当前行追溯的标注，参数为行号（从 0 起）。
    InlineBlame(usize),
    /// 行尾追溯卡片上按钮以外的部分。
    BlameCard,
    /// 行尾追溯卡片中的「查看提交」，参数为行号。
    BlameOpen(usize),
    /// 行号栏上标出的改动，参数为改动块的序号。
    ChangeMark(usize),
    /// `.http` 文件行号栏中发送请求的按钮，参数为请求行的行号（从 0 起）。
    HttpRun(usize),
    /// 插件在行尾或行号栏显示的标注。
    PluginNote(crate::app::plugins::code::NoteKey),
    /// 行号栏（包含折叠箭头）。
    Gutter,
    /// 行号栏左侧设置断点的位置，参数是行（从 0 起）。
    Breakpoint(usize),
    /// 日志详情中的文字。
    LogText,
    Editor,
    /// 图片或 SVG 的预览区域。
    Picture,
    /// 分栏时的表格：点击后键盘作用于表格。只看预览时表格位于编辑区，属于 [`Target::Editor`]。
    Table,
    /// 终端面板。
    Terminal,
    /// 编辑区与指定停靠面板之间的间距。
    TerminalDivider(crate::app::terminal::Dock),
    /// 编辑区与插件面板之间的间距。
    PluginPanelDivider,
    /// Git 面板中可点击的位置。
    GitPanel(crate::app::git::panel::PanelHit),
    /// Maven 工具窗口里的可点击目标（`hits.maven` 中的下标）。
    Maven(usize),
    /// 文件视图中大纲标题行的上沿。
    OutlineDivider,
    /// 文件树下方第几个插件收缩栏的上沿。
    SectionDivider(usize),
    /// 提交视图中提交历史、工作树或储藏区域的上沿分隔线。
    CommitDrawerDivider(crate::app::git::commit::CommitDrawer),
    /// 分栏预览中间的分隔线。
    SplitDivider,
    /// 编辑区窗格之间的第几道分隔线。
    PaneDivider(usize),
    /// 拆分的终端标签中第几条分隔线。
    TerminalSplit(usize),
    /// 终端分栏之间的第几条分隔线。
    TerminalGroupSplit(usize),
    /// 第几栏竖向终端列表的左边缘。
    TerminalListEdge(usize),
    /// 编辑区右侧的缩略图。
    Minimap,
    /// 终端面板标签栏上的按钮。
    TerminalHeader(crate::app::terminal::HeaderHit),
    /// 「未提交的更改」标签上的段头、按钮。
    Combined(crate::app::git::combined::CombinedHit),
    /// 「未提交的更改」标签里没有可点的东西的地方。
    CombinedBody,
    /// 终端中命令块的色带与吸顶的命令行。
    TerminalBlock(crate::app::terminal::BlockHit),
    None,
}

/// 抓取滑块的位置（到滑块起点的距离）；点在滑块之外时抓住滑块中点。
fn scrollbar_grab(pos: f32, start: f32, len: f32) -> f32 {
    if (start..start + len).contains(&pos) {
        pos - start
    } else {
        len / 2.0
    }
}

/// Markdown 预览正文区域悬停时附带的提示目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app::input::mouse) enum MarkdownTip {
    /// 可编辑的预览中鼠标下的链接（单击放置光标，`⌘`/`Ctrl` 单击才打开）。
    Link(usize),
    /// 带有 `title` 属性的图片。
    Image(usize),
}
