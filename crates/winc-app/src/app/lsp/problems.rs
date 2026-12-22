//! 问题面板：辅助栏中的一个标签，按文件列出语言服务器和插件报告的错误与警告，点击打开所在的
//! 位置。
//!
//! 面板不接受键盘焦点。列表只在面板显示时汇总，诊断和已打开的文档都没有变化时沿用上一次的。

use std::hash::{Hash, Hasher};

use cpui_render::Rect;
use winc_lsp::Severity;

use super::commands::Problem;
use super::*;
use crate::app::workspace::aux_tabs::AuxTab;
use winc_theme::TREE_ROW;

/// 面板最多列出的诊断数（条）：汇总和排版的开销随之有界。
const PANEL_PROBLEMS: usize = 1000;
/// 提示中诊断说明的最大字符数。
const TIP_CHARS: usize = 1000;

/// 列表中的一行。
#[derive(Debug)]
pub(crate) enum ProblemRow {
    /// 文件的路径和其中列出的条数。
    File(String, usize),
    /// 第几条诊断。
    Item(usize),
    /// 超过上限而未列出的条数。
    Hidden(usize),
}

/// 面板的状态。
#[derive(Default)]
pub(in crate::app) struct ProblemsPanel {
    /// 辅助栏中有问题标签。
    open: bool,
    /// 标签是所在面板正在显示的一个。
    pub(in crate::app) in_panel: bool,
    /// 用户移到右侧（`true`）或下方的辅助栏，没有移动过时在默认面板。
    pub(in crate::app) right: Option<bool>,
    /// 滚动位置（逻辑像素）。
    pub(in crate::app) scroll: f32,
    /// 汇总 `problems` 时的摘要。
    digest: Option<u64>,
    /// 列出的诊断，同一文件的相邻。
    problems: Vec<Problem>,
    /// 列表的各行。
    rows: Vec<ProblemRow>,
}

impl App {
    /// 问题面板是否可用：语言服务模块和设置中的问题面板都开着（`lsp.problems`，默认关闭）。
    pub(crate) fn lsp_problems_enabled(&self) -> bool {
        self.lsp_enabled() && self.config.lsp_problems == Some(true)
    }

    /// 辅助栏中是否有问题标签。
    pub(in crate::app) fn problems_tab_open(&self) -> bool {
        self.lsp.panel.open && self.lsp_problems_enabled()
    }

    /// 问题标签正在显示。
    pub(crate) fn problems_tab_shown(&self) -> bool {
        self.lsp.panel.in_panel
            && self.problems_tab_open()
            && (self.terminal).dock_visible(self.aux_tab_dock(AuxTab::Problems))
    }

    /// 在辅助栏中显示问题面板，焦点不进入面板。
    pub(in crate::app) fn show_problems_tab(&mut self) {
        if !self.lsp_problems_enabled() {
            return;
        }
        self.lsp.panel.open = true;
        if !self.problems_tab_shown() {
            self.show_passive_tab(AuxTab::Problems);
        }
    }

    /// 状态栏的问题面板开关：面板显示着时关闭，否则显示。
    pub(in crate::app) fn click_problems_button(&mut self) {
        if self.problems_tab_shown() {
            self.close_problems_tab();
        } else {
            self.show_problems_tab();
        }
    }

    /// 问题面板不再可用时关闭问题标签。
    pub(in crate::app) fn sync_problems_tab(&mut self) {
        if self.lsp.panel.open && !self.lsp_problems_enabled() {
            self.close_problems_tab();
        }
    }

    /// 关闭问题标签。
    pub(in crate::app) fn close_problems_tab(&mut self) {
        let shown = self.problems_tab_shown();
        let dock = self.aux_tab_dock(AuxTab::Problems);
        let panel = &mut self.lsp.panel;
        let open = panel.open;
        *panel = ProblemsPanel {
            right: panel.right,
            ..ProblemsPanel::default()
        };
        if shown || open && !self.terminal.dock_has_tabs(dock) {
            self.after_aux_tab_closed(dock);
        }
    }

    /// 返回列表所在的区域，即标签栏以下的整个面板。
    pub(crate) fn problems_list(&self) -> Rect {
        let card = self.terminal_dock_card(self.aux_tab_dock(AuxTab::Problems));
        let top = card.y + crate::app::terminal::header_height(card);
        Rect::new(card.x, top, card.w, (card.bottom() - top).max(0.0))
    }

    /// 返回列表全部内容的高度（逻辑像素）。
    pub(crate) fn problems_content(&self) -> f32 {
        self.lsp.panel.rows.len() as f32 * TREE_ROW
    }

    /// 返回列表的最大滚动位置。
    pub(crate) fn problems_max_scroll(&self) -> f32 {
        (self.problems_content() - self.problems_list().h).max(0.0)
    }

    /// 返回列表的滚动位置，不超过内容的末尾。
    pub(crate) fn problems_scroll(&self) -> f32 {
        self.lsp.panel.scroll.min(self.problems_max_scroll())
    }

    /// 返回列表的各行。
    pub(crate) fn problem_rows(&self) -> &[ProblemRow] {
        &self.lsp.panel.rows
    }

    /// 返回第 `index` 条诊断的级别、说明和行号（从 0 起）。
    pub(crate) fn problem(&self, index: usize) -> Option<(Option<Severity>, &str, usize)> {
        let problem = self.lsp.panel.problems.get(index)?;
        Some((problem.severity, &problem.message, problem.position.line))
    }

    /// 返回鼠标停在第 `index` 条诊断上时的提示，即完整的说明。
    pub(crate) fn problem_tip(&self, index: usize) -> Option<String> {
        let (_, message, _) = self.problem(index)?;
        let mut tip: String = message.chars().take(TIP_CHARS).collect();
        if tip.len() < message.len() {
            tip.push('…');
        }
        Some(tip)
    }

    /// 按下面板中的一处：打开该处诊断所在的位置。
    pub(in crate::app) fn press_problem(&mut self, x: f32, y: f32) {
        let hit = (self.hits.problems.iter()).find(|(rect, _)| rect.contains(x, y));
        let Some(problem) = hit.and_then(|&(_, index)| self.lsp.panel.problems.get(index)) else {
            return;
        };
        self.show_problem(problem.clone());
    }

    /// 诊断、已打开的文档或打开的目录变化后重新汇总列表，绘制面板之前调用。
    pub(crate) fn refresh_problems(&mut self) {
        let mut hasher = std::hash::DefaultHasher::new();
        (self.lsp_hub().borrow().diagnostics_revision()).hash(&mut hasher);
        self.lsp.diagnostics_revision.hash(&mut hasher);
        self.editor.root().hash(&mut hasher);
        for doc in &self.editor.documents {
            (doc.id, doc.revision).hash(&mut hasher);
        }
        let digest = Some(hasher.finish());
        if self.lsp.panel.digest == digest {
            return;
        }
        let (problems, hidden) = self.lsp_problems(PANEL_PROBLEMS, Some(Severity::Warning));
        let mut rows = Vec::new();
        let mut index = 0;
        for group in problems.chunk_by(|a, b| a.path == b.path) {
            let path = winc_editor::display_path(&group[0].path, self.editor.root());
            rows.push(ProblemRow::File(path, group.len()));
            rows.extend((index..index + group.len()).map(ProblemRow::Item));
            index += group.len();
        }
        if hidden > 0 {
            rows.push(ProblemRow::Hidden(hidden));
        }
        let panel = &mut self.lsp.panel;
        (panel.digest, panel.problems, panel.rows) = (digest, problems, rows);
    }
}
