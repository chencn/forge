//! 筛选：按文字、分支、作者、日期、路径，以及一个文件的历史。

use winc_core::Lines;

use super::*;
use crate::app::input::context_menu::MenuEntry;

use crate::app::scroll::set_scroll_line;

/// 标题栏的一个筛选下拉；按声明的顺序从左到右排。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LogPill {
    /// 仓库；多仓库时显示，用于切换查看主仓或子仓的提交记录。
    Repo,
    /// 分支。
    Branch,
    /// 作者。
    Author,
    /// 日期。
    Date,
    /// 路径；文件历史没有。
    Path,
}

impl LogPill {
    /// 全部筛选下拉。
    pub(crate) const ALL: [LogPill; 5] = [
        LogPill::Repo,
        LogPill::Branch,
        LogPill::Author,
        LogPill::Date,
        LogPill::Path,
    ];

    /// 候选项的文字。引用类型由图标区分，完整名称和路径规格只用于查询。
    pub(crate) fn label(self, item: &str) -> &str {
        match self {
            Self::Branch => item
                .strip_prefix("refs/heads/")
                .or_else(|| item.strip_prefix("refs/remotes/"))
                .or_else(|| item.strip_prefix("refs/tags/")),
            Self::Path => item.strip_prefix(":(literal)"),
            _ => None,
        }
        .unwrap_or(item)
    }
}

/// 提交树中的路径按字面匹配，手动输入的通配符仍交给 Git 解析。
pub(super) fn log_path_spec(path: String) -> String {
    if path.starts_with(':') || path.contains(['[', '*', '?', '\\']) {
        format!(":(literal){path}")
    } else {
        path
    }
}

/// 日期菜单里「最近几天」的几项（天）：最近 24 小时、一周、30 天、一年。自选日期区间要用日历
/// 选择，这里以这几项常用的范围代替。
const LOG_SINCE_DAYS: [u32; 4] = [1, 7, 30, 365];

/// 「最近 `days` 天」在日期菜单和标题栏里的写法。
pub(crate) fn since_label(days: u32) -> String {
    match days {
        1 => t!("menu-log-last-day").to_owned(),
        365 => t!("menu-log-last-year").to_owned(),
        _ => t!("menu-log-last-days", count = days),
    }
}

impl App {
    /// 当前打开的筛选项，用于面板定位和标题栏的按下样式。
    pub(crate) fn active_log_filter(&self) -> Option<LogPill> {
        if let Some(list) = &self.overlays.picker.log_choices {
            return Some(list.pill);
        }
        if self.branch_picker_from(crate::app::GitAnchor::Log) {
            return Some(LogPill::Branch);
        }
        (self.overlays.context_menu.as_ref()?.target == MenuTarget::LogDate)
            .then_some(LogPill::Date)
    }

    pub(in crate::app) fn log_date_menu() -> Vec<MenuEntry> {
        let item = |days| MenuEntry::Item(MenuCommand::LogSince(days), true);
        let mut menu = vec![item(0), MenuEntry::Separator];
        menu.extend(LOG_SINCE_DAYS.map(item));
        menu
    }

    /// 所选代码的历史只有一个起点，未指定分支时使用 HEAD。
    pub(crate) fn log_line_history(&self) -> bool {
        self.log_view().is_some_and(|v| v.query.lines.is_some())
    }

    /// 当前日志只按一个分支筛选时的那个分支；没按分支筛选、或选了几个分支时为 `None`。
    pub(crate) fn log_branch_filter(&self) -> Option<&str> {
        let query = &self.log_view()?.query;
        match query.branches.as_slice() {
            [] if query.lines.is_some() => Some("HEAD"),
            [one] => Some(one.as_str()),
            _ => None,
        }
    }

    /// 打开文件 `path` 的历史：一个只看改过这个文件的提交的日志标签（跟着改名往前找）；已经
    /// 开着就切过去。
    pub(in crate::app) fn git_file_history(&mut self, path: &Path) {
        self.open_history(path, None);
    }

