//! 代码插件执行编辑器命令、输入按键和读取键位表的请求：`winc/runCommand`、`winc/sendKeys`
//! 与 `winc/getKeymap`。
//!
//! 前两者要求获准的 `commands` 权限。

use winc_config::VimMapMode;
use winc_vim::{AppCommand, notation};

use super::editor::text_document;
use super::messages::{self, Reason, Request};
use super::*;
use crate::app::vim::named_action;
use winc_keymap::{self as keymap, Action, Os, When};

/// `winc/sendKeys` 的 `keys` 最多的字节数。
pub(super) const MAX_KEYS: usize = 256;
/// 没有开启 Vim 模式的当前文本编辑区时返回的错误码。
const NO_VIM: i32 = -32014;

/// 插件可以通过 `winc/runCommand` 和 `winc/sendKeys` 执行的安全命令白名单（其余默认拒绝）。
///
/// 排除：退出/重启/窗口控制、配置文件与持久设置写入、运行配置、插件管理、终端与调试、程序执行
/// （LSP 启动/格式化/修复）、Git 子进程命令、历史跳转重开文件、打开后等同用户亲自打开文件的
/// 命令、外部应用与系统弹窗、文件保存与只读开关，以及所有读写系统剪贴板的命令。
const ALLOWED: &[Action] = &[
    Action::QuickOpen,
    Action::GoToSymbol,
    Action::GoToLine,
    Action::GoToDefinition,
    Action::GoToDefinitionBeside,
    Action::GoToImplementation,
    Action::GoToSupertypes,
    Action::GoToDeclaration,
    Action::GoToTypeDefinition,
    Action::FindReferences,
    Action::JumpHistory,
    Action::NextTab,
    Action::PreviousTab,
    Action::FocusTab1,
    Action::FocusTab2,
    Action::FocusTab3,
    Action::FocusTab4,
    Action::FocusTab5,
    Action::FocusTab6,
    Action::FocusTab7,
    Action::FocusTab8,
    Action::FocusTab9,
    Action::SwitchTab,
    Action::SwitchTabBack,
    Action::SplitRight,
    Action::SplitDown,
    Action::MoveToSplitRight,
    Action::MoveToSplitDown,
    Action::Unsplit,
    Action::NextPane,
    Action::PreviousPane,
    Action::ToggleExpandedPane,
    Action::RevealActiveInTree,
    Action::Undo,
    Action::Redo,
    Action::SelectAll,
    Action::ToggleComment,
    Action::ToggleBlockComment,
    Action::MarkdownBold,
    Action::MarkdownItalic,
    Action::MarkdownCode,
    Action::MarkdownStrikethrough,
    Action::MarkdownHighlight,
    Action::MarkdownHeading1,
    Action::MarkdownHeading2,
    Action::MarkdownHeading3,
    Action::MarkdownHeading4,
    Action::MarkdownHeading5,
    Action::MarkdownHeading6,
    Action::MarkdownParagraph,
    Action::MarkdownQuote,
    Action::MarkdownOrderedList,
    Action::MarkdownBulletList,
    Action::MarkdownToggleTask,
    Action::MarkdownCodeBlock,
    Action::MarkdownMathBlock,
    Action::MarkdownTable,
    Action::DeleteLine,
    Action::DeleteAllLeft,
    Action::DeleteAllRight,
    Action::CursorParagraphUp,
    Action::CursorParagraphDown,
    Action::SelectParagraphUp,
    Action::SelectParagraphDown,
    Action::TransposeLetters,
    Action::InsertLineBreak,
    Action::InsertLineBelow,
    Action::InsertLineAbove,
    Action::ScrollToCenter,
    Action::ScrollLineUp,
    Action::ScrollLineDown,
    Action::IndentLines,
    Action::OutdentLines,
    Action::MoveLinesUp,
    Action::MoveLinesDown,
    Action::CopyLinesUp,
    Action::CopyLinesDown,
    Action::DuplicateLineOrSelection,
    Action::JoinLines,
    Action::ExpandSelection,
    Action::ShrinkSelection,
    Action::SelectLine,
    Action::AddCursorAbove,
    Action::AddCursorBelow,
    Action::AddNextOccurrence,
    Action::SkipToNextOccurrence,
    Action::SelectAllOccurrences,
    Action::RemoveSecondaryCursors,
    Action::AddCursorsToLineEnds,
    Action::CursorUndo,
    Action::CursorRedo,
    Action::JumpToBracket,
    Action::TransformToUppercase,
    Action::TransformToLowercase,
    Action::TransformToggleCase,
    Action::TransformToTitlecase,
    Action::SortLinesAscending,
    Action::SortLinesDescending,
    Action::RemoveDuplicateLines,
    Action::RemoveBlankLines,
    Action::TrimTrailingWhitespace,
    Action::UnescapeUnicode,
    Action::EscapeUnicode,
    Action::PrettyPrintJson,
    Action::MinifyJson,
    Action::IndentUsingSpaces,
    Action::IndentUsingTabs,
    Action::ConvertIndentationToSpaces,
    Action::ConvertIndentationToTabs,
    Action::DetectIndentation,
    Action::ChangeEndOfLine,
    Action::ChangeLanguageMode,
    Action::InsertSnippet,
    Action::Fold,
    Action::Unfold,
    Action::ToggleFold,
    Action::FoldRecursively,
    Action::UnfoldRecursively,
    Action::FoldAll,
    Action::UnfoldAll,
    Action::FoldLevel1,
    Action::FoldLevel2,
    Action::FoldLevel3,
    Action::FoldLevel4,
    Action::FoldLevel5,
    Action::FoldLevel6,
    Action::FoldLevel7,
    Action::ToggleBookmark,
    Action::NextBookmark,
    Action::PreviousBookmark,
    Action::ListBookmarks,
    Action::ClearBookmarks,
    Action::CompareWithSaved,
    Action::Find,
    Action::Replace,
    Action::HighlightWord,
    Action::ClearWordHighlights,
    Action::FilterLines,
    Action::FindInFiles,
    Action::OpenSearchDialog,
    Action::ReplaceInFiles,
    Action::CollapseAllFolders,
    Action::ToggleSidebar,
    Action::FocusSidebar,
    Action::ShowFiles,
    Action::ShowOutline,
    Action::ToggleProblems,
    Action::TogglePreview,
    Action::ShowPreviewSource,
    Action::ShowPreviewSplit,
    Action::ShowPreviewOnly,
    Action::RevealInPreview,
    Action::GoToSource,
    Action::LspNextProblem,
    Action::LspPreviousProblem,
    Action::LspHover,
    Action::LspComplete,
    Action::NextDifference,
    Action::PreviousDifference,
    Action::NextDiffFile,
    Action::PreviousDiffFile,
    Action::GitGoToRevision,
    Action::GitGoToChildCommit,
    Action::GitGoToParentCommit,
    Action::GitFocusChanges,
];

