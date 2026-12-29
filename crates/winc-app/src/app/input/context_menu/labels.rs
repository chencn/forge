//! 菜单项的文字：标题、标题下方的小字和悬停提示。

use winc_i18n::t;

use super::*;

/// 子菜单 `items` 这一行用谁的图标：第一项打开整个目录组时用它的，其余子菜单没有图标。
pub(super) fn submenu_lead(items: &[MenuEntry]) -> Option<MenuCommand> {
    match items.first() {
        Some(&MenuEntry::Item(command @ MenuCommand::OpenGroup(_), _)) => Some(command),
        _ => None,
    }
}

impl App {
    pub(super) fn submenu_label(&self, title: &str, items: &[MenuEntry]) -> MenuLabel {
        if let Some(MenuCommand::OpenGroup(index)) = submenu_lead(items) {
            self.recent_label(index)
        } else {
            MenuLabel::plain(title)
        }
    }

    /// 返回命令 `command` 的菜单项文字。
    pub(crate) fn menu_label(&self, command: MenuCommand) -> MenuLabel {
        match command {
            MenuCommand::PageOption(i) => {
                let target = self.overlays.context_menu.as_ref().map(|menu| &menu.target);
                match target {
                    Some(MenuTarget::PreviewProviders(_, options, _)) => {
                        MenuLabel::plain(options.get(i).map_or("", |(_, s)| s.as_str()))
                    }
                    Some(MenuTarget::PageSelect(_, _, options, ..)) => {
                        MenuLabel::plain(options.get(i).map_or("", String::as_str))
                    }
                    Some(MenuTarget::PluginNotes(menu)) => MenuLabel::plain(menu.title(i)),
                    _ => MenuLabel::plain(""),
                }
            }
            MenuCommand::PluginContribution(index) => {
                MenuLabel::plain(self.plugin_menu_title(index))
            }
            MenuCommand::Locale(i) => MenuLabel::plain(
                self.locale_choices()
                    .get(i)
                    .map(|(_, label)| label.as_str())
                    .unwrap_or_default(),
            ),
            MenuCommand::CommitChangelistMove(Some(id)) => {
                // 列表的编号只在所属的仓库中有效，按菜单所指文件的仓库查找。
                let root = match self.overlays.context_menu.as_ref().map(|m| &m.target) {
                    Some(MenuTarget::CommitFile(root, _)) => Some(root),
                    _ => self.git.root.as_ref(),
                };
                let name = root
                    .and_then(|r| self.git.commit.repo_changelists(r))
                    .and_then(|c| c.list(id))
                    .map_or("", |l| l.name.as_str());
                MenuLabel::plain(name)
            }
            MenuCommand::GitResolveConflict(side) => {
                let root = match self.overlays.context_menu.as_ref().map(|m| &m.target) {
                    Some(MenuTarget::CommitFile(root, _)) => Some(root.as_path()),
                    _ => self.git.root.as_deref(),
                };
                let targets = root
                    .and_then(|r| self.status_in(r, winc_editor::git::Status::conflict_targets))
                    .unwrap_or([None, None]);
                let title = match side {
                    winc_editor::git::ConflictSide::Ours => match targets[0].as_deref() {
                        Some(target) => t!("git-conflict-use-current-target", target = target),
                        None => t!("git-conflict-use-current").to_owned(),
                    },
                    winc_editor::git::ConflictSide::Theirs => match targets[1].as_deref() {
                        Some(target) => t!("git-conflict-use-incoming-target", target = target),
                        None => t!("git-conflict-use-incoming").to_owned(),
                    },
                };
                MenuLabel::plain(&title)
            }
            MenuCommand::PluginButton(index) => MenuLabel::plain(&self.plugin_button_title(index)),
            MenuCommand::OpenWith(index) => MenuLabel::plain(&self.open_with_label(index)),
            MenuCommand::Language(index)
            | MenuCommand::UseLanguage(index)
            | MenuCommand::SkipOnSave(index) => MenuLabel::plain(
                self.editor
                    .languages()
                    .get(index)
                    .map_or("", |language| language.name),
            ),
            MenuCommand::PluginGrant(index, grant) => {
                let label = self.plugin_grant_label(index, grant);
                MenuLabel::plain(&label)
            }
            MenuCommand::PluginPick(index) => self.discover_label(index),
            MenuCommand::PluginChoice(index) => {
                let label =
                    self.overlays
                        .context_menu
                        .as_ref()
                        .and_then(|menu| match menu.target {
                            MenuTarget::PluginChoice(row) => {
                                self.plugin_setting(row)?.1.option_label(index)
                            }
                            MenuTarget::PluginInputChoice(field) => self
                                .overlays
                                .plugin_input
                                .as_ref()?
                                .fields
                                .get(field)?
                                .spec
                                .option_label(index),
                            _ => None,
                        });
                MenuLabel::plain(label.unwrap_or(""))
            }
            MenuCommand::OpenRecent(i) | MenuCommand::RemoveRecentFolder(i) => self.recent_label(i),
            MenuCommand::OutlineItem(i) => match self.panels.outline.items.get(i) {
                Some(symbol) => {
                    let indent = "  ".repeat(symbol.depth);
                    MenuLabel::plain(&format!("{indent}{}", symbol.name))
                }
                None => MenuLabel::plain(""),
            },
            MenuCommand::OutlineEmpty => MenuLabel::plain(self.outline_empty_message()),
            // 块把手菜单里的各项：标题随操作而定。
            MenuCommand::MarkdownBlock(op) => MenuLabel::plain(op.label()),
            MenuCommand::GroupFolder(i, j) => self.group_folder_label(i, j),
            MenuCommand::ShowTab(i) | MenuCommand::CompareWithTab(i) => self.tab_list_label(i),
            MenuCommand::ShowTableSheet(i) => {
                let name = self
                    .active_table()
                    .and_then(|v| v.table())
                    .and_then(|t| t.sheets.get(i))
                    .map(|s| s.name.as_str())
                    .unwrap_or("");
                if name.is_empty() {
                    MenuLabel::plain(&t!("preview-table-sheet", number = i + 1))
                } else {
                    MenuLabel::plain(name)
                }
            }
            MenuCommand::CompareWithActive => {
                let name = self.editor.active().map(|doc| doc.name().into_owned());
                let name = name.unwrap_or_default();
                MenuLabel::plain(&t!("menu-compare-with-tab", name = name))
            }
            MenuCommand::LspProblem(i) => self.lsp_problem_label(i),
            MenuCommand::LspProblemFile(i) => self.lsp_problem_file(i),
            MenuCommand::LspProblemsHidden => self.lsp_problems_hidden_label(),
            MenuCommand::LspApplyAction(i) => self.lsp_action_label(i),
            MenuCommand::LspActionGroup(i) => self.lsp_action_group_label(i),
            MenuCommand::LatexProblem(i) => self.latex_problem_label(i),
            MenuCommand::ImportTheme(i) => MenuLabel::plain(
                self.settings
                    .theme_sources
                    .get(i)
                    .map_or("", |source| &source.name),
            ),
            MenuCommand::NamedTheme(dark, i) => MenuLabel::plain(
                self.appearance
                    .themes
                    .list(dark)
                    .get(i)
                    .map_or("", ThemeEntry::name),
            ),
            MenuCommand::ImportKeymap(i) => {
                let source = self.settings.import_sources.get(i);
                let name = source.map_or("", |s| s.name.as_str());
                MenuLabel {
                    title: t!("settings-keys-import-from", name = name),
                    subtitle: None,
                    tooltip: source.map(|s| winc_editor::display_path(&s.dir, None)),
                }
            }
            MenuCommand::DebugSelect(i) => {
                let entry = self.debug_choices().into_iter().nth(i);
                let (name, subtitle) = entry.map_or_else(Default::default, |entry| {
                    let name = self.debug_label(&entry);
                    let subtitle = if entry.file {
                        t!("debug-menu-file", kind = entry.config.adapter)
                    } else {
                        entry.config.adapter
                    };
                    (name, subtitle)
                });
                MenuLabel {
                    title: name,
                    subtitle: Some(subtitle),
                    tooltip: None,
                }
            }
            MenuCommand::RunSelect(i) => {
                let entry = self.run.list.get(i);
                // 名字就是命令时不重复显示。
                let subtitle = entry.and_then(|e| {
                    let c = &e.config;
                    if self.config_running(e) {
                        Some(t!(
                            "terminal-run-menu-running",
                            command = c.command.as_str()
                        ))
                    } else {
                        (c.command != c.name).then(|| c.command.clone())
                    }
                });
                MenuLabel {
                    title: entry.map(|e| self.run.label(e)).unwrap_or_default(),
                    subtitle,
                    tooltip: None,
                }
            }
            // 暂存区视图中这两项是暂存、取消暂存；勾选式下是勾选、取消勾选。
            MenuCommand::CommitCheck(on) if self.git.commit.staging() => MenuLabel::plain(if on {
                t!("menu-git-stage")
            } else {
                t!("menu-git-unstage")
            }),
            MenuCommand::TerminalDock => {
                let title = if self.terminal_group_right() {
                    t!("terminal-dock-bottom")
                } else {
                    t!("terminal-dock-right")
                };
                MenuLabel {
                    title: title.to_owned(),
                    subtitle: None,
                    tooltip: None,
                }
            }
            MenuCommand::TerminalPosition(right) | MenuCommand::TerminalTabPosition(right)
                if matches!(
                    self.overlays.context_menu.as_ref().map(|m| &m.target),
                    Some(MenuTarget::TerminalMore(..))
                ) =>
            {
                let key = match (command, right) {
                    (MenuCommand::TerminalPosition(_), true) => t!("terminal-dock-right"),
                    (MenuCommand::TerminalPosition(_), false) => t!("terminal-dock-bottom"),
                    (_, true) => t!("terminal-tabs-right"),
                    (_, false) => t!("terminal-tabs-top"),
                };
                MenuLabel::plain(key)
            }
            MenuCommand::PickSearchHistory(i) => {
                let title = self
                    .state
                    .search_history
                    .get(i)
                    .map(|q| {
                        let single: String =
                            q.chars().map(|c| if c == '\n' { '↵' } else { c }).collect();
                        if single.chars().count() > 48 {
                            format!("{}…", single.chars().take(48).collect::<String>())
                        } else {
                            single
                        }
                    })
                    .unwrap_or_default();
                MenuLabel {
                    title,
                    subtitle: None,
                    tooltip: None,
                }
            }
            MenuCommand::OpenRecentFile(i) => {
                let title = self
                    .state
                    .recent_files
                    .get(i)
                    .map(|p| winc_editor::segment_name(p).into_owned())
                    .unwrap_or_default();
                MenuLabel {
                    title,
                    subtitle: None,
                    tooltip: None,
                }
            }
            MenuCommand::NewTerminalShell(i) | MenuCommand::NewEditorTerminalShell(i) => {
                let shells = match command {
                    MenuCommand::NewTerminalShell(_) => self.terminal_menu_shells(),
                    _ => self.terminal_shell_list(),
                };
                let shell = shells.into_iter().nth(i);
                MenuLabel {
                    title: shell.as_ref().map(|s| s.name.clone()).unwrap_or_default(),
                    subtitle: shell.map(|s| s.command),
                    tooltip: None,
                }
            }
            MenuCommand::PickTerminal(index, pane) => {
                let Some(tab) = self.terminal.tabs.get(index) else {
                    return MenuLabel::plain("");
                };
                match pane {
                    None => MenuLabel {
                        title: tab.label().to_owned(),
                        subtitle: tab.group_status_text(),
                        tooltip: None,
                    },
                    Some(at) => {
                        let Some(p) = tab.split_order().get(at).copied() else {
                            return MenuLabel::plain("");
                        };
                        MenuLabel {
                            title: format!("{} · {}", at + 1, p.label()),
                            subtitle: p.status_text(),
                            tooltip: None,
                        }
                    }
                }
            }
            MenuCommand::Zoom(i) => MenuLabel {
                title: (crate::app::settings::ZOOM_STEPS.get(i))
                    .map(|zoom| format!("{zoom}%"))
                    .unwrap_or_default(),
                subtitle: None,
                tooltip: None,
            },
            MenuCommand::DefaultShell(Some(i)) => {
                let shell = self.menu_shells().into_iter().nth(i);
                MenuLabel {
                    subtitle: shell.as_ref().map(|s| s.command.clone()),
                    title: shell.map(|s| s.name).unwrap_or_default(),
                    tooltip: None,
                }
            }
            MenuCommand::DefaultShell(None)
                if matches!(
                    &self.overlays.context_menu,
                    Some(ContextMenu {
                        target: MenuTarget::HostShell,
                        ..
                    })
                ) =>
            {
                MenuLabel::plain(t!("settings-host-shell-default"))
            }
            MenuCommand::FontDefault
                if matches!(
                    &self.overlays.context_menu,
                    Some(ContextMenu {
                        target: MenuTarget::Font(Setting::TerminalFont),
                        ..
                    })
                ) =>
            {
                MenuLabel {
                    title: t!("settings-terminal-font-default").to_owned(),
                    subtitle: None,
                    tooltip: None,
                }
            }
            MenuCommand::FontDefault
                if matches!(
                    &self.overlays.context_menu,
                    Some(ContextMenu {
                        target: MenuTarget::Font(Setting::MarkdownFont),
                        ..
                    })
                ) =>
            {
                MenuLabel {
                    title: t!("settings-markdown-font-default").to_owned(),
                    subtitle: None,
                    tooltip: None,
                }
            }
            MenuCommand::OpenRecentInNewWindow(i) => {
                let label = self.recent_label(i);
                MenuLabel {
                    title: t!("menu-open-recent-in-new-window", name = &label.title),
                    ..label
                }
            }
            MenuCommand::ToolAuto | MenuCommand::ToolPreset(_) => self.tool_label(command),
            MenuCommand::LspServerChoice(i) => self.lsp_server_label(i),
            MenuCommand::LspInfo(i) | MenuCommand::LspLogOf(i) => {
                let Some(ContextMenu {
                    target: MenuTarget::Lsp(id),
                    ..
                }) = &self.overlays.context_menu
                else {
                    return MenuLabel::plain("");
                };
                if matches!(command, MenuCommand::LspInfo(_)) {
                    self.lsp_info_label(*id, i)
                } else {
                    self.lsp_log_label(*id, i)
                }
            }
            MenuCommand::LogSquashCommits | MenuCommand::LogDropCommit => {
                match self.overlays.context_menu.as_ref().map(|m| &m.target) {
                    Some(MenuTarget::LogCommits(oids)) => {
                        MenuLabel::plain(&if matches!(command, MenuCommand::LogSquashCommits) {
                            t!("menu-log-squash-count", count = oids.len())
                        } else {
                            t!("menu-log-drop-count", count = oids.len())
                        })
                    }
                    _ => MenuLabel::plain(command.label()),
                }
            }
            MenuCommand::LogCheckout | MenuCommand::LogCherryPick | MenuCommand::LogNewWorktree => {
                self.log_commit_label(command)
            }
            // 三种重置：名字是标题，各自对改动做什么写在下面一行小字里。
            MenuCommand::LogResetSoft | MenuCommand::LogResetMixed | MenuCommand::LogResetHard => {
                let detail = match command {
                    MenuCommand::LogResetSoft => t!("menu-log-reset-soft-desc"),
                    MenuCommand::LogResetMixed => t!("menu-log-reset-mixed-desc"),
                    _ => t!("menu-log-reset-hard-desc"),
                };
                MenuLabel {
                    subtitle: Some(detail.to_owned()),
                    ..MenuLabel::plain(command.label())
                }
            }
            MenuCommand::StatusPlace(i) => self.location_menu_label(i),
            MenuCommand::UpdatePluginFromGit => self.plugin_update_menu_label(command.label()),
            MenuCommand::CommitMessage(_) | MenuCommand::CommitCoAuthor(_) => self
                .compose_menu_label(command)
                .unwrap_or_else(|| MenuLabel::plain("")),
            MenuCommand::FormRemote(i) => {
                MenuLabel::plain(self.git.remotes.get(i).map_or("", String::as_str))
            }
            MenuCommand::LogSince(days @ 1..) => {
                MenuLabel::plain(&crate::app::git::log::since_label(days))
            }
            MenuCommand::GitBranch(..)
            | MenuCommand::GitFetch
            | MenuCommand::GitPush
            | MenuCommand::GitPull
            | MenuCommand::GitPullRebase
            | MenuCommand::GitPullMerge
            | MenuCommand::GitContinue
            | MenuCommand::GitAbort => {
                // 文件树和提交视图多仓库标题行上的同步菜单可能作用于子仓，不套用当前主仓的分支副标题。
                if matches!(
                    self.overlays.context_menu.as_ref().map(|m| &m.target),
                    Some(MenuTarget::Tree(_) | MenuTarget::Repository(_))
                ) {
                    MenuLabel::plain(command.label())
                } else {
                    self.git_label(command)
                }
            }
            _ => MenuLabel::plain(command.label()),
        }
    }

