//! Git 的表单对话框：「新建工作树」「新建分支」「推送」「拉取」等。
//!
//! 窗口正中的功能对话框，填名称、选起点，按「创建」执行；和设置浮层同属模态卡片，各种表单共用一套
//! 状态、几何和绘制，只是行和选项不同（[`FormKind`]）。`git`、`ssh` 的输入请求同样使用该对话框。
//! 新建分支或工作树时，「基于」通过浮在表单上方的分支选择器搜索和选择。
//! 按「创建」执行的操作随输入的名称变化（[`FormPlan`]）：新建工作树时可能是新建分支、签出已有的、
//! 跟踪远程的，或者已经在别的工作树里签出着（主按钮换成「打开」）；不能做的原因写在框里。

pub(crate) mod branches;

use std::path::PathBuf;
use std::sync::{Arc, PoisonError};

use crate::app::git::{PushPreview, PushRepoEntry};
use winc_editor::git::{TransferPreview, unique_dir};
use winc_i18n::t;

use super::branch::{local_name, split_upstream};
pub(crate) use super::commit::PushSource;
use super::commit::{PUSH_PREVIEW, PushIntent};
use super::log::short;
use super::question::QuestionView;
use super::rebase::RebaseForm;
use super::worktree::NameTarget;
use crate::app::animation::{CONFIRM_MOTION, Clock};
use crate::app::editor::find::ref_name_field;
use crate::app::{App, Focus, Hover, TextField, UserEvent};
use crate::askpass::Prompt;
use winc_layout::{DialogLayout, DialogPart};

/// 表单对话框是哪一种。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FormKind {
    /// 新建工作树：分支、基于、位置，复制被忽略的文件、在新窗口中打开。
    Worktree,
    /// 新建分支：名称、基于，创建后签出。
    ///
    /// `at` 是日志里选的提交（完整的提交号），从它新建时「基于」不能改；`None` 时「基于」可以
    /// 选分支。
    Branch { at: Option<String> },
    /// `git`、`ssh` 的输入请求，见 [`super::question`]；请求来自远端主机上的命令时，后一项是
    /// 那台主机。
    Question(Prompt, Option<String>),
    /// 克隆仓库：地址、名称、位置。
    Clone(super::clone::CloneForm),
    /// 从 Git 地址安装或更新插件。
    PluginGit(crate::app::plugins::PluginGitForm),
    /// 新建插件：标识、名称、位置，见 [`crate::app::plugins`]。`code` 为真时生成代码插件。
    NewPlugin { code: bool },
    /// 新建标签：名称、说明（可不填）；`at` 是标签指向的提交（完整的提交号）。
    Tag { at: String },
    /// 添加远程仓库，或修改 `editing` 的地址。
    Remote { editing: Option<String> },
    /// 在 Git 日志中转到一个提交：输入提交号、分支名或标签名。
    GoToRevision,
    /// 把 Git 日志中的提交 `commit` 与输入的提交号、分支名或标签名比较。
    CompareRevision { commit: String },
    /// 手动添加仓库：输入仓库中一个目录的路径，绝对路径或相对于打开的目录。
    AddRepository,
    /// 为指定的最近目录或项目设置别名。
    RenameGroup(PathBuf),
    /// 交互式变基。
    Rebase(Box<RebaseForm>),
    /// 连接远端主机：主机、端口，见 [`crate::app::remote`]。
    Connect,
    /// 把这台远端主机上的端口转发到本机：远端的端口、本机的端口。
    ForwardPort(winc_backend::Target),
    /// 推送或拉取：远程、分支、会送出或带来的提交；推送可一并推送标签，拉取可选变基。
    Transfer(Box<TransferForm>),
}

impl FormKind {
    /// 表单操作是否作用于当前仓库（仓库切换后需关闭，避免误操作到新仓库）。
    pub(in crate::app) fn is_git_repository_scoped(&self) -> bool {
        matches!(
            self,
            Self::Worktree
                | Self::Branch { .. }
                | Self::Tag { .. }
                | Self::Remote { .. }
                | Self::GoToRevision
                | Self::CompareRevision { .. }
                | Self::Rebase(..)
                | Self::Transfer(..)
        )
    }
}

/// 推送或拉取对话框的方向。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Direction {
    /// 推送、发布或同步。
    Push(PushIntent),
    /// 从选的远程分支拉取到当前分支。
    Pull,
}

/// 推送或拉取对话框打开时的内容。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TransferForm {
    /// 推送还是拉取。
    pub direction: Direction,
    /// 源分支的名字：当前分支（游离时为 `HEAD`），或推送的本地分支。
    pub branch: String,
    /// 默认的远程：上游所在的远程，发布时是选出的远程。
    pub remote: String,
    /// 默认的远程分支：上游的分支名，没有上游时与当前分支同名。
    pub target: String,
    /// 当前目标的预览，等待后台读取时为 `None`。
    pub commits: Option<TransferPreview>,
    /// 最近一次请求的目标（远程、分支）。
    read_for: (String, String),
    /// 提交列表占的行数：打开以来最多的一次，改目标时对话框不忽高忽低。
    pub rows: usize,
    /// 推送的源；拉取时是 [`PushSource::Head`]。
    pub source: PushSource,
    /// 多仓库「推送提交」对话框中的全部仓库列表（非空时使用统一的多仓库批量推送版式）。
    pub repos: Vec<PushRepoEntry>,
    /// 多仓库推送列表的滚动量（逻辑像素），使用时按内容的高度收紧。
    pub scroll: f32,
    /// 是否手动编辑过目标分支。
    edited: bool,
    /// 编辑目标分支后显示的候选列表。
    pub(crate) suggestions: Option<Box<branches::Suggestions>>,
}

impl Eq for TransferForm {}

/// 多仓库推送列表中每个仓库最多展开展示的提交标题行数。
pub(crate) const MULTI_PUSH_SUBJECTS: usize = 3;

impl TransferForm {
    /// 是否使用多仓库统一推送版式。
    pub(crate) fn is_multi_push(&self) -> bool {
        !self.repos.is_empty()
    }

    /// 多仓库推送中当前勾选的仓库数量。
    pub(crate) fn checked_repo_count(&self) -> usize {
        self.repos.iter().filter(|r| r.checked).count()
    }

    /// 单个仓库在多仓库列表下占用的提交预览行数。
    pub(crate) fn repo_commit_lines(repo: &PushRepoEntry) -> usize {
        let shown = repo.commits.subjects.len().min(MULTI_PUSH_SUBJECTS);
        if shown == 0 {
            return 0;
        }
        shown + usize::from(repo.commits.total > shown)
    }
}

/// 提交号、分支名和标签名不能含空白或以 `-` 开头。
fn invalid_revision(name: &str) -> bool {
    name.starts_with('-') || name.contains(char::is_whitespace)
}

/// 每个提交标题一行，未列出的提交另占一行，读取中或没有提交时保留一行说明。
fn preview_rows(commits: Option<&TransferPreview>) -> usize {
    let Some(commits) = commits else { return 1 };
    let shown = commits.subjects.len();
    (shown + usize::from(commits.total > shown)).max(1)
}