    /// 当前文件中选中的几行（没有选区时是光标所在的一行）的历史（命令「Git：显示所选代码的
    /// 历史」）：只看改过这几行的提交。
    ///
    /// `git log -L` 按 `HEAD` 中的行号查找：未提交的改动先按与 `HEAD` 的差异换算，新加的行
    /// 换成它所在位置在 `HEAD` 中的那一行。
    pub(in crate::app) fn git_selection_history(&mut self) {
        self.fresh_line_changes();
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(path) = doc.path.clone() else {
            self.flash(t!("git-no-file-in-tab"));
            return;
        };
        let text = doc.text();
        let (from, to) = (doc.selection.from(), doc.selection.to());
        let first = text.line_of(from);
        // 选区结束在下一行行首时，那一行没有被选中。
        let last = match text.line_of(to) {
            line if line > first && text.line_start(line) == to => line - 1,
            line => line,
        };
        let hunks = self.git.changes.hunks(doc.id);
        let range = (head_line(hunks, first) + 1, head_line(hunks, last) + 1);
        self.open_history(&path, Some(range));
    }

    /// 打开文件 `path` 的历史标签；`lines` 是只看的行范围（见 [`LogQuery::lines`]）。
    fn open_history(&mut self, path: &Path, lines: Option<(usize, usize)>) {
        // 文件所在的仓库，不一定是当前仓库；切到历史标签时当前仓库跟过去（`git_follow_active`）。
        if let Some((root, path)) = self.repo_of(path) {
            self.open_history_in(root, path, lines);
            return;
        }
        if !self.git_enabled() {
            self.flash_no_history_repository();
            return;
        }
        // 未打开目录（或文件位于工作区之外）时，从文件所在目录逐级向上查找最近的 Git 仓库，
        // 仅打开该文件的历史，不加载项目也不改动其他标签页的当前仓库。
        if winc_backend::is_remote(path) {
            let path = path.to_path_buf();
            let sender = self.git.log.results.0.clone();
            self.spawn_blocking_then(UserEvent::GitLog, move || {
                let root = path.parent().and_then(winc_editor::git::find_root);
                let _ = sender.send(Loaded::HistoryRoot { path, lines, root });
            });
            return;
        }
        let Some((root, path)) = self.discover_file_repo(path) else {
            self.flash_no_history_repository();
            return;
        };
        self.open_history_in(root, path, lines);
    }

    /// 本地文件虽不在已知工作区仓库中，但启用了 Git 模块且向上能找到所属仓库时返回 `true`。
    pub(in crate::app) fn has_standalone_file_history(&self, path: Option<&Path>) -> bool {
        self.git_enabled()
            && path.is_some_and(|p| {
                !winc_backend::is_remote(p) && self.discover_file_repo(p).is_some()
            })
    }

    /// 本地文件不在已知工作区仓库中时，从其所在目录逐级向上查找最近的 Git 仓库。
    pub(in crate::app) fn discover_file_repo(&self, path: &Path) -> Option<(PathBuf, PathBuf)> {
        let find = |candidate: &Path| {
            let root = candidate.parent().and_then(winc_editor::git::find_root)?;
            Some((root, candidate.to_path_buf()))
        };
        find(path)
            .or_else(|| {
                let doc_path = self.editor.document_path(path);
                (doc_path != path).then(|| find(&doc_path)).flatten()
            })
            .or_else(|| {
                let real = winc_editor::canonical_path(path);
                (real != path).then(|| find(&real)).flatten()
            })
    }

    pub(super) fn flash_no_history_repository(&mut self) {
        self.flash(match self.git.root {
            Some(_) => t!("git-file-outside-repository"),
            None => t!("git-not-a-repository"),
        });
    }

    /// 在已知仓库 `root` 中打开文件 `path` 的历史标签。
    pub(super) fn open_history_in(
        &mut self,
        root: PathBuf,
        path: PathBuf,
        lines: Option<(usize, usize)>,
    ) {
        let title = match lines {
            Some((start, end)) => {
                let name = winc_editor::display_name(&path);
                let (start, end) = (start.to_string(), end.to_string());
                t!(
                    "git-lines-history-title",
                    name = name,
                    start = start,
                    end = end
                )
            }
            None => history_title(&path),
        };
        let (id, _) = self.open_log_document(&title);
        let Some(doc) = self.git.panel.doc_mut(&mut self.editor, id) else {
            return;
        };
        // 同名的另一个文件的历史占着这个标签时换成这个文件的。
        if let Some(view) = doc.log.as_deref_mut()
            && (view.root.as_ref() != Some(&root)
                || view.query.path.as_ref() != Some(&path)
                || view.query.lines != lines)
        {
            view.restart(Some(root), Vec::new());
            view.query.path = Some(path);
            view.query.lines = lines;
            set_scroll_line(doc, 0.0);
            self.git.log.forget(id);
            self.load_log(id);
        }
        self.sync_log_filter();
        self.set_focus(self.log_focus());
        self.follow_panel_history();
        self.relayout();
        self.leave_unshown_panel();
        self.request_redraw();
    }