    /// 日志或提交历史里提交菜单的文字：有本地分支指向该提交时「签出「dev」」；拣选写明拣到
    /// 哪个分支。
    fn log_commit_label(&self, command: MenuCommand) -> MenuLabel {
        let Some(ContextMenu { target, .. }) = &self.overlays.context_menu else {
            return MenuLabel::plain(command.label());
        };
        // 多选的提交一起拣选：标题同单个提交的拣选。
        if command == MenuCommand::LogCherryPick && matches!(target, MenuTarget::LogCommits(_)) {
            let branch = self.current_branch_label();
            return MenuLabel::plain(&t!("menu-log-cherry-pick-onto", branch = branch));
        }
        let (oid, in_log) = match target {
            MenuTarget::LogCommit(oid) => (oid, true),
            MenuTarget::HistoryCommit(oid) => (oid, false),
            _ => return MenuLabel::plain(command.label()),
        };
        match command {
            MenuCommand::LogCheckout => match self.log_checkout_branch(oid, in_log) {
                Some(branch) => MenuLabel::plain(&t!("menu-log-checkout-branch", branch = branch)),
                None => MenuLabel::plain(command.label()),
            },
            // 有能签出的本地分支指着它时签出那个分支，否则游离地签出提交；建在哪里写在悬停提示里。
            MenuCommand::LogNewWorktree => {
                let branch = self.log_checkout_branch(oid, in_log);
                let branch = branch.and_then(|b| self.log_worktree_branch(&b));
                let (title, dir) = match branch {
                    Some(b) => (t!("menu-log-new-worktree-branch", branch = &b.name), b.name),
                    None => (
                        command.label().to_owned(),
                        crate::app::git::log::short(oid).into(),
                    ),
                };
                MenuLabel {
                    title,
                    subtitle: None,
                    tooltip: Some(self.worktree_dir_hint(&dir)),
                }
            }
            _ => {
                let branch = if in_log && self.active_log_root() != self.git.root.as_deref() {
                    "HEAD".to_owned()
                } else {
                    self.current_branch_label()
                };
                MenuLabel::plain(&t!("menu-log-cherry-pick-onto", branch = branch))
            }
        }
    }