impl FormKind {
    /// 返回使用询问对话框版式的表单的内容；其他表单返回 `None`。
    pub(crate) fn view(&self) -> Option<QuestionView> {
        match self {
            FormKind::Question(prompt, origin) => Some(QuestionView::of(prompt, origin.as_deref())),
            FormKind::Remote { editing } => Some(QuestionView::remote(editing.as_deref())),
            FormKind::Tag { at } => Some(QuestionView::new_tag(at)),
            FormKind::Connect => Some(QuestionView::connect()),
            FormKind::ForwardPort(target) => {
                Some(QuestionView::forward_port(&target.display_name()))
            }
            FormKind::GoToRevision => Some(QuestionView::go_to_revision()),
            FormKind::CompareRevision { commit } => Some(QuestionView::compare_revision(commit)),
            FormKind::AddRepository => Some(QuestionView::add_repository()),
            FormKind::RenameGroup(_) => Some(QuestionView::rename_group()),
            FormKind::Worktree
            | FormKind::Branch { .. }
            | FormKind::Clone(_)
            | FormKind::PluginGit(_)
            | FormKind::NewPlugin { .. }
            | FormKind::Transfer(_)
            | FormKind::Rebase(_) => None,
        }
    }
}

/// 表单对话框的状态。
pub(crate) struct FormDialog {
    /// 哪一种。
    pub kind: FormKind,
    /// 名称的输入框；打开对话框时就在这里输入。
    pub name: TextField,
    /// 询问对话框的第二个输入框：登录的密码（遮盖）、远程仓库的地址；其他表单不显示。
    pub second: TextField,
    /// 连接对话框的第三个输入框：密钥文件；其他表单不显示。
    pub third: TextField,
    /// 新分支从哪个分支开始；`None` 是当前分支（游离时是当前提交）。
    pub base: Option<String>,
    /// 用「位置」右端的目录按钮选的目录，工作树建在它下面；`None` 是默认位置（见
    /// [`App::new_worktree_dir`]）。
    pub folder: Option<PathBuf>,
    /// 是否复制配置 `git.worktreeCopy` 匹配的被忽略的文件。
    pub copy: bool,
    /// 工作树建好以后在新窗口打开（`false` 是当前窗口换过去）。
    pub new_window: bool,
    /// 分支建好以后签出它。
    pub checkout: bool,
    /// 新建分支时是否跟踪远程分支；推送时是否使用带租约的强制推送。
    pub track: bool,
    /// 鼠标悬停的部件。
    pub hover: Option<DialogPart>,
    /// 键盘焦点所在的部件。
    ///
    /// `Tab` 在名称、基于、选择目录、各个选项和两个按钮之间循环，空格、回车激活该部件；
    /// 焦点在名称（[`DialogPart::Branch`]）上时，键入的文字进入输入框。
    pub focus: DialogPart,
    /// 当前是否由键盘导航触发焦点；仅在键盘导航时绘制按钮与控件外的焦点环。
    pub keyboard: bool,
    /// 按下「创建」后仍在执行的 git 操作的编号（`BranchState::started`）。
    ///
    /// 操作完成后才关闭对话框；失败时保留对话框，并将原因写入 `error`。
    pub running: Option<u64>,
    /// 上一次提交失败的原因，修改表单内容时清空。
    pub error: Option<String>,
    /// 主按钮按字定宽时这一帧的目标宽度（逻辑像素，见 [`App::track_confirm_width`]）；按钮
    /// 固定宽度、或还没有绘制过时为 `None`。
    pub confirm_width: Option<f32>,
    /// 主按钮换了字后宽度的过渡：（起始宽度、目标宽度、时钟）。
    pub confirm_motion: Option<(f32, f32, Clock)>,
    /// 打开对话框前的焦点，关闭以后还回去。
    back: Focus,
}

/// 按「创建」会做什么，跟着输入的名称、选的起点变。
#[derive(Default)]
pub(crate) struct FormPlan {
    /// 不能创建的原因，用错误色写在输入框右端；框里就是名称，原因里不再重复。
    pub problem: Option<String>,
    /// 原因写在哪个输入框里；`None` 是第一个输入框。
    pub problem_in: Option<DialogPart>,
    /// 主按钮的字。
    pub confirm: &'static str,
    /// 主按钮能不能按。
    pub enabled: bool,
    /// 「基于」右边写的字。
    pub base: String,
    /// 能不能选起点。
    pub base_enabled: bool,
    /// 工作树的目录；已经签出着时是那个工作树的目录，建不了、新建分支时为 `None`。
    pub dir: Option<PathBuf>,
}

impl App {
    /// 打开新建工作树对话框。
    pub(in crate::app) fn open_worktree_dialog(&mut self) {
        self.open_form_dialog(FormKind::Worktree, None);
    }

    /// 打开新建分支对话框：`from` 是从哪个分支开始（`None` 是当前分支），`at` 是从日志里哪个
    /// 提交开始（这时「基于」不能改）。
    pub(in crate::app) fn open_branch_dialog(&mut self, from: Option<String>, at: Option<String>) {
        self.open_form_dialog(FormKind::Branch { at }, from);
    }