    /// 当前编辑的文件的历史（命令「Git：显示当前文件的历史」）。
    pub(in crate::app) fn git_current_file_history(&mut self) {
        match self.editor.active().and_then(|d| d.path.clone()) {
            Some(path) => self.git_file_history(&path),
            None => self.flash(t!("git-no-file-in-tab")),
        }
    }

    /// 筛选输入框里的文字变了：当前日志按新的文字从头再取。
    pub(in crate::app) fn log_filter_changed(&mut self) {
        let text = self.git.log.filter.text().to_owned();
        // 改了筛选文字即离开转到的提交，不再固定它。
        self.change_log_query(|q| {
            q.text = text;
            q.pin = None;
        });
    }

    /// 改当前日志的筛选条件，从头再取。
    pub(in crate::app) fn change_log_query(&mut self, change: impl FnOnce(&mut LogQuery)) {
        let Some(doc) = self.log_doc_mut() else {
            return;
        };
        let id = doc.id;
        let Some(view) = doc.log.as_deref_mut() else {
            return;
        };
        let before = view.query.clone();
        change(&mut view.query);
        if view.query != before {
            // 选着的提交留着：新的结果里还有它就继续选它，详情一栏不在每次输入时先清空。
            view.reset();
            set_scroll_line(doc, 0.0);
            self.git.log.seek.take_if(|(doc, _)| *doc == id);
            self.load_log(id);
        }
        self.request_redraw();
    }

    /// 当前日志标签的筛选输入框里该有的文字（切换标签时换过来）。
    pub(crate) fn sync_log_filter(&mut self) {
        if self.focus == Focus::LogFilter {
            return;
        }
        let text = self
            .log_doc()
            .and_then(|d| d.log.as_deref())
            .map(|v| v.query.text.clone());
        if let Some(text) = text
            && self.git.log.filter.text() != text
        {
            self.git.log.filter.set_text(&text);
        }
    }

    /// 日志标题栏输入框（提交筛选、分支搜索）里的按键：`Esc` 有文字时清空、没有时回到列表，
    /// 回车、`↓` 回到列表，其余交给输入框。
    pub(in crate::app) fn on_key_log_field(
        &mut self,
        event: &winit::event::KeyEvent,
        base: &str,
        cmd: bool,
    ) {
        let typed = self.focused_field().is_some_and(|f| !f.text().is_empty());
        match &event.logical_key {
            Key::Named(NamedKey::Escape) if typed => {
                self.edit_field(|f| {
                    f.set_text("");
                    true
                });
            }
            Key::Named(NamedKey::Escape | NamedKey::Enter | NamedKey::ArrowDown) => {
                self.set_focus(self.log_focus());
                self.request_redraw();
            }
            _ => self.on_key_field(event, base, cmd),
        }
    }
}

/// 把当前文本的第 `line` 行（从 0 起）换成 `HEAD` 中对应的行：`hunks` 是从 `HEAD` 到当前文本的
/// 改动。改动之后的行按前面增减的行数平移；落在改动里的行换成这段改动在 `HEAD` 中的开头，
/// 那段在 `HEAD` 中没有内容（新加的行）时是它前面的一行。
pub(crate) fn head_line(hunks: &[winc_core::diff::LineHunk], line: usize) -> usize {
    let mut shift: isize = 0;
    for hunk in hunks {
        if line < hunk.new.start {
            break;
        }
        if line < hunk.new.end {
            return match hunk.old.is_empty() {
                true => hunk.old.start.saturating_sub(1),
                false => hunk.old.start,
            };
        }
        shift += hunk.old.len() as isize - hunk.new.len() as isize;
    }
    line.saturating_add_signed(shift)
}