    /// 分支操作菜单和「⋯」里的文字：推送、拉取下方写明和哪个上游、差几个提交。
    fn git_label(&self, command: MenuCommand) -> MenuLabel {
        use crate::app::git::branch::BranchOp;
        let current = self.git.branches.iter().find(|b| b.current);
        let here = current.map_or(t!("menu-git-current-branch"), |b| b.name.as_str());
        let upstream = current.and_then(|b| b.upstream.as_deref());
        let (ahead, behind) = self
            .git
            .status
            .as_ref()
            .map_or((0, 0), |s| (s.ahead, s.behind));
        let title = match command {
            // 已经在别的工作树里签出（远程分支看同名的本地分支）：签出就是切过去。
            MenuCommand::GitBranch(BranchOp::Checkout, i) => {
                let holding = self.git.branches.get(i).and_then(|b| {
                    let name = crate::app::git::branch::local_name(b);
                    self.git.worktree_holding(name)
                });
                match holding {
                    Some(w) => {
                        let worktree = &self.git.worktrees[w];
                        let name = crate::app::git::worktree::worktree_name(worktree);
                        t!("menu-git-switch-to-worktree", name = name)
                    }
                    None => command.label().to_owned(),
                }
            }
            MenuCommand::GitBranch(BranchOp::ToggleFavorite, i) => match self.git.branches.get(i) {
                Some(b) if self.is_favorite_branch(b) => t!("git-branch-unfavorite").to_owned(),
                _ => t!("git-branch-favorite").to_owned(),
            },
            MenuCommand::GitContinue | MenuCommand::GitAbort => {
                use winc_editor::git::Operation;
                let operation = self.git.status.as_ref().and_then(|s| s.operation);
                let label = operation.map_or("", Operation::label);
                match (command, operation) {
                    (MenuCommand::GitContinue, Some(Operation::Merge)) => {
                        t!("menu-git-finish-operation", operation = label)
                    }
                    (MenuCommand::GitContinue, _) => {
                        t!("menu-git-continue-operation", operation = label)
                    }
                    _ => t!("menu-git-abort-operation", operation = label),
                }
            }
            _ => command.label().to_owned(),
        };
        let subtitle = match (command, upstream) {
            // 被目录已经不在的工作树占着：git 不让签出，写明要先清理。
            (MenuCommand::GitBranch(BranchOp::Checkout, i), _)
                if self.git.branches.get(i).is_some_and(|b| {
                    let name = crate::app::git::branch::local_name(b);
                    self.git.stale_holding(name).is_some()
                }) =>
            {
                Some(t!("menu-git-checkout-stale-worktree").to_owned())
            }
            (MenuCommand::GitFetch, _) => Some(t!("menu-git-fetch-desc").to_owned()),
            (MenuCommand::GitContinue, _) => Some(t!("menu-git-continue-desc").to_owned()),
            (MenuCommand::GitSkip, _) => Some(t!("menu-git-skip-desc").to_owned()),
            (MenuCommand::GitAbort, _) => Some(t!("menu-git-abort-desc").to_owned()),
            // 推送写实际的去向，取不到时按上游。
            (MenuCommand::GitPush, Some(up)) => {
                let target = self.git.push_target.as_deref().unwrap_or(up);
                Some(match ahead {
                    0 => t!("menu-git-push-up-to-date", target = target),
                    _ => t!("menu-git-push-ahead", count = ahead, target = target),
                })
            }
            (MenuCommand::GitPush, None) => Some(match self.publish_elsewhere(here) {
                Some(target) => t!("menu-git-push-publish-to", branch = here, target = target),
                None => t!("menu-git-push-set-upstream", branch = here),
            }),
            // 拉取写明上游和待拉取提交数；默认拉取额外标出合并还是变基（设置 `git.pull`）。
            (
                cmd @ (MenuCommand::GitPull
                | MenuCommand::GitPullRebase
                | MenuCommand::GitPullMerge),
                Some(up),
            ) => {
                let detail = match behind {
                    0 => t!("menu-git-pull-from", upstream = up),
                    _ => t!("menu-git-pull-behind", count = behind, upstream = up),
                };
                Some(if cmd == MenuCommand::GitPull {
                    let mode = match self.pulls_with_rebase() {
                        true => t!("menu-git-pull-mode-rebase"),
                        false => t!("menu-git-pull-mode-merge"),
                    };
                    t!("menu-git-pull-mode", detail = detail, mode = mode)
                } else {
                    detail
                })
            }
            (
                MenuCommand::GitPull | MenuCommand::GitPullRebase | MenuCommand::GitPullMerge,
                None,
            ) => Some(t!("menu-git-pull-no-upstream").to_owned()),
            _ => None,
        };
        // 新工作树建在哪里写在悬停提示里，与日志菜单相同。
        let tooltip = match command {
            MenuCommand::GitBranch(BranchOp::NewWorktree, i) => (self.git.branches.get(i))
                .map(|b| self.worktree_dir_hint(crate::app::git::branch::local_name(b))),
            _ => None,
        };
        MenuLabel {
            title,
            subtitle,
            tooltip,
        }
    }