/// 插件能否执行命令 `action`：命令面板中列出，且位于 [`ALLOWED`] 安全白名单中。
fn plugin_may_run(action: Action) -> bool {
    action.in_palette() && ALLOWED.contains(&action)
}

/// 执行命令、输入按键和读取键位表的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CommandRequest {
    /// `winc/runCommand`：执行标识为该值的命令。
    Run(String),
    /// `winc/sendKeys`：把按键记法写出的按键交给 Vim 层。
    Send(String),
    /// `winc/getKeymap`：读取键位表与 Vim 映射。
    Keymap,
}

/// 读取 `winc/runCommand` 的参数。
pub(super) fn run_command(params: &Json) -> Result<Request, Reason> {
    let command = (params.get("command").and_then(Json::as_str))
        .filter(|command| !command.is_empty())
        .ok_or(Reason::BadParams {
            method: "winc/runCommand",
            field: "command",
        })?;
    Ok(Request::Commands(CommandRequest::Run(command.to_owned())))
}

/// 读取 `winc/sendKeys` 的参数。
pub(super) fn send_keys(params: &Json) -> Result<Request, Reason> {
    let keys = (params.get("keys").and_then(Json::as_str))
        .filter(|keys| !keys.is_empty() && keys.len() <= MAX_KEYS)
        .ok_or(Reason::BadParams {
            method: "winc/sendKeys",
            field: "keys",
        })?;
    Ok(Request::Commands(CommandRequest::Send(keys.to_owned())))
}

/// 读取 `winc/getKeymap` 的参数。
pub(super) fn get_keymap(_: &Json) -> Result<Request, Reason> {
    Ok(Request::Commands(CommandRequest::Keymap))
}

/// 生效范围的名称：变体名，首字母小写。所有区域都生效的范围为 `null`。
fn when_name(when: When) -> Json {
    if when.note().is_none() {
        return Json::Null;
    }
    let name = format!("{when:?}");
    let mut chars = name.chars();
    let first = chars.next().map(|c| c.to_ascii_lowercase());
    Json::String(first.into_iter().chain(chars).collect())
}

impl App {
    /// 现在能否执行插件的命令和按键：焦点在编辑区或插件页面，没有模态浮层，不在就地重命名的
    /// 名称输入中，当前文档不在 `.git` 目录内。
    pub(super) fn code_command_surface_ready(&self) -> bool {
        let active = self.editor.active().map(|doc| doc.id);
        editor_or_page(self.focus)
            && !self.overlays.has_dialog()
            && !self.modal_open()
            && self.lsp_rename_state() != Some(false)
            && active.is_none_or(|id| self.code_git_document(id).is_none())
    }

    /// 处理插件 `plugin` 的请求 `id`（方法 `method`），当场应答。
    pub(super) fn code_commands(
        &mut self,
        plugin: &str,
        id: Json,
        method: &'static str,
        request: CommandRequest,
    ) {
        let granted = self.code_has_permission(plugin, &Permission::Commands);
        let result = match request {
            CommandRequest::Keymap => return self.code_send_keymap(plugin, id),
            _ if !granted => Err(host::denied()),
            CommandRequest::Run(command) => match Action::from_id(&command) {
                Some(action) if plugin_may_run(action) => {
                    let ran = self.code_command_surface_ready() && self.run_action(action);
                    Ok(Json::object([("ran", Json::Bool(ran))]))
                }
                _ => {
                    let text = t!("plugin-log-code-command-refused", command = command);
                    Err((messages::INVALID_PARAMS, text))
                }
            },
            CommandRequest::Send(keys) => self.code_send_keys(&keys),
        };
        self.code_answer(plugin, id, method, result);
    }