    /// 打开新建标签对话框：在提交 `at` 上建标签（来自日志中提交的右键菜单），填名称和可不填的
    /// 说明。
    pub(in crate::app) fn open_tag_dialog(&mut self, at: String) {
        if self.overlays.form_dialog.is_some() {
            return;
        }
        self.show_form_dialog(FormKind::Tag { at }, ref_name_field(), DialogPart::Branch);
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.second = TextField::default();
        }
    }

    /// 按名称 `name` 说明新建标签对话框能不能创建：名称不能含空白或以 `-` 开头，也不能已经有了。
    fn tag_plan(&self, name: &str) -> FormPlan {
        let name = name.trim();
        let problem = if invalid_revision(name) {
            Some(t!("git-tag-new-invalid"))
        } else if self.git.tags.iter().any(|tag| tag == name) {
            Some(t!("git-tag-new-exists"))
        } else {
            None
        };
        FormPlan {
            enabled: !name.is_empty() && problem.is_none(),
            problem: problem.map(str::to_owned),
            problem_in: None,
            confirm: t!("git-form-create"),
            base: String::new(),
            base_enabled: false,
            dir: None,
        }
    }

    /// 打开推送对话框，列出 `preview` 中会送出的提交。
    ///
    /// 远程和目标先填实际推到的目标（远程配置了推送的引用时，例如代码评审的 `refs/for/<分支>`），
    /// 其次是上游，发布时是选出的远程和同名分支；键盘焦点在主按钮上，回车即推送。
    pub(in crate::app) fn open_push_dialog(&mut self, preview: PushPreview) {
        if self.overlays.form_dialog.is_some() {
            return;
        }
        let PushPreview {
            intent,
            source,
            commits,
            destination,
            repos,
        } = preview;
        let (branch, tracked) = match &source {
            PushSource::Branch(name) => self.tracking(Some(name)),
            PushSource::Head | PushSource::Commit(_) => self.tracking(None),
        };
        let (remote, target) = match (&intent, destination, tracked) {
            (_, Some(destination), _) => destination,
            (PushIntent::Publish(remote), None, _) => (remote.clone(), branch.clone()),
            (_, None, Some(tracked)) => tracked,
            (_, None, None) => (String::new(), branch.clone()),
        };
        let direction = Direction::Push(intent);
        self.show_transfer_dialog(
            direction,
            source,
            branch,
            (remote, target),
            Some(commits),
            repos,
        );
    }

    /// 打开拉取对话框：远程和分支先填上游，没有上游时是发布用的远程和同名分支；提交列表随后
    /// 在后台读出。
    pub(in crate::app) fn open_pull_dialog(&mut self) {
        if self.overlays.form_dialog.is_some() {
            return;
        }
        let (branch, tracked) = self.tracking(None);
        let fallback = || {
            let origin = self.git.remotes.iter().find(|r| *r == "origin");
            let remote = (self.git.publish_remote.clone())
                .or_else(|| origin.or(self.git.remotes.first()).cloned());
            (remote.unwrap_or_default(), branch.clone())
        };
        let target = tracked.unwrap_or_else(fallback);
        self.show_transfer_dialog(
            Direction::Pull,
            PushSource::Head,
            branch,
            target,
            None,
            Vec::new(),
        );
        // 「变基」默认按设置的拉取方式勾选，跟随 Git 配置时按仓库的配置。
        let rebase = self.pulls_with_rebase();
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.copy = rebase;
        }
        self.refresh_transfer_list();
    }

    /// 返回本地分支 `name`（`None` 时是当前分支，游离时为 `HEAD`）的名字和它的上游（远程、
    /// 分支）。
    fn tracking(&self, name: Option<&str>) -> (String, Option<(String, String)>) {
        let found = (self.git.branches.iter())
            .find(|b| !b.remote && name.map_or(b.current, |name| b.name == name));
        let branch = found.map_or(name.unwrap_or("HEAD"), |b| b.name.as_str());
        let branch = branch.to_owned();
        let tracked = found
            .and_then(|b| b.upstream.as_deref())
            .and_then(|u| split_upstream(u, &self.git.remotes))
            .map(|(r, b)| (r.to_owned(), b.to_owned()));
        (branch, tracked)
    }

    /// 显示推送或拉取对话框：从 `source` 推送，默认的目标是 `(remote, target)`，`commits` 是
    /// 已按它读到的提交（标题、总数），`None` 时尚未读；键盘焦点在主按钮上，回车即执行。
    fn show_transfer_dialog(
        &mut self,
        direction: Direction,
        source: PushSource,
        branch: String,
        (remote, target): (String, String),
        commits: Option<TransferPreview>,
        repos: Vec<PushRepoEntry>,
    ) {
        self.git.transfer_commits = Arc::default();
        let read_for = match commits {
            Some(_) => (remote.clone(), target.clone()),
            None => Default::default(),
        };
        let mut name = ref_name_field();
        name.set_text(&target);
        name.set_caret(target.len(), false);
        let form = TransferForm {
            direction,
            branch,
            remote: remote.clone(),
            target,
            rows: preview_rows(commits.as_ref()),
            commits,
            read_for,
            source,
            repos,
            scroll: 0.0,
            edited: false,
            suggestions: None,
        };
        self.show_form_dialog(
            FormKind::Transfer(Box::new(form)),
            name,
            DialogPart::Confirm,
        );
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.base = Some(remote);
            dialog.copy = false;
            dialog.track = false;
        }
    }

    /// 打开表单对话框；不在 Git 仓库里时说明。
    ///
    /// 先关闭其他浮层：对话框是模态窗口，盖在最上面。
    fn open_form_dialog(&mut self, kind: FormKind, base: Option<String>) {
        if self.git.status.is_none() {
            self.flash(t!("git-not-a-repository"));
            return;
        }
        if self.overlays.form_dialog.is_some() {
            return;
        }
        self.show_form_dialog(kind, ref_name_field(), DialogPart::Branch);
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.base = base;
        }
    }

    /// 关闭其他浮层，显示表单对话框：`name` 是它的输入框，`focus` 是一开始的键盘焦点。
    pub(in crate::app) fn show_form_dialog(
        &mut self,
        kind: FormKind,
        name: TextField,
        focus: DialogPart,
    ) {
        if self.overlays.picker.open {
            self.close_picker();
        }
        if self.bars.goto_input.is_some() {
            self.close_prompt();
        }
        self.finish_name_input();
        // 独立设置窗口承载插件安装表单，关闭设置会连同下载进度和错误提示一起隐藏。
        let back = if self.is_settings_window() {
            Focus::Settings
        } else {
            self.close_settings();
            match self.focus {
                focus @ (Focus::Editor | Focus::Tree | Focus::CommitList | Focus::Terminal) => {
                    focus
                }
                _ => Focus::Editor,
            }
        };
        self.overlays.form_dialog = Some(FormDialog {
            kind,
            name,
            second: TextField::masked(),
            third: TextField::default(),
            base: None,
            folder: None,
            copy: true,
            new_window: false,
            checkout: true,
            track: true,
            hover: None,
            focus,
            keyboard: false,
            running: None,
            error: None,
            confirm_width: None,
            confirm_motion: None,
            back,
        });
        self.set_focus(Focus::Dialog);
        self.set_hover(Hover::None);
        self.request_redraw();
    }

    /// 表单对话框的键盘焦点是否在输入框上。
    pub(in crate::app) fn dialog_text_focused(&self) -> bool {
        self.overlays.form_dialog.as_ref().is_some_and(|d| {
            matches!(
                d.focus,
                DialogPart::Branch | DialogPart::Second | DialogPart::Third
            )
        })
    }

    /// 关闭表单对话框，焦点还给打开之前的地方。
    pub(in crate::app) fn close_form_dialog(&mut self) {
        if self.picker_chooses_form_base() {
            self.close_picker();
        }
        let Some(dialog) = self.overlays.form_dialog.take() else {
            return;
        };
        // 克隆完成前关闭对话框即取消克隆。
        if dialog.running.is_some() && matches!(dialog.kind, FormKind::Clone(_)) {
            self.cancel_clone();
        }
        if dialog.running.is_some() && matches!(dialog.kind, FormKind::PluginGit(_)) {
            self.cancel_plugin_git();
        }
        if matches!(dialog.kind, FormKind::Question(..)) {
            self.decline_git_question();
        }
        if matches!(dialog.kind, FormKind::Connect) {
            self.connect_dialog_closed();
        }
        self.ime.field_preedit.clear();
        if self.focus == Focus::Dialog {
            self.set_focus(dialog.back);
        }
        self.update_cursor_icon();
        self.request_redraw();
    }

    /// 绘制主按钮之前调用：按字定宽的按钮这一帧应有的宽度是 `target`（逻辑像素）。宽度变了
    /// 时从当前显示的宽度过渡过去；对话框刚打开、或动态效果关闭时直接取 `target`。
    pub(crate) fn track_confirm_width(&mut self, target: f32) {
        let Some(dialog) = &self.overlays.form_dialog else {
            return;
        };
        if dialog.confirm_width == Some(target) {
            return;
        }
        let shown = (dialog.confirm_width).map(|_| confirm_shown(dialog));
        let motion = match shown {
            Some(shown) => self.clock(CONFIRM_MOTION).map(|c| (shown, target, c)),
            None => None,
        };
        if let Some(dialog) = &mut self.overlays.form_dialog {
            (dialog.confirm_width, dialog.confirm_motion) = (Some(target), motion);
        }
    }

    /// 对话框的几何；窗口太小时卡片缩到窗口以内。
    pub(crate) fn dialog_layout(&self) -> DialogLayout {
        let window = self.layout.window;
        let dialog = self.overlays.form_dialog.as_ref();
        let mut layout = match dialog.map(|d| &d.kind) {
            Some(FormKind::Clone(_) | FormKind::NewPlugin { .. }) => {
                DialogLayout::clone_form(window, dialog.map_or(0.0, confirm_shown))
            }
            Some(FormKind::PluginGit(_)) => {
                DialogLayout::plugin_git_form(window, dialog.map_or(0.0, confirm_shown))
            }
            Some(FormKind::Connect) => {
                DialogLayout::connect_form(window, dialog.map_or(0.0, confirm_shown))
            }
            Some(FormKind::Rebase(form)) if form.message_only() => DialogLayout::reword(window),
            Some(FormKind::Rebase(form)) => {
                DialogLayout::rebase(window, form.rows.len(), form.pushed > 0)
            }
            Some(kind) if let Some(view) = kind.view() => DialogLayout::question(
                window,
                view.message_lines,
                view.values.len(),
                view.inputs.len(),
                self.question_remembers(),
            ),
            Some(FormKind::Branch { .. }) => {
                let options: &[DialogPart] =
                    if dialog.and_then(|d| self.branch_remote_base(d)).is_some() {
                        &[DialogPart::Track, DialogPart::Checkout]
                    } else {
                        &[DialogPart::Checkout]
                    };
                DialogLayout::compute(window, false, options)
            }
            // 勾选项借用已有的部件：推送时 `Copy` 是「推送标签」，`Track` 是「强制推送」，
            // `NewWindow` 是「不再询问」，拉取时 `Copy` 是「变基」。推送到某个提交为止总要确认，
            // 没有「不再询问」。
            Some(FormKind::Transfer(form)) if form.is_multi_push() => {
                let commit_lines: Vec<usize> = form
                    .repos
                    .iter()
                    .map(TransferForm::repo_commit_lines)
                    .collect();
                DialogLayout::multi_push(window, &commit_lines, form.scroll)
            }
            Some(FormKind::Transfer(form)) => {
                let options: &[DialogPart] = match form.direction {
                    Direction::Push(_) if !matches!(form.source, PushSource::Commit(_)) => {
                        &[DialogPart::Copy, DialogPart::Track, DialogPart::NewWindow]
                    }
                    Direction::Push(_) => &[DialogPart::Copy, DialogPart::Track],
                    Direction::Pull => &[DialogPart::Copy],
                };
                let mut layout = DialogLayout::push(window, form.rows, options);
                if form.direction == Direction::Pull {
                    layout.place_choose(layout.branch);
                }
                layout
            }
            _ if self.config.git_worktree_copy.is_empty() => {
                DialogLayout::compute(window, true, &[DialogPart::NewWindow])
            }
            _ => DialogLayout::compute(window, true, &[DialogPart::Copy, DialogPart::NewWindow]),
        };
        if dialog.is_some_and(|d| d.error.is_some()) {
            layout.show_error(window);
        }
        layout
    }

    /// 若当前新建分支对话框的「基于」是远程分支，返回该远程分支名（例如 `origin/main`）。
    pub(crate) fn branch_remote_base<'a>(&self, dialog: &'a FormDialog) -> Option<&'a str> {
        if !matches!(dialog.kind, FormKind::Branch { at: None }) {
            return None;
        }
        let base = dialog.base.as_deref()?;
        self.git
            .branches
            .iter()
            .any(|b| b.remote && b.name == base)
            .then_some(base)
    }

    /// 返回「基于」一行要显示的文字：选了起点时是它的名字，否则是当前分支或当前提交。
    fn base_label(&self, base: Option<&str>) -> String {
        let current = self.git.branches.iter().find(|b| b.current && !b.remote);
        match (base, current) {
            (Some(base), _) => base.to_owned(),
            (None, Some(b)) => t!("git-form-base-current-branch", name = b.name.as_str()),
            (None, None) => t!("git-form-base-current-commit").to_owned(),
        }
    }

    /// 按对话框当前填写的内容，说明「创建」会做什么。
    pub(crate) fn form_plan(&self, dialog: &FormDialog) -> FormPlan {
        match &dialog.kind {
            FormKind::Worktree => self.worktree_plan(dialog),
            FormKind::Branch { at } => self.branch_plan(dialog, at.as_deref()),
            FormKind::Rebase(form) => self.rebase_plan(form, dialog.name.text()),
            FormKind::Clone(form) => self.clone_plan(form),
            FormKind::PluginGit(_) => self.plugin_git_plan(dialog),
            FormKind::NewPlugin { .. } => self.new_plugin_plan(dialog),
            FormKind::Remote { editing } => {
                self.remote_plan(editing.as_deref(), dialog.name.text(), dialog.second.text())
            }
            FormKind::Tag { .. } => self.tag_plan(dialog.name.text()),
            FormKind::Connect => self.connect_plan(dialog),
            FormKind::ForwardPort(_) => self.forward_port_plan(dialog),
            FormKind::Transfer(form) => self.transfer_plan(dialog, form),
            FormKind::GoToRevision | FormKind::CompareRevision { .. } => {
                let revision = dialog.name.text().trim();
                let problem = invalid_revision(revision);
                FormPlan {
                    problem: problem.then(|| t!("git-go-to-invalid").to_owned()),
                    problem_in: None,
                    confirm: if matches!(dialog.kind, FormKind::GoToRevision) {
                        t!("git-go-to-button")
                    } else {
                        t!("git-compare-button")
                    },
                    enabled: !revision.is_empty() && !problem,
                    base: String::new(),
                    base_enabled: false,
                    dir: None,
                }
            }
            FormKind::RenameGroup(_) => FormPlan {
                problem: None,
                problem_in: None,
                confirm: t!("workspace-group-rename-button"),
                enabled: true,
                base: String::new(),
                base_enabled: false,
                dir: None,
            },
            FormKind::AddRepository => FormPlan {
                problem: None,
                problem_in: None,
                confirm: t!("git-repository-add-button"),
                enabled: !dialog.name.text().trim().is_empty(),
                base: String::new(),
                base_enabled: false,
                dir: None,
            },
            FormKind::Question(prompt, _) => FormPlan {
                problem: None,
                problem_in: None,
                confirm: QuestionView::of(prompt, None).confirm,
                // 用户名为空的登录请求必然失败；密码和口令允许为空。
                enabled: !matches!(prompt, Prompt::Username { .. })
                    || !dialog.name.text().is_empty(),
                base: String::new(),
                base_enabled: false,
                dir: None,
            },
        }
    }

    /// 推送或拉取：分支不能为空，不含空白，也不以 `-` 开头；拉取的分支必须是本地记下的远程分支；
    /// 推送到某个提交为止时要有会送出的提交；有多个远程时可以换远程。
    fn transfer_plan(&self, dialog: &FormDialog, form: &TransferForm) -> FormPlan {
        if form.is_multi_push() {
            let checked = form.checked_repo_count();
            let lease_ok = !dialog.track
                || form
                    .repos
                    .iter()
                    .filter(|r| r.checked)
                    .all(|r| r.commits.expected.is_some());
            return FormPlan {
                confirm: t!("git-push-confirm-push-button"),
                enabled: checked > 0 && lease_ok,
                problem: None,
                problem_in: None,
                base: String::new(),
                base_enabled: false,
                dir: None,
            };
        }
        let name = dialog.name.text().trim();
        let invalid = invalid_revision(name);
        let remote = dialog.base.clone().unwrap_or_else(|| form.remote.clone());
        let pull = form.direction == Direction::Pull;
        let tracking = format!("{remote}/{name}");
        let missing = pull
            && !invalid
            && !name.is_empty()
            && !(self.git.branches.iter()).any(|b| b.remote && b.name == tracking);
        let preview = form
            .commits
            .as_ref()
            .filter(|_| form.read_for.0 == remote && form.read_for.1 == name);
        let nothing =
            matches!(form.source, PushSource::Commit(_)) && preview.is_none_or(|p| p.total == 0);
        let problem = match (invalid, missing) {
            (true, _) => Some(t!("git-push-form-branch-invalid").to_owned()),
            (false, true) => Some(t!("git-pull-form-branch-missing").to_owned()),
            _ => None,
        };
        FormPlan {
            confirm: match &form.direction {
                Direction::Push(PushIntent::Publish(_)) => t!("git-push-confirm-publish-button"),
                Direction::Push(_) => t!("git-push-confirm-push-button"),
                Direction::Pull => t!("git-pull-form-button"),
            },
            enabled: !name.is_empty()
                && problem.is_none()
                && !remote.is_empty()
                && !nothing
                && (pull || !dialog.track || preview.is_some_and(|p| p.expected.is_some())),
            problem,
            problem_in: None,
            base: remote,
            base_enabled: self.git.remotes.len() > 1,
            dir: None,
        }
    }

    /// 新建分支：名称不能和已有的本地分支重名。
    fn branch_plan(&self, dialog: &FormDialog, at: Option<&str>) -> FormPlan {
        let name = dialog.name.text().trim();
        let (base, base_enabled) = match at {
            Some(at) => (t!("git-form-base-commit", commit = short(at)), false),
            None => (self.base_label(dialog.base.as_deref()), true),
        };
        let problem = if name.starts_with('-') {
            Some(t!("git-form-name-leading-dash"))
        } else if (self.git.branches.iter()).any(|b| !b.remote && b.name == name) {
            Some(t!("git-form-name-exists"))
        } else {
            None
        };
        FormPlan {
            enabled: !name.is_empty() && problem.is_none(),
            problem: problem.map(str::to_owned),
            problem_in: None,
            confirm: t!("git-form-create"),
            base,
            base_enabled,
            dir: None,
        }
    }

    /// 新建工作树：按 [`App::worktree_name_target`] 看名称指的是什么。
    fn worktree_plan(&self, dialog: &FormDialog) -> FormPlan {
        let name = dialog.name.text().trim();
        let base = self.base_label(dialog.base.as_deref());
        let dir = |local: &str| self.preview_worktree_dir(dialog.folder.as_deref(), local);
        let plan = |problem: Option<String>| FormPlan {
            enabled: problem.is_none(),
            problem,
            problem_in: None,
            confirm: t!("git-form-create"),
            base: base.clone(),
            base_enabled: true,
            dir: dir(name),
        };
        // 不是新建分支时没有起点可选，「基于」写成灰的。
        let fixed = |plan: FormPlan, text: &str| FormPlan {
            base: text.to_owned(),
            base_enabled: false,
            ..plan
        };
        // 所选目录与仓库不在同一系统中时不允许新建工作树：一侧的 `git` 无法使用另一侧的路径。
        let elsewhere = (dialog.folder.as_deref())
            .zip(self.git.root.as_deref())
            .is_some_and(|(folder, root)| !winc_editor::host::same_host(root, folder));
        let creating = |plan: FormPlan| {
            if elsewhere {
                FormPlan {
                    enabled: false,
                    problem: Some(t!("git-form-other-system").to_owned()),
                    ..plan
                }
            } else {
                plan
            }
        };

        if name.is_empty() {
            return creating(FormPlan {
                enabled: false,
                ..plan(None)
            });
        }
        match self.worktree_name_target(name) {
            // `git worktree add -b` 把名字原样交给 `git branch`，「-」开头的会被当成选项。
            NameTarget::New if name.starts_with('-') => FormPlan {
                dir: None,
                ..plan(Some(t!("git-form-name-leading-dash").to_owned()))
            },
            NameTarget::New => creating(plan(None)),
            // 远程分支：签出同名的本地分支，「基于」写跟踪的远程分支。
            NameTarget::Branch(branch) if branch.remote => creating(FormPlan {
                dir: dir(local_name(&branch)),
                ..fixed(plan(None), &branch.name)
            }),
            NameTarget::Branch(_) => {
                creating(fixed(plan(None), t!("git-form-base-existing-branch")))
            }
            // 已在别的工作树中签出：主按钮换成「打开」，位置写那个工作树的目录。
            NameTarget::Held(i) => FormPlan {
                confirm: t!("git-form-open"),
                dir: Some(self.git.worktrees[i].path.clone()),
                ..fixed(plan(None), t!("git-form-base-existing-branch"))
            },
            NameTarget::Current => FormPlan {
                dir: None,
                ..fixed(
                    plan(Some(t!("git-form-current-branch-held").to_owned())),
                    t!("git-form-base-current"),
                )
            },
            NameTarget::Stale => FormPlan {
                dir: None,
                ..fixed(
                    plan(Some(t!("git-form-stale-worktree").to_owned())),
                    t!("git-form-base-existing-branch"),
                )
            },
        }
    }

    /// 按「创建」（或回车）：按 [`FormPlan`] 执行。
    ///
    /// 不能做时什么都不做，原因已经写在输入框里。
    pub(in crate::app) fn submit_form_dialog(&mut self) {
        self.submit_form(false);
    }

    /// 推送对话框的强制推送已在提示框中确认：继续按主按钮的流程推送。
    pub(in crate::app) fn submit_forced_push(&mut self) {
        self.submit_form(true);
    }

    /// [`App::submit_form_dialog`] 的实现，`forced` 为真表示强制推送已经确认过。
    fn submit_form(&mut self, forced: bool) {
        let Some(dialog) = &self.overlays.form_dialog else {
            return;
        };
        if dialog.running.is_some() || !self.form_plan(dialog).enabled {
            return;
        }
        if !forced
            && dialog.track
            && let FormKind::Transfer(form) = &dialog.kind
            && matches!(form.direction, Direction::Push(_))
        {
            let (message, detail) = if form.is_multi_push() {
                (
                    t!(
                        "git-force-push-multi-confirm",
                        count = form.checked_repo_count()
                    ),
                    t!("git-force-push-multi-confirm-detail").to_owned(),
                )
            } else {
                let message = t!(
                    "git-force-push-to-confirm",
                    remote = dialog.base.as_deref().unwrap_or(&form.remote),
                    target = dialog.name.text().trim()
                );
                let source = match &form.source {
                    PushSource::Commit(oid) => short(oid),
                    _ => form.branch.as_str(),
                };
                // 没有远程跟踪记录时，空租约只允许新建目标。
                let detail =
                    if form.commits.as_ref().and_then(|p| p.expected.as_deref()) == Some("") {
                        t!("git-force-push-create-detail", source = source)
                    } else {
                        t!("git-force-push-to-confirm-detail", source = source)
                    };
                (message, detail)
            };
            self.show_confirm(
                &message,
                &detail,
                t!("git-force-push-confirm-button"),
                |ok| ok.then_some(UserEvent::GitForcePushDialog),
            );
            return;
        }
        if matches!(dialog.kind, FormKind::Question(..)) {
            self.answer_git_question();
            return;
        }
        if matches!(dialog.kind, FormKind::Connect) {
            self.submit_connect();
            return;
        }
        if matches!(dialog.kind, FormKind::PluginGit(_)) {
            self.submit_plugin_git();
            return;
        }
        if matches!(dialog.kind, FormKind::NewPlugin { .. }) {
            self.submit_new_plugin();
            return;
        }
        if matches!(dialog.kind, FormKind::ForwardPort(_)) {
            self.submit_forward_port();
            return;
        }
        if matches!(dialog.kind, FormKind::GoToRevision) {
            let revision = dialog.name.text().trim().to_owned();
            self.close_form_dialog();
            self.go_to_log_revision(revision);
            return;
        }
        if let FormKind::CompareRevision { commit } = &dialog.kind {
            let commit = commit.clone();
            let revision = dialog.name.text().trim().to_owned();
            self.close_form_dialog();
            self.compare_log_with_revision(commit, revision);
            return;
        }
        if let FormKind::RenameGroup(folder) = &dialog.kind {
            let (folder, name) = (folder.clone(), dialog.name.text().to_owned());
            self.close_form_dialog();
            self.rename_recent(folder, name);
            return;
        }
        if matches!(dialog.kind, FormKind::AddRepository) {
            let path = self.repository_input_path(dialog.name.text());
            self.close_form_dialog();
            if let Some(path) = path {
                self.add_repository_at(path);
            }
            return;
        }
        // 须在发起操作前记录编号：没有窗口时（测试中）后台操作会同步完成。
        let next = self.git.branch.started + 1;
        let kind = dialog.kind.clone();
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.running = Some(next);
            dialog.error = None;
        }
        let Some(dialog) = &self.overlays.form_dialog else {
            return;
        };
        match kind {
            FormKind::Worktree => self.submit_worktree(),
            FormKind::Branch { at } => {
                let name = dialog.name.text().trim().to_owned();
                let from = at.or_else(|| dialog.base.clone());
                let checkout = dialog.checkout;
                let track = self.branch_remote_base(dialog).map(|_| dialog.track);
                self.git_new_branch(name, from, checkout, track);
            }
            FormKind::Question(..)
            | FormKind::Connect
            | FormKind::PluginGit(_)
            | FormKind::NewPlugin { .. }
            | FormKind::ForwardPort(_)
            | FormKind::GoToRevision
            | FormKind::CompareRevision { .. }
            | FormKind::RenameGroup(_)
            | FormKind::AddRepository => {}
            FormKind::Clone(_) => self.submit_clone(),
            FormKind::Transfer(form) if form.is_multi_push() => {
                let checked: Vec<PushRepoEntry> =
                    form.repos.into_iter().filter(|repo| repo.checked).collect();
                self.submit_push_repos(checked, dialog.copy, forced);
            }
            FormKind::Transfer(form) => {
                let remote = dialog.base.clone().unwrap_or_else(|| form.remote.clone());
                let target = dialog.name.text().trim().to_owned();
                match form.direction {
                    Direction::Push(intent) => {
                        let defaults = (form.remote, form.target);
                        let (tags, never) = (dialog.copy, dialog.new_window);
                        let to = (form.source, remote, target);
                        self.submit_push(
                            intent,
                            defaults,
                            to,
                            (tags, never),
                            form.commits.filter(|_| forced).and_then(|p| p.expected),
                        );
                    }
                    Direction::Pull => self.submit_pull((remote, target), dialog.copy),
                }
            }
            FormKind::Rebase(_) => self.submit_rebase(),
            FormKind::Remote { editing } => self.submit_remote(editing),
            FormKind::Tag { at } => {
                let name = dialog.name.text().to_owned();
                let message = dialog.second.text().to_owned();
                self.git_new_tag(&name, &message, at);
            }
        }
        // 已发起 git 操作时，待其完成后再关闭（[`App::form_operation_done`]），期间按钮显示
        // 「正在创建…」；未发起操作（上一个操作未完成、直接打开已有的工作树）时不等待。
        if let Some(dialog) = &mut self.overlays.form_dialog
            && self.git.branch.started != next
        {
            dialog.running = None;
        }
        self.request_redraw();
    }

    /// 处理后台完成的编号为 `id` 的 git 操作；操作由对话框发起时返回 `true`。
    ///
    /// 由对话框发起的操作成功时关闭对话框，失败时保留对话框并在表单下方显示原因，
    /// 不再另行通知。
    pub(in crate::app) fn form_operation_done(&mut self, id: u64, error: Option<&str>) -> bool {
        let Some(dialog) = self
            .overlays
            .form_dialog
            .as_mut()
            .filter(|d| d.running == Some(id))
        else {
            return false;
        };
        dialog.running = None;
        match error {
            Some(e) => {
                dialog.error = Some(e.to_owned());
                dialog.focus = if matches!(&dialog.kind, FormKind::Transfer(f) if f.is_multi_push())
                {
                    DialogPart::Confirm
                } else {
                    DialogPart::Branch
                };
                self.request_redraw();
            }
            None => self.close_form_dialog(),
        }
        true
    }

    /// 返回键盘焦点可停留的部件，按 `Tab` 的顺序排列。
    ///
    /// 跳过不可用的部件：不可选的起点、不可按的主按钮。
    fn form_focus_order(&self) -> Vec<DialogPart> {
        let Some(dialog) = &self.overlays.form_dialog else {
            return Vec::new();
        };
        let plan = self.form_plan(dialog);
        if let FormKind::Rebase(form) = &dialog.kind {
            let mut order = Vec::new();
            if !form.message_only() {
                order.push(DialogPart::RebaseList);
            }
            if form.rewording() {
                order.push(DialogPart::Branch);
            }
            order.push(DialogPart::Cancel);
            if plan.enabled {
                order.push(DialogPart::Confirm);
            }
            return order;
        }
        let layout = self.dialog_layout();
        let mut order = Vec::new();
        // 推送、拉取对话框的远程菜单在分支输入框上面，按从上到下的顺序先到它。
        let pushing = matches!(dialog.kind, FormKind::Transfer(_));
        if pushing && plan.base_enabled {
            order.push(DialogPart::Base);
        }
        // 无需输入的请求没有输入框；第二个输入框只用于登录和添加远程仓库。
        if layout.branch.w > 0.0
            && !matches!(&dialog.kind, FormKind::PluginGit(form) if form.is_registry())
        {
            order.push(DialogPart::Branch);
        }
        if layout.second.w > 0.0 {
            order.push(DialogPart::Second);
        }
        if layout.third.w > 0.0 {
            order.push(DialogPart::Third);
        }
        if plan.base_enabled && !pushing {
            order.push(DialogPart::Base);
        }
        if layout.change().is_some() {
            order.push(DialogPart::Change);
        }
        order.extend(layout.options.iter().map(|&(part, _)| part));
        if layout.error.is_some() {
            order.push(DialogPart::ErrorDetails);
        }
        order.push(DialogPart::Cancel);
        if plan.enabled && dialog.running.is_none() {
            order.push(DialogPart::Confirm);
        }
        order
    }

    /// 将键盘焦点移到下一个部件（`back` 时为上一个，对应 `⇧Tab`），到达末尾时从头循环。
    pub(in crate::app) fn form_focus_move(&mut self, back: bool) {
        let order = self.form_focus_order();
        let Some(dialog) = &mut self.overlays.form_dialog else {
            return;
        };
        let n = order.len();
        // 焦点不在任何部件上时（无需输入的请求刚打开时），`Tab` 从第一个部件开始。
        let next = match order.iter().position(|&p| p == dialog.focus) {
            Some(at) if back => (at + n - 1) % n,
            Some(at) => (at + 1) % n,
            None if back => n - 1,
            None => 0,
        };
        dialog.focus = order[next];
        dialog.keyboard = true;
        self.ime.field_preedit.clear();
        self.reveal_push_repo(order[next]);
        self.request_redraw();
    }

    /// 键盘焦点移到多仓库推送列表的 `part` 行时，滚动列表使该行完整可见。
    fn reveal_push_repo(&mut self, part: DialogPart) {
        if !matches!(part, DialogPart::PushRepo(_)) {
            return;
        }
        let layout = self.dialog_layout();
        let Some(&(_, row)) = layout.options.iter().find(|(p, _)| *p == part) else {
            return;
        };
        let view = layout.list.inset(0.0, 10.0);
        if row.y < view.y {
            self.scroll_push_list(row.y - view.y);
        } else if row.bottom() > view.bottom() {
            self.scroll_push_list(row.bottom() - view.bottom());
        }
    }

    /// 多仓库推送的列表滚动 `dy`（逻辑像素，向下为正），其他对话框不处理。
    pub(in crate::app) fn scroll_push_list(&mut self, dy: f32) {
        let max = self.dialog_layout().list_overflow;
        if let Some(dialog) = &mut self.overlays.form_dialog
            && let FormKind::Transfer(form) = &mut dialog.kind
            && form.is_multi_push()
        {
            form.scroll = (form.scroll.min(max) + dy).clamp(0.0, max);
            let (x, y) = self.mouse();
            self.hover_form_dialog(x, y);
            self.request_redraw();
        }
    }

    /// 以空格、回车激活键盘焦点所在的部件（名称除外）。
    pub(in crate::app) fn form_activate(&mut self) {
        let Some(part) = self.overlays.form_dialog.as_ref().map(|d| d.focus) else {
            return;
        };
        self.press_form_part(part);
    }

    /// 新建工作树：新建分支、签出已有的，或者打开已经签出着的工作树。
    fn submit_worktree(&mut self) {
        let Some(dialog) = &self.overlays.form_dialog else {
            return;
        };
        let name = dialog.name.text().trim().to_owned();
        let (base, folder, new_window) = (
            dialog.base.clone().map(|base| self.git.branch_rev(base)),
            dialog.folder.clone(),
            dialog.new_window,
        );
        let globs = if dialog.copy {
            self.config.git_worktree_copy.clone()
        } else {
            Vec::new()
        };
        let target = self.worktree_name_target(&name);

        let dir = |app: &App, local: &str| match &folder {
            Some(folder) => Some(unique_dir(folder, local)),
            None => app.new_worktree_dir(local),
        };
        match target {
            NameTarget::Held(i) => {
                self.close_form_dialog();
                self.open_worktree(i, new_window);
            }
            NameTarget::Branch(branch) => {
                let Some(dir) = dir(self, local_name(&branch)) else {
                    return;
                };
                self.checkout_in_worktree(&branch, dir, globs, new_window);
            }
            NameTarget::New => {
                let Some(dir) = dir(self, &name) else {
                    return;
                };
                let target = self.git_path_arg(&dir);
                self.add_worktree(
                    t!("git-op-new-worktree", name = name.as_str()),
                    dir,
                    globs,
                    new_window,
                    move |git, root| {
                        let mut args =
                            vec!["worktree", "add", "-b", &name, "--end-of-options", &target];
                        args.extend(base.as_deref());
                        git.operate(root, &args)
                    },
                );
            }
            NameTarget::Stale | NameTarget::Current => {}
        }
    }

    /// 对话框中窗口坐标 (`x`, `y`) 处的部件；主按钮不能按、起点不能选时不算。
    pub(in crate::app) fn dialog_part_at(&self, x: f32, y: f32) -> Option<DialogPart> {
        let dialog = self.overlays.form_dialog.as_ref()?;
        if self
            .branch_suggestions()
            .is_some_and(|s| s.card.contains(x, y))
        {
            return None;
        }
        let layout = self.dialog_layout();
        if let FormKind::Rebase(form) = &dialog.kind
            && let Some(part) = self.rebase_part_at(&layout, form, x, y)
        {
            return Some(part);
        }
        let part = layout.part_at(x, y)?;
        let plan = self.form_plan(dialog);
        match part {
            DialogPart::Branch if matches!(&dialog.kind, FormKind::PluginGit(form) if form.is_registry()) => {
                None
            }
            DialogPart::Branch if matches!(&dialog.kind, FormKind::Rebase(form) if !form.rewording()) => {
                None
            }
            DialogPart::Confirm if !plan.enabled || dialog.running.is_some() => None,
            DialogPart::Base if !plan.base_enabled => None,
            part => Some(part),
        }
    }

    /// 处理对话框打开时的鼠标按下：点击卡片外部时关闭对话框，点击部件时执行其操作。
    pub(in crate::app) fn click_form_dialog(&mut self, x: f32, y: f32) {
        let layout = self.dialog_layout();
        if !layout.card.contains(x, y) {
            // 点击卡片外部不关闭询问对话框：关闭表示取消，会使正在进行的操作失败。
            let asking = (self.overlays.form_dialog.as_ref())
                .is_some_and(|d| matches!(d.kind, FormKind::Question(..)));
            if !asking {
                self.close_form_dialog();
            }
            return;
        }
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.keyboard = false;
        }
        match self.dialog_part_at(x, y) {
            Some(part @ (DialogPart::Branch | DialogPart::Second | DialogPart::Third)) => {
                if let Some(dialog) = &mut self.overlays.form_dialog {
                    dialog.focus = part;
                }
                self.set_focus(Focus::Dialog);
                self.click_field(x, y);
            }
            Some(part) => self.press_form_part(part),
            None => {}
        }
        self.request_redraw();
    }

    /// 执行点击（或以键盘激活）对话框中 `part` 的操作。
    fn press_form_part(&mut self, part: DialogPart) {
        let shown = self
            .overlays
            .form_dialog
            .as_ref()
            .map(|dialog| &dialog.kind);
        let connecting = matches!(shown, Some(FormKind::Connect));
        match part {
            DialogPart::Close | DialogPart::Cancel => self.close_form_dialog(),
            DialogPart::Confirm => self.submit_form_dialog(),
            DialogPart::Branch | DialogPart::Second | DialogPart::Third => {
                self.submit_form_dialog();
            }
            DialogPart::Base => {
                use crate::app::input::context_menu::{MenuTarget, menu_below};
                if matches!(shown, Some(FormKind::Transfer(_))) {
                    let base = self.dialog_layout().base;
                    self.open_context_menu(MenuTarget::FormRemote, menu_below(base));
                } else {
                    self.open_branch_picker(crate::app::GitAnchor::FormBase);
                }
            }
            DialogPart::ErrorDetails => {
                if let Some(error) = self
                    .overlays
                    .form_dialog
                    .as_ref()
                    .and_then(|d| d.error.clone())
                {
                    if connecting {
                        self.show_connection_error(error);
                    } else {
                        self.show_error_details(
                            t!("common-dialog-error-title"),
                            &error,
                            error.lines(),
                        );
                    }
                }
            }
            DialogPart::Change if connecting => self.pick(crate::app::Pick::KeyFile),
            DialogPart::Change if matches!(shown, Some(FormKind::Transfer(_))) => {
                self.open_branch_picker(crate::app::GitAnchor::FormBase);
            }
            DialogPart::Change => self.pick(crate::app::Pick::WorktreeFolder),
            DialogPart::RebaseList => self.submit_form_dialog(),
            part @ (DialogPart::RebaseRow(_)
            | DialogPart::RebaseAction(_)
            | DialogPart::RebaseUp
            | DialogPart::RebaseDown) => self.press_rebase_part(part),
            DialogPart::PushRepo(i) => {
                if let Some(dialog) = &mut self.overlays.form_dialog
                    && let FormKind::Transfer(form) = &mut dialog.kind
                    && let Some(repo) = form.repos.get_mut(i)
                {
                    repo.checked = !repo.checked;
                    dialog.error = None;
                }
            }
            DialogPart::Copy | DialogPart::NewWindow | DialogPart::Checkout | DialogPart::Track => {
                if let Some(dialog) = &mut self.overlays.form_dialog {
                    let option = match part {
                        DialogPart::Copy => &mut dialog.copy,
                        DialogPart::NewWindow => &mut dialog.new_window,
                        DialogPart::Track => &mut dialog.track,
                        _ => &mut dialog.checkout,
                    };
                    *option = !*option;
                    dialog.error = None;
                }
            }
        }
        self.request_redraw();
    }

    /// 对话框打开时移动鼠标：只认对话框里的部件；在输入框里拖动时选择文字。
    pub(in crate::app) fn hover_form_dialog(&mut self, x: f32, y: f32) {
        if self.hover_branch_suggestions(x, y) {
            return;
        }
        let part = self.dialog_part_at(x, y);
        if let Some(dialog) = &mut self.overlays.form_dialog
            && dialog.hover != part
        {
            dialog.hover = part;
            self.request_redraw();
        }
        self.update_cursor_icon();
        if self.pointer.drag == crate::app::Drag::Field
            && let Some(field) = self.focused_field()
        {
            let pos = field.view.position_at_point(x, y);
            field.set_caret(pos, true);
            self.request_redraw();
        }
    }

    /// 推送或拉取对话框的目标（远程、分支）改了以后，在后台重读会送出或带来的提交，读到时由
    /// [`App::take_transfer_commits`] 换上；目标没变或分支名无效时不读。
    pub(in crate::app) fn refresh_transfer_list(&mut self) {
        let Some(dialog) = &mut self.overlays.form_dialog else {
            return;
        };
        let FormKind::Transfer(form) = &mut dialog.kind else {
            return;
        };
        let remote = dialog.base.clone().unwrap_or_else(|| form.remote.clone());
        let branch = dialog.name.text().trim().to_owned();
        let wanted = (remote, branch);
        if wanted.1.is_empty() || invalid_revision(&wanted.1) || wanted == form.read_for {
            return;
        }
        let Some(root) = self.git.root.clone() else {
            return;
        };
        // 每次只接收当前预览，较慢的旧请求不能覆盖新结果。
        form.commits = None;
        self.git.transfer_commits = Arc::default();
        form.read_for = wanted.clone();
        let direction = form.direction.clone();
        let head = form.source.rev();
        let slot = Arc::clone(&self.git.transfer_commits);
        self.spawn_git(UserEvent::GitStatus, move |tool| {
            let (remote, branch) = &wanted;
            let read = tool.ok().map(|git| match &direction {
                Direction::Push(intent) => {
                    let target = PushPreview::outgoing(intent, Some(&wanted));
                    git.outgoing(&root, target, &head, PUSH_PREVIEW)
                }
                Direction::Pull => git.incoming(&root, remote, branch, PUSH_PREVIEW),
            });
            let read = Some(read.and_then(Result::ok).unwrap_or_default());
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = read;
        });
        // 没有事件循环（测试中）时后台的工作已经就地做完：直接取用。
        self.take_transfer_commits();
    }

    /// 收下 [`App::refresh_transfer_list`] 读到的提交；读的不是对话框现在的目标时不用。
    pub(in crate::app) fn take_transfer_commits(&mut self) {
        let read = (self.git.transfer_commits.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(commits) = read else {
            return;
        };
        let dialog = self.overlays.form_dialog.as_mut();
        let Some(FormKind::Transfer(form)) = dialog.map(|d| &mut d.kind) else {
            return;
        };
        form.rows = form.rows.max(preview_rows(Some(&commits)));
        form.commits = Some(commits);
        self.request_redraw();
    }

    /// 推送、拉取对话框的远程菜单里第 `i` 个远程是不是现在选的。
    pub(in crate::app) fn form_remote_chosen(&self, i: usize) -> bool {
        let chosen = (self.overlays.form_dialog.as_ref()).and_then(|d| d.base.as_deref());
        chosen.is_some() && chosen == self.git.remotes.get(i).map(String::as_str)
    }

    /// 目录按钮选好了目录：工作树建在它下面，克隆到它下面，新建的插件目录也建在它下面。
    pub(in crate::app) fn worktree_folder_picked(&mut self, folder: PathBuf) {
        if let Some(dialog) = &mut self.overlays.form_dialog
            && dialog.folder.as_ref() != Some(&folder)
        {
            dialog.folder = Some(folder);
            dialog.error = None;
        }
        self.refresh_clone_check();
        self.request_redraw();
    }
}

/// 对话框主按钮这一帧显示的宽度（逻辑像素）：过渡中取过渡到的位置，否则取目标宽度；按钮固定
/// 宽度时为 0（布局取标准宽度）。
fn confirm_shown(dialog: &FormDialog) -> f32 {
    match dialog.confirm_motion {
        Some((from, to, clock)) => clock.between(from, to),
        None => dialog.confirm_width.unwrap_or(0.0),
    }
}