    /// 返回格式化（修复）工具菜单中一项的文字：「自动」下方显示当前自动选中的工具；
    /// 预设下方显示该预设的命令，没装的在名字后面注明「（未安装）」。
    fn tool_label(&self, command: MenuCommand) -> MenuLabel {
        let preset = match command {
            MenuCommand::ToolPreset(i) => PRESETS.get(i),
            _ => None,
        };
        let Some(preset) = preset else {
            let (task, auto) = match &self.overlays.context_menu {
                Some(ContextMenu {
                    target: MenuTarget::Tool(task, id),
                    ..
                }) => {
                    let row = self.settings.tool_row(tool_setting(*task, id));
                    (*task, row.and_then(|r| r.auto.clone()))
                }
                _ => (Task::Format, None),
            };
            let subtitle = auto.unwrap_or_else(|| {
                match task {
                    Task::Format => t!("menu-tool-auto-format-desc"),
                    Task::Fix => t!("menu-tool-auto-fix-desc"),
                }
                .to_owned()
            });
            return MenuLabel {
                title: command.label().to_owned(),
                subtitle: Some(subtitle),
                tooltip: None,
            };
        };
        let title = match self.program_installed(preset.program()) {
            Some(false) => t!("menu-tool-not-installed", name = preset.name),
            None if self.tool_lookup_ended() => t!("menu-tool-status-unknown", name = preset.name),
            _ => preset.name.to_owned(),
        };
        MenuLabel {
            title,
            subtitle: Some(preset.command.to_owned()),
            tooltip: None,
        }
    }

    /// 返回标签列表第 `i` 项的菜单文字。
    ///
    /// 标题为标签上的名字。存在同名标签时，标题下方以小字显示标签栏所标的上级目录或插件名称，
    /// 用于区分同名标签。完整路径显示在悬停提示中（主目录显示为 `~`）。
    fn tab_list_label(&self, i: usize) -> MenuLabel {
        let docs = self.editor.tabs();
        let Some(doc) = docs.get(i) else {
            return MenuLabel::plain("");
        };
        MenuLabel {
            title: doc.name().into_owned(),
            subtitle: self.tab_hint(i),
            tooltip: doc
                .path
                .as_deref()
                .map(|p| winc_editor::display_path(p, None)),
        }
    }
}