    /// 把按键 `keys` 交给作用于当前文本编辑区的 Vim 层。仅在焦点位于编辑区或插件页面且无
    /// 模态浮层时执行，用户正在逐处确认替换时不执行。用户和插件未完成的按键都被丢弃，两者不会
    /// 拼成一条命令。
    fn code_send_keys(&mut self, keys: &str) -> Result<Json, (i32, String)> {
        let refused = || (NO_VIM, t!("plugin-log-code-no-vim").to_owned());
        if self.vim.is_none() || !self.editor.active().is_some_and(text_document) {
            return Err(refused());
        }
        if !self.code_command_surface_ready() {
            return Err(refused());
        }
        let focus = self.focus;
        self.set_focus(Focus::Editor);
        if self.vim_mode().is_none() || self.vim_confirming() {
            self.set_focus(focus);
            return Err(refused());
        }
        self.code_sending(true);
        self.vim_set_sandboxed(true);
        self.vim_drop_pending();
        self.vim_type(keys);
        self.vim_drop_pending();
        self.vim_set_sandboxed(false);
        if self.focus == Focus::Prompt {
            self.close_prompt();
            self.set_focus(Focus::Editor);
        }
        if self.focus == Focus::Editor && focus != Focus::Editor {
            self.set_focus(focus);
        }
        self.code_sending(false);
        Ok(Json::Null)
    }

    pub(in crate::app) fn code_sending_keys(&self) -> bool {
        self.plugins.as_ref().is_some_and(|p| p.code.sending)
    }

    fn code_sending(&mut self, on: bool) {
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.code.sending = on;
        }
    }

    /// 插件输入的按键是否不能让 Vim 层执行 `command`：禁止文件保存/打开/重载/新建、跨文件
    /// 跳转和重命名、面板焦点切换、列表弹窗、关闭窗口，以及不在 [`ALLOWED`] 白名单内的命令。
    pub(in crate::app) fn code_refuses_vim(&self, command: &AppCommand) -> bool {
        if !self.plugins.as_ref().is_some_and(|p| p.code.sending) {
            return false;
        }
        match command {
            AppCommand::Write { .. }
            | AppCommand::WriteAll
            | AppCommand::Quit { .. }
            | AppCommand::QuitAll { .. }
            | AppCommand::Edit { .. }
            | AppCommand::New { .. }
            | AppCommand::Only
            | AppCommand::SearchFiles
            | AppCommand::OpenFile
            | AppCommand::BufferStep(_)
            | AppCommand::BufferNumber(_)
            | AppCommand::BufferName(_)
            | AppCommand::Alternate
            | AppCommand::Definition
            | AppCommand::Rename
            | AppCommand::GlobalMark { .. }
            | AppCommand::Focus(_)
            | AppCommand::List(_)
            | AppCommand::Help => true,
            AppCommand::Run(name) => !named_action(name).is_some_and(plugin_may_run),
            _ => false,
        }
    }

    /// 应答 `winc/getKeymap`：合入用户改动之后的键位表，Vim 模式开着时附上用户的映射。
    fn code_send_keymap(&mut self, plugin: &str, id: Json) {
        let os = Os::CURRENT;
        let platform = match os {
            Os::Mac => "macos",
            Os::Windows => "windows",
            Os::Linux => "linux",
        };
        let bindings = (keymap::current().iter())
            .map(|binding| {
                Json::object([
                    ("command", Json::String(binding.action.id())),
                    ("title", Json::String(binding.action.title().to_owned())),
                    (
                        "keys",
                        Json::String(keymap::binding_spec(binding.first, binding.second, os)),
                    ),
                    ("when", when_name(binding.when)),
                ])
            })
            .collect();
        let vim = self.vim.as_ref().map_or(Json::Null, |_| {
            let leader = self.config.vim_leader.as_deref().unwrap_or("\\");
            let mappings = (self.config.vim_keys.iter())
                .map(|mapping| {
                    let mode = (VimMapMode::NAMES.iter())
                        .find(|(mode, _)| *mode == mapping.mode)
                        .map_or("normal", |(_, name)| *name);
                    Json::object([
                        ("mode", Json::String(mode.to_owned())),
                        ("keys", Json::String(mapping.keys.clone())),
                        ("to", Json::String(mapping.to.clone())),
                    ])
                })
                .collect();
            Json::object([
                (
                    "leader",
                    Json::String(notation::write(&notation::parse(leader))),
                ),
                ("mappings", Json::Array(mappings)),
            ])
        });
        let result = Json::object([
            ("platform", Json::String(platform.to_owned())),
            ("bindings", Json::Array(bindings)),
            ("vim", vim),
        ]);
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin));
        if let Some(process) = process {
            process.send(messages::response(id, result), Instant::now());
        }
    }
}
