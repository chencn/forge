//! 内置的键位方案：IDEA、VS Code 和 Eclipse，取各自在三个系统上的默认快捷键。
//!
//! 每张表一行是一个命令在一个生效范围内的键，分 macOS 和其他系统两列，Linux 上与 Windows
//! 不同的键另列一张表。各方案都没有的命令（终端面板内的切换、查找条的开关等）的键写在
//! `COMMON`，各方案共用；同一范围内同一个键在方案自己的表中另有用途时，以方案为准。

use super::*;

mod eclipse;
use eclipse::{ECLIPSE, RESERVED};

/// 内置的键位方案。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Preset {
    /// IDEA 的默认快捷键。
    #[default]
    Idea,
    /// VS Code 的默认快捷键。
    VsCode,
    /// Eclipse 的默认快捷键。
    Eclipse,
}

impl Preset {
    /// 全部方案，按设置中列出的顺序。
    pub const ALL: [Preset; 3] = [Preset::Idea, Preset::VsCode, Preset::Eclipse];

    /// 返回配置文件中的写法。
    pub fn key(self) -> &'static str {
        match self {
            Preset::Idea => "idea",
            Preset::VsCode => "vscode",
            Preset::Eclipse => "eclipse",
        }
    }

    /// 按配置文件中的写法 `key` 返回方案；不认识时返回 `None`。
    pub fn from_key(key: &str) -> Option<Preset> {
        Preset::ALL.into_iter().find(|preset| preset.key() == key)
    }

    /// 返回方案的名称。
    pub fn title(self) -> &'static str {
        match self {
            Preset::Idea => "IntelliJ IDEA",
            Preset::VsCode => "VS Code",
            Preset::Eclipse => "Eclipse",
        }
    }

    /// 返回方案在 `os` 上的整张绑定表，生效范围小的绑定在前（见 [`lookup`]）。
    ///
    /// `COMMON` 中的键在同一范围内被方案自己的表占用时不绑定，例如 VS Code 方案在 Windows、
    /// Linux 上用 `Ctrl+Shift+5` 拆分终端，共用的「聚焦第 5 个终端」不再用它。
    pub fn bindings(self, os: Os) -> Vec<Binding> {
        let own = self.own_bindings(os);
        let taken = |b: &Binding| {
            (own.iter()).any(|o| (o.first, o.second, o.when) == (b.first, b.second, b.when))
        };
        let mut out: Vec<Binding> = rows_bindings(COMMON, COMMON_LINUX, os)
            .into_iter()
            .filter(|b| !taken(b))
            .collect();
        out.extend(own);
        // 同一范围内鼠标键排在按键之后：「快捷键」页和菜单里先写按键。
        out.sort_by_key(|b| (b.when.breadth(), b.first.key.is_mouse()));
        out
    }
}

impl Preset {
    /// 返回方案自己的表在 `os` 上的绑定，不含 `COMMON`。
    ///
    /// Eclipse 方案中没有的命令沿用 IDEA 方案的键：同一命令在同一范围内没有 Eclipse 的键，且
    /// 这个键在 Eclipse 方案中没有别的用途，也不是 Eclipse 惯用于其他命令的键（[`RESERVED`]）。
    fn own_bindings(self, os: Os) -> Vec<Binding> {
        match self {
            Preset::Idea => rows_bindings(IDEA, IDEA_LINUX, os),
            Preset::VsCode => rows_bindings(VSCODE, VSCODE_LINUX, os),
            Preset::Eclipse => {
                let mut own = rows_bindings(ECLIPSE, &[], os);
                let reserved = match os {
                    Os::Mac => RESERVED.0,
                    Os::Windows | Os::Linux => RESERVED.1,
                };
                let reserved: Vec<_> = reserved.iter().filter_map(|k| parse_spec(k)).collect();
                let free = |b: &Binding| {
                    !reserved.contains(&(b.first, b.second))
                        && !(own.iter()).any(|o| {
                            (o.action, o.when) == (b.action, b.when)
                                || (o.first, o.second) == (b.first, b.second)
                        })
                };
                let inherited: Vec<Binding> = (rows_bindings(IDEA, IDEA_LINUX, os).into_iter())
                    .filter(free)
                    .collect();
                own.extend(inherited);
                own
            }
        }
    }
}

/// 返回表 `rows` 在 `os` 上的绑定；`linux` 是 Linux 上与 Windows 不同的键。
fn rows_bindings(rows: &[PresetRow], linux: &[PresetRow], os: Os) -> Vec<Binding> {
    let mut out = Vec::new();
    for row in rows {
        let keys = match os {
            Os::Mac => row.mac,
            Os::Linux => linux
                .iter()
                .find(|l| l.action == row.action && l.when == row.when)
                .map_or(row.pc, |l| l.pc),
            Os::Windows => row.pc,
        };
        for key in keys {
            let parsed = parse_spec(key);
            debug_assert!(parsed.is_some(), "{key}");
            if let Some((first, second)) = parsed {
                out.push(Binding {
                    action: row.action,
                    first,
                    second,
                    when: row.when,
                });
            }
        }
    }
    out
}

/// 方案中的一行：命令 `action` 在 `when` 范围内的键，`mac` 是 macOS 上的，`pc` 是其他系统上的。
pub(super) struct PresetRow {
    action: Action,
    when: When,
    mac: &'static [&'static str],
    pc: &'static [&'static str],
}

/// 返回方案中的一行（见 [`PresetRow`]）。
const fn row(
    action: Action,
    when: When,
    mac: &'static [&'static str],
    pc: &'static [&'static str],
) -> PresetRow {
    PresetRow {
        action,
        when,
        mac,
        pc,
    }
}

use Action::*;
use When::*;

/// 两套方案共用的键：预览的显示方式、终端面板、查找条和搜索面板的开关、「快捷键」页。
///
/// 预览的显示方式在 Windows、Linux 上用 `Shift+Alt`：Windows 把 `AltGr` 当作 `Ctrl+Alt`，
/// 不少键盘布局用 `AltGr` 加数字输入 `~`、`^` 等字符。
pub(super) const COMMON: &[PresetRow] = &[
    row(ShowPreviewSource, Editor, &["alt+cmd+1"], &["shift+alt+1"]),
    row(ShowPreviewSplit, Editor, &["alt+cmd+2"], &["shift+alt+2"]),
    row(ShowPreviewOnly, Editor, &["alt+cmd+3"], &["shift+alt+3"]),
    row(NewTerminal, Terminal, &["cmd+t"], &["ctrl+shift+t"]),
    row(CloseTerminal, Terminal, &["cmd+w"], &["ctrl+shift+w"]),
    row(FindInTerminal, Terminal, &["cmd+f"], &["ctrl+shift+f"]),
    row(
        ScrollTerminalTop,
        Terminal,
        &["cmd+home"],
        &["ctrl+shift+home"],
    ),
    row(
        ScrollTerminalBottom,
        Terminal,
        &["cmd+end"],
        &["ctrl+shift+end"],
    ),
    // 单按 Ctrl 的 `ctrl+c` 只在有选区时复制（见 `App::lookup_shortcut`）。
    row(
        TerminalCopy,
        Terminal,
        &["cmd+c"],
        &["ctrl+c", "ctrl+shift+c", "ctrl+insert"],
    ),
    row(SelectAll, Terminal, &["cmd+a"], &["ctrl+shift+a"]),
    row(NextTerminal, Terminal, &["shift+cmd+]"], &["ctrl+shift+]"]),
    row(
        PreviousTerminal,
        Terminal,
        &["shift+cmd+["],
        &["ctrl+shift+["],
    ),
    row(PreviousCommand, Terminal, &["cmd+up"], &["ctrl+up"]),
    row(NextCommand, Terminal, &["cmd+down"], &["ctrl+down"]),
    row(FoldOutput, Terminal, &["alt+cmd+["], &[]),
    row(UnfoldOutput, Terminal, &["alt+cmd+]"], &[]),
    row(RecordKeys, KeysPage, &["alt+cmd+k"], &["alt+k"]),
    // 鼠标侧面的后退、前进键；与键盘上的键同一范围，在「快捷键」页中列在同一行。
    row(GoBack, Global, &["mouse_back"], &["mouse_back"]),
    row(GoForward, Global, &["mouse_forward"], &["mouse_forward"]),
    row(PreviewSelected, Tree, &["space"], &["space"]),
    row(ToggleCase, Panel, &["alt+cmd+c"], &["alt+c"]),
    row(ToggleWord, Panel, &["alt+cmd+w"], &["alt+w"]),
    row(ToggleRegex, Panel, &["alt+cmd+r"], &["alt+r"]),
    row(ToggleCase, EditorOrFind, &["alt+cmd+c"], &["alt+c"]),
    row(ToggleWord, EditorOrFind, &["alt+cmd+w"], &["alt+w"]),
    row(ToggleRegex, EditorOrFind, &["alt+cmd+r"], &["alt+r"]),
    row(
        ReplaceAllInFiles,
        Panel,
        &["alt+cmd+enter"],
        &["ctrl+alt+enter"],
    ),
    row(
        ReplaceAll,
        EditorOrFind,
        &["alt+cmd+enter"],
        &["ctrl+alt+enter"],
    ),
    row(ReplaceAll, ReplaceInput, &["cmd+enter"], &[]),
    row(
        ReplaceOne,
        EditorOrFind,
        &["shift+cmd+1"],
        &["ctrl+shift+1"],
    ),
    row(
        SelectAllMatches,
        EditorOrFind,
        &["alt+enter"],
        &["alt+enter"],
    ),
    row(ClearTerminal, Terminal, &["cmd+k"], &["ctrl+shift+k"]),
    row(
        TerminalPaste,
        Terminal,
        &["cmd+v"],
        &["ctrl+v", "ctrl+shift+v", "shift+insert"],
    ),
    // Markdown 的写作命令：两套方案都按专门的 Markdown 编辑器的默认键。
    row(MarkdownHeading1, Markdown, &["cmd+1"], &["ctrl+1"]),
    row(MarkdownHeading2, Markdown, &["cmd+2"], &["ctrl+2"]),
    row(MarkdownHeading3, Markdown, &["cmd+3"], &["ctrl+3"]),
    row(MarkdownHeading4, Markdown, &["cmd+4"], &["ctrl+4"]),
    row(MarkdownHeading5, Markdown, &["cmd+5"], &["ctrl+5"]),
    row(MarkdownHeading6, Markdown, &["cmd+6"], &["ctrl+6"]),
    row(MarkdownParagraph, Markdown, &["cmd+0"], &["ctrl+0"]),
    row(MarkdownTable, Markdown, &["alt+cmd+t"], &["ctrl+t"]),
    row(
        MarkdownCodeBlock,
        Markdown,
        &["alt+cmd+c"],
        &["ctrl+shift+k"],
    ),
    row(
        MarkdownMathBlock,
        Markdown,
        &["alt+cmd+b"],
        &["ctrl+shift+m"],
    ),
    row(MarkdownQuote, Markdown, &["alt+cmd+q"], &["ctrl+shift+q"]),
    row(
        MarkdownOrderedList,
        Markdown,
        &["alt+cmd+o"],
        &["ctrl+shift+["],
    ),
    row(
        MarkdownBulletList,
        Markdown,
        &["alt+cmd+u"],
        &["ctrl+shift+]"],
    ),
    row(MarkdownImage, Markdown, &["ctrl+cmd+i"], &["ctrl+shift+i"]),
    row(MarkdownToggleTask, Markdown, &["alt+cmd+x"], &["alt+x"]),
    row(MarkdownFocusMode, Markdown, &["f8"], &["f8"]),
    row(MarkdownTypewriterMode, Markdown, &["f9"], &["f9"]),
    row(
        MarkdownPastePlain,
        Markdown,
        &["alt+shift+cmd+v"],
        &["ctrl+alt+shift+v"],
    ),
    // 切换选中文本或光标所在词的大小写（与 IDEA 的 Toggle Case 快捷键一致）。
    row(
        TransformToggleCase,
        Editor,
        &["shift+cmd+u"],
        &["ctrl+shift+u"],
    ),
    // 日志视图中刷新提交日志、分支、工作树与未提交的更改（焦点在日志视图外时不生效）。
    row(GitRefreshLog, Editor, &["cmd+r"], &["f5"]),
    // 两套方案在 macOS 上都用 ⌃⌘F，与菜单栏「窗口」菜单中的「进入全屏幕」相同。Windows、Linux
    // 上只有 VS Code 方案用 F11，IDEA 方案的 F11 是书签（见 `ToggleBookmark`）。
    row(ToggleFullScreen, Global, &["ctrl+cmd+f"], &[]),
];

/// 共用的键在 Linux 上与 Windows 不同的部分。
pub(super) const COMMON_LINUX: &[PresetRow] = &[
    // 单按 Ctrl 的 `ctrl+c`、`ctrl+v` 留给终端里的程序。
    row(
        TerminalCopy,
        Terminal,
        &[],
        &["ctrl+shift+c", "ctrl+insert"],
    ),
    row(
        TerminalPaste,
        Terminal,
        &[],
        &["ctrl+shift+v", "shift+insert"],
    ),
];

/// IDEA 方案。
pub(super) const IDEA: &[PresetRow] = &[
    row(MarkdownLink, Markdown, &["cmd+k"], &["ctrl+k"]),
    row(MarkdownBold, Markdown, &["cmd+b"], &["ctrl+b"]),
    row(MarkdownItalic, Markdown, &["cmd+i"], &["ctrl+i"]),
    row(MarkdownCode, Markdown, &["shift+cmd+c"], &["ctrl+shift+c"]),
    row(
        MarkdownStrikethrough,
        Markdown,
        &["shift+cmd+s"],
        &["ctrl+shift+s"],
    ),
    row(RenameFile, Tree, &["shift+f6"], &["shift+f6"]),
    row(
        DeleteFile,
        Tree,
        &["delete", "backspace", "cmd+backspace"],
        &["delete"],
    ),
    // 与系统的文件管理器相同；其他系统上的 Shift+Delete 在 IDEA 中是剪切，不绑定。
    row(DeleteFilePermanently, Tree, &["alt+cmd+backspace"], &[]),
    row(
        OpenSelected,
        Tree,
        &["enter", "f4", "cmd+down"],
        &["enter", "f4"],
    ),
    row(FindInFolder, Tree, &["shift+cmd+f"], &["ctrl+shift+f"]),
    row(Cut, Tree, &["cmd+x"], &["ctrl+x"]),
    row(Copy, Tree, &["cmd+c"], &["ctrl+c"]),
    row(ChangesShowDiff, Changes, &["cmd+d"], &["ctrl+d"]),
    row(ChangesOpenSource, Changes, &["f4", "cmd+down"], &["f4"]),
    row(ChangesRollback, Changes, &["alt+cmd+z"], &["ctrl+alt+z"]),
    row(
        MaximizeTerminal,
        Everywhere,
        &["shift+cmd+'"],
        &["ctrl+shift+'"],
    ),
    row(NextError, Terminal, &["f2"], &["f2"]),
    row(PreviousError, Terminal, &["shift+f2"], &["shift+f2"]),
    row(
        QuickOpen,
        Global,
        &["shift+cmd+o", "shift shift"],
        &["ctrl+shift+n", "shift shift"],
    ),
    row(GoToSymbol, Global, &["cmd+f12"], &["ctrl+f12"]),
    row(GoToLine, Global, &["cmd+l"], &["ctrl+g"]),
    row(GoToDefinition, Editor, &["cmd+b"], &["ctrl+b"]),
    row(GoToImplementation, Editor, &["alt+cmd+b"], &["ctrl+alt+b"]),
    row(GoToSupertypes, Editor, &["cmd+u"], &["ctrl+u"]),
    row(SwitchHeaderSource, Editor, &["alt+o"], &["alt+o"]),
    row(
        GoToRelatedFile,
        Editor,
        &["ctrl+cmd+up"],
        &["ctrl+alt+home"],
    ),
    row(
        GoToTypeDefinition,
        Editor,
        &["ctrl+shift+b"],
        &["ctrl+shift+b"],
    ),
    row(FindReferences, Editor, &["alt+f7"], &["alt+f7"]),
    row(
        GoBack,
        Global,
        &["alt+cmd+left", "cmd+["],
        &["ctrl+alt+left"],
    ),
    row(
        GoForward,
        Global,
        &["alt+cmd+right", "cmd+]"],
        &["ctrl+alt+right"],
    ),
    row(JumpHistory, Global, &["shift+cmd+e"], &["ctrl+shift+e"]),
    row(ShowCommands, Global, &["shift+cmd+a"], &["ctrl+shift+a"]),
    row(Settings, Global, &["cmd+,"], &["ctrl+alt+s"]),
    row(Format, Editor, &["alt+cmd+l"], &["ctrl+alt+l"]),
    row(Undo, Editor, &["cmd+z"], &["ctrl+z"]),
    row(Redo, Editor, &["shift+cmd+z"], &["ctrl+shift+z"]),
    row(Cut, Editor, &["cmd+x"], &["ctrl+x", "shift+delete"]),
    row(Copy, Editor, &["cmd+c"], &["ctrl+c", "ctrl+insert"]),
    row(SelectAll, Editor, &["cmd+a"], &["ctrl+a"]),
    row(SelectAll, NotEditor, &["cmd+a"], &["ctrl+a"]),
    row(ToggleComment, Editor, &["cmd+/"], &["ctrl+/"]),
    row(
        ToggleBlockComment,
        Editor,
        &["alt+cmd+/"],
        &["ctrl+shift+/"],
    ),
    row(InsertSnippet, Editor, &["cmd+j"], &["ctrl+j"]),
    row(DeleteLine, Editor, &["cmd+backspace"], &["ctrl+y"]),
    row(MoveLinesUp, Editor, &["shift+alt+up"], &["shift+alt+up"]),
    row(
        MoveLinesDown,
        Editor,
        &["shift+alt+down"],
        &["shift+alt+down"],
    ),
    row(DuplicateLineOrSelection, Editor, &["cmd+d"], &["ctrl+d"]),
    row(JoinLines, Editor, &["ctrl+shift+j"], &["ctrl+shift+j"]),
    row(ExpandSelection, Editor, &["alt+up"], &["ctrl+w"]),
    row(ShrinkSelection, Editor, &["alt+down"], &["ctrl+shift+w"]),
    row(AddNextOccurrence, Editor, &["ctrl+g"], &["alt+j"]),
    row(
        SelectAllOccurrences,
        Editor,
        &["ctrl+cmd+g"],
        &["ctrl+shift+alt+j"],
    ),
    row(RemoveSecondaryCursors, Editor, &["escape"], &["escape"]),
    row(ClearWordHighlights, Editor, &["escape"], &["escape"]),
    row(
        AddCursorsToLineEnds,
        Editor,
        &["shift+alt+g"],
        &["shift+alt+g"],
    ),
    row(CursorUndo, Editor, &["ctrl+shift+g"], &["shift+alt+j"]),
    row(JumpToBracket, Editor, &["ctrl+m"], &["ctrl+shift+m"]),
    row(Fold, Editor, &["cmd+-"], &["ctrl+-"]),
    row(Unfold, Editor, &["cmd+="], &["ctrl+="]),
    row(FoldRecursively, Editor, &["alt+cmd+-"], &["ctrl+alt+-"]),
    row(UnfoldRecursively, Editor, &["alt+cmd+="], &["ctrl+alt+="]),
    row(FoldAll, Editor, &["shift+cmd+-"], &["ctrl+shift+-"]),
    row(UnfoldAll, Editor, &["shift+cmd+="], &["ctrl+shift+="]),
    row(
        FoldLevel1,
        Editor,
        &["alt+cmd+numpad_multiply 1"],
        &["ctrl+shift+numpad_multiply 1"],
    ),
    row(
        FoldLevel2,
        Editor,
        &["alt+cmd+numpad_multiply 2"],
        &["ctrl+shift+numpad_multiply 2"],
    ),
    row(
        FoldLevel3,
        Editor,
        &["alt+cmd+numpad_multiply 3"],
        &["ctrl+shift+numpad_multiply 3"],
    ),
    row(
        FoldLevel4,
        Editor,
        &["alt+cmd+numpad_multiply 4"],
        &["ctrl+shift+numpad_multiply 4"],
    ),
    row(
        FoldLevel5,
        Editor,
        &["alt+cmd+numpad_multiply 5"],
        &["ctrl+shift+numpad_multiply 5"],
    ),
    row(ToggleBookmark, Editor, &["f3"], &["f11"]),
    row(ListBookmarks, Editor, &["cmd+f3"], &["shift+f11"]),
    row(
        CopyReference,
        Editor,
        &["shift+alt+cmd+c"],
        &["ctrl+shift+alt+c"],
    ),
    row(HighlightWord, Editor, &["shift+cmd+f7"], &["ctrl+shift+f7"]),
    row(LspHover, Editor, &["f1", "ctrl+j"], &["ctrl+q"]),
    row(
        LspComplete,
        Editor,
        &["ctrl+space", "cmd+i"],
        &["ctrl+space", "ctrl+i"],
    ),
    // 排在下一处差异之前：程序停下时 F7 单步进入，其余时候转到下一处差异。
    row(StepInto, Global, &["f7"], &["f7"]),
    row(NextDifference, Editor, &["f7"], &["f7"]),
    row(PreviousDifference, Editor, &["shift+f7"], &["shift+f7"]),
    row(DiffOpenSource, Editor, &["cmd+down"], &["f4"]),
    row(
        NextDiffFile,
        Editor,
        &["ctrl+shift+right"],
        &["shift+alt+right"],
    ),
    row(
        PreviousDiffFile,
        Editor,
        &["ctrl+shift+left"],
        &["shift+alt+left"],
    ),
    row(GitRevertChange, Editor, &["alt+cmd+z"], &["ctrl+alt+z"]),
    row(FindNext, EditorOrFind, &["cmd+g"], &["f3"]),
    row(FindPrevious, EditorOrFind, &["shift+cmd+g"], &["shift+f3"]),
    row(Find, Global, &["cmd+f"], &["ctrl+f"]),
    row(Replace, Global, &["cmd+r"], &["ctrl+r"]),
    row(FindInFiles, Global, &["shift+cmd+f"], &["ctrl+shift+f"]),
    row(ReplaceInFiles, Global, &["shift+cmd+r"], &["ctrl+shift+r"]),
    row(NextResult, Global, &["alt+cmd+down"], &["ctrl+alt+down"]),
    row(PreviousResult, Global, &["alt+cmd+up"], &["ctrl+alt+up"]),
    row(
        NewFile,
        Global,
        &["cmd+n", "shift+cmd+n"],
        &["alt+insert", "ctrl+shift+alt+insert"],
    ),
    row(Save, Global, &["cmd+s"], &["ctrl+s"]),
    // 「最近的文件」：本窗口在当前目录中最近打开过的文件。
    row(OpenRecentFile, Global, &["cmd+e"], &["ctrl+e"]),
    row(CloseTab, Global, &["cmd+w"], &["ctrl+f4"]),
    row(
        NextTab,
        Global,
        &["ctrl+right", "shift+cmd+]"],
        &["alt+right"],
    ),
    row(
        PreviousTab,
        Global,
        &["ctrl+left", "shift+cmd+["],
        &["alt+left"],
    ),
    // 两套方案在三个系统上都是 Ctrl+Tab（macOS 上同样是 Control），按住期间列出最近使用的标签页。
    row(SwitchTab, Global, &["ctrl+tab"], &["ctrl+tab"]),
    row(
        SwitchTabBack,
        Global,
        &["ctrl+shift+tab"],
        &["ctrl+shift+tab"],
    ),
    row(CopyPath, Global, &["shift+cmd+c"], &["ctrl+shift+c"]),
    row(Paste, Global, &["cmd+v"], &["ctrl+v", "shift+insert"]),
    row(Quit, Global, &["cmd+q"], &[]),
    row(
        ToggleSidebar,
        Global,
        &["shift+cmd+f12"],
        &["ctrl+shift+f12"],
    ),
    row(ShowFiles, Global, &["cmd+1"], &["alt+1"]),
    row(ShowOutline, Global, &["cmd+7"], &["alt+7"]),
    row(GitFocusChanges, Global, &["cmd+0"], &["alt+0"]),
    row(ShowCommit, Global, &["cmd+k"], &["ctrl+k"]),
    row(GitShowLog, Global, &["cmd+9"], &["alt+9"]),
    row(GitRewordCommit, Editor, &["f2"], &["f2"]),
    // 排在编辑提交说明之后：日志中的 F2 编辑提交说明，其余位置转到下一处问题。
    row(LspNextProblem, Editor, &["f2"], &["f2"]),
    row(LspPreviousProblem, Editor, &["shift+f2"], &["shift+f2"]),
    row(LatexFocusMode, Editor, &["f8"], &["f8"]),
    row(LspRename, Editor, &["shift+f6"], &["shift+f6"]),
    row(LspCodeActions, Editor, &["alt+enter"], &["alt+enter"]),
    // 编辑区中优先于查找条的「全部替换」（`⌥⌘↩`），焦点在查找条里时仍是全部替换。
    row(InsertLineBelow, Editor, &["shift+enter"], &["shift+enter"]),
    row(
        InsertLineAbove,
        Editor,
        &["alt+cmd+enter"],
        &["ctrl+alt+enter"],
    ),
    row(GitGoToChildCommit, Editor, &["left"], &["left"]),
    row(GitGoToParentCommit, Editor, &["right"], &["right"]),
    row(GitPull, Global, &["cmd+t"], &["ctrl+t"]),
    row(GitPush, Global, &["shift+cmd+k"], &["ctrl+shift+k"]),
    row(ToggleTerminal, Everywhere, &["alt+f12"], &["alt+f12"]),
    // 切换到第几个终端：`Ctrl+数字` 在所有区域生效；macOS 上焦点在终端内时也支持 `⌘+数字`。
    row(FocusTerminal1, Everywhere, &["ctrl+1"], &["ctrl+shift+1"]),
    row(FocusTerminal1, Terminal, &["cmd+1"], &[]),
    row(FocusTerminal2, Everywhere, &["ctrl+2"], &["ctrl+shift+2"]),
    row(FocusTerminal2, Terminal, &["cmd+2"], &[]),
    row(FocusTerminal3, Everywhere, &["ctrl+3"], &["ctrl+shift+3"]),
    row(FocusTerminal3, Terminal, &["cmd+3"], &[]),
    row(FocusTerminal4, Everywhere, &["ctrl+4"], &["ctrl+shift+4"]),
    row(FocusTerminal4, Terminal, &["cmd+4"], &[]),
    row(FocusTerminal5, Everywhere, &["ctrl+5"], &["ctrl+shift+5"]),
    row(FocusTerminal5, Terminal, &["cmd+5"], &[]),
    row(FocusTerminal6, Everywhere, &["ctrl+6"], &["ctrl+shift+6"]),
    row(FocusTerminal6, Terminal, &["cmd+6"], &[]),
    row(FocusTerminal7, Everywhere, &["ctrl+7"], &["ctrl+shift+7"]),
    row(FocusTerminal7, Terminal, &["cmd+7"], &[]),
    row(FocusTerminal8, Everywhere, &["ctrl+8"], &["ctrl+shift+8"]),
    row(FocusTerminal8, Terminal, &["cmd+8"], &[]),
    row(FocusTerminal9, Everywhere, &["ctrl+9"], &["ctrl+shift+9"]),
    row(FocusTerminal9, Terminal, &["cmd+9"], &[]),
    row(RunConfiguration, Global, &["ctrl+r"], &["shift+f10"]),
    // 调试的命令只在调试期间可用，其余时候同一个键执行后面的命令。
    row(StopDebugging, Global, &["cmd+f2"], &["ctrl+f2"]),
    row(StopConfiguration, Global, &["cmd+f2"], &["ctrl+f2"]),
    row(
        StartDebugging,
        Global,
        &["ctrl+d", "f9"],
        &["shift+f9", "f9"],
    ),
    row(StepOver, Global, &["f8"], &["f8"]),
    row(StepOut, Global, &["shift+f8"], &["shift+f8"]),
    row(ToggleBreakpoint, Editor, &["cmd+f8"], &["ctrl+f8"]),
    row(
        IncreaseFontSize,
        Global,
        &["ctrl+shift+."],
        &["shift+alt+."],
    ),
    row(
        DecreaseFontSize,
        Global,
        &["ctrl+shift+,"],
        &["shift+alt+,"],
    ),
    row(ZoomIn, Everywhere, &["ctrl+alt+="], &["shift+alt+="]),
    row(ZoomOut, Everywhere, &["ctrl+alt+-"], &["shift+alt+-"]),
    row(ResetZoom, Everywhere, &["ctrl+alt+0"], &["shift+alt+0"]),
    // macOS 上与系统文本框相同的 `⌃` 字母键，IDEA 占作其他功能的（`⌃D` `⌃H` `⌃T` `⌃O`）不绑定。
    row(CursorHome, Editor, &["ctrl+a"], &[]),
    row(CursorEnd, Editor, &["ctrl+e"], &[]),
    row(CursorLeft, Editor, &["ctrl+b"], &[]),
    row(CursorRight, Editor, &["ctrl+f"], &[]),
    row(CursorUp, Editor, &["ctrl+p"], &[]),
    row(CursorDown, Editor, &["ctrl+n"], &[]),
    row(CutToLineEnd, Editor, &["ctrl+k"], &[]),
    row(ScrollToCenter, Editor, &["ctrl+l"], &[]),
];

/// IDEA 方案在 Linux 上与 Windows 不同的键。
pub(super) const IDEA_LINUX: &[PresetRow] = &[
    row(ZoomIn, Everywhere, &[], &["ctrl+shift+alt+="]),
    row(ZoomOut, Everywhere, &[], &["ctrl+shift+alt+-"]),
    row(ResetZoom, Everywhere, &[], &["ctrl+shift+alt+0"]),
];

/// VS Code 方案。
pub(super) const VSCODE: &[PresetRow] = &[
    // ⌘K 是组合键的前缀，插入链接使用 ⌥⌘K。
    row(MarkdownLink, Markdown, &["alt+cmd+k"], &["ctrl+alt+k"]),
    row(NextError, Terminal, &["f8"], &["f8"]),
    row(PreviousError, Terminal, &["shift+f8"], &["shift+f8"]),
    row(RenameFile, Tree, &["enter"], &["f2"]),
    row(DeleteFile, Tree, &["cmd+backspace", "delete"], &["delete"]),
    // 与系统的文件管理器相同。
    row(
        DeleteFilePermanently,
        Tree,
        &["alt+cmd+backspace"],
        &["shift+delete"],
    ),
    row(OpenSelected, Tree, &["cmd+down"], &["enter"]),
    row(FindInFolder, Tree, &["shift+alt+f"], &["shift+alt+f"]),
    row(FindNext, EditorOrFind, &["cmd+g", "f3"], &["f3"]),
    row(
        FindPrevious,
        EditorOrFind,
        &["shift+cmd+g", "shift+f3"],
        &["shift+f3"],
    ),
    row(GoToDefinition, Editor, &["f12"], &["f12"]),
    row(GoToImplementation, Editor, &["cmd+f12"], &["ctrl+f12"]),
    row(SwitchHeaderSource, Editor, &["alt+o"], &["alt+o"]),
    row(
        GoToRelatedFile,
        Editor,
        &["ctrl+cmd+up"],
        &["ctrl+alt+home"],
    ),
    row(FindReferences, Editor, &["shift+f12"], &["shift+f12"]),
    row(Undo, Editor, &["cmd+z"], &["ctrl+z"]),
    row(Redo, Editor, &["shift+cmd+z"], &["ctrl+y", "ctrl+shift+z"]),
    row(Cut, Editor, &["cmd+x"], &["ctrl+x"]),
    row(Cut, Tree, &["cmd+x"], &["ctrl+x"]),
    row(Copy, Editor, &["cmd+c"], &["ctrl+c", "ctrl+insert"]),
    row(Copy, Tree, &["cmd+c"], &["ctrl+c"]),
    row(SelectAll, Editor, &["cmd+a"], &["ctrl+a"]),
    row(SelectAll, NotEditor, &["cmd+a"], &["ctrl+a"]),
    row(ToggleComment, Editor, &["cmd+/"], &["ctrl+/"]),
    row(
        ToggleBlockComment,
        Editor,
        &["shift+alt+a"],
        &["shift+alt+a"],
    ),
    row(DeleteLine, Editor, &["shift+cmd+k"], &["ctrl+shift+k"]),
    row(DeleteAllLeft, Editor, &["cmd+backspace"], &[]),
    row(IndentLines, Editor, &["cmd+]"], &["ctrl+]"]),
    row(OutdentLines, Editor, &["cmd+["], &["ctrl+["]),
    row(MoveLinesUp, Editor, &["alt+up"], &["alt+up"]),
    row(MoveLinesDown, Editor, &["alt+down"], &["alt+down"]),
    row(CopyLinesUp, Editor, &["shift+alt+up"], &["shift+alt+up"]),
    row(
        CopyLinesDown,
        Editor,
        &["shift+alt+down"],
        &["shift+alt+down"],
    ),
    row(Format, Editor, &["shift+alt+f"], &["shift+alt+f"]),
    row(
        FormatSelection,
        Editor,
        &["cmd+k cmd+f"],
        &["ctrl+k ctrl+f"],
    ),
    row(
        TrimTrailingWhitespace,
        Editor,
        &["cmd+k cmd+x"],
        &["ctrl+k ctrl+x"],
    ),
    row(ChangeLanguageMode, Global, &["cmd+k m"], &["ctrl+k m"]),
    row(Fold, Editor, &["alt+cmd+["], &["ctrl+shift+["]),
    row(Unfold, Editor, &["alt+cmd+]"], &["ctrl+shift+]"]),
    row(ToggleFold, Editor, &["cmd+k cmd+l"], &["ctrl+k ctrl+l"]),
    row(
        FoldRecursively,
        Editor,
        &["cmd+k cmd+["],
        &["ctrl+k ctrl+["],
    ),
    row(
        UnfoldRecursively,
        Editor,
        &["cmd+k cmd+]"],
        &["ctrl+k ctrl+]"],
    ),
    row(FoldAll, Editor, &["cmd+k cmd+0"], &["ctrl+k ctrl+0"]),
    row(UnfoldAll, Editor, &["cmd+k cmd+j"], &["ctrl+k ctrl+j"]),
    row(FoldLevel1, Editor, &["cmd+k cmd+1"], &["ctrl+k ctrl+1"]),
    row(FoldLevel2, Editor, &["cmd+k cmd+2"], &["ctrl+k ctrl+2"]),
    row(FoldLevel3, Editor, &["cmd+k cmd+3"], &["ctrl+k ctrl+3"]),
    row(FoldLevel4, Editor, &["cmd+k cmd+4"], &["ctrl+k ctrl+4"]),
    row(FoldLevel5, Editor, &["cmd+k cmd+5"], &["ctrl+k ctrl+5"]),
    row(FoldLevel6, Editor, &["cmd+k cmd+6"], &["ctrl+k ctrl+6"]),
    row(FoldLevel7, Editor, &["cmd+k cmd+7"], &["ctrl+k ctrl+7"]),
    row(JoinLines, Editor, &["ctrl+j"], &[]),
    row(JumpToBracket, Editor, &["shift+cmd+\\"], &["ctrl+shift+\\"]),
    row(
        ExpandSelection,
        Editor,
        &["ctrl+shift+cmd+right", "ctrl+shift+right"],
        &["shift+alt+right"],
    ),
    row(
        ShrinkSelection,
        Editor,
        &["ctrl+shift+cmd+left", "ctrl+shift+left"],
        &["shift+alt+left"],
    ),
    row(SelectLine, Editor, &["cmd+l"], &["ctrl+l"]),
    row(AddCursorAbove, Editor, &["alt+cmd+up"], &["ctrl+alt+up"]),
    row(
        AddCursorBelow,
        Editor,
        &["alt+cmd+down"],
        &["ctrl+alt+down"],
    ),
    row(AddNextOccurrence, Editor, &["cmd+d"], &["ctrl+d"]),
    row(
        SkipToNextOccurrence,
        Editor,
        &["cmd+k cmd+d"],
        &["ctrl+k ctrl+d"],
    ),
    row(
        SelectAllOccurrences,
        Editor,
        &["shift+cmd+l"],
        &["ctrl+shift+l"],
    ),
    row(RemoveSecondaryCursors, Editor, &["escape"], &["escape"]),
    row(
        AddCursorsToLineEnds,
        Editor,
        &["shift+alt+i"],
        &["shift+alt+i"],
    ),
    row(CursorUndo, Editor, &["cmd+u"], &["ctrl+u"]),
    row(ScrollLineUp, Editor, &[], &["ctrl+up"]),
    row(ScrollLineDown, Editor, &[], &["ctrl+down"]),
    row(
        ColumnSelectUp,
        Editor,
        &["shift+alt+cmd+up"],
        &["ctrl+shift+alt+up"],
    ),
    row(
        ColumnSelectDown,
        Editor,
        &["shift+alt+cmd+down"],
        &["ctrl+shift+alt+down"],
    ),
    row(
        ColumnSelectLeft,
        Editor,
        &["shift+alt+cmd+left"],
        &["ctrl+shift+alt+left"],
    ),
    row(
        ColumnSelectRight,
        Editor,
        &["shift+alt+cmd+right"],
        &["ctrl+shift+alt+right"],
    ),
    row(CopyPath, NotEditor, &["alt+cmd+c"], &[]),
    row(CopyPath, EditorOrFind, &["cmd+k alt+cmd+c"], &[]),
    row(CopyRelativePath, NotEditor, &["shift+alt+cmd+c"], &[]),
    row(
        CopyRelativePath,
        EditorOrFind,
        &["cmd+k shift+alt+cmd+c"],
        &[],
    ),
    row(RevealInFinder, NotEditor, &["alt+cmd+r"], &["shift+alt+r"]),
    // 与侧栏开关同键：没有选区时让给侧栏开关。
    row(MarkdownBold, Markdown, &["cmd+b"], &["ctrl+b"]),
    row(MarkdownItalic, Markdown, &["cmd+i"], &["ctrl+i"]),
    row(CopyActivePath, Global, &["cmd+k p"], &["ctrl+k p"]),
    row(RevealActiveFile, Global, &["cmd+k r"], &["ctrl+k r"]),
    row(OpenInTerminal, Global, &["shift+cmd+c"], &["ctrl+shift+c"]),
    row(ToggleWordWrap, Global, &["alt+z"], &["alt+z"]),
    row(TogglePreview, Editor, &["shift+cmd+v"], &["ctrl+shift+v"]),
    row(
        ShowCommands,
        Global,
        &["shift+cmd+p", "f1"],
        &["ctrl+shift+p", "f1"],
    ),
    row(QuickOpen, Global, &["cmd+p"], &["ctrl+p", "ctrl+e"]),
    row(GoToSymbol, Global, &["shift+cmd+o"], &["ctrl+shift+o"]),
    row(GoToLine, Global, &["ctrl+g"], &["ctrl+g"]),
    row(GoBack, Global, &["ctrl+-"], &["alt+left"]),
    row(GoForward, Global, &["ctrl+shift+-"], &["alt+right"]),
    row(JumpHistory, Global, &["alt+cmd+e"], &["ctrl+alt+e"]),
    row(Settings, Global, &["cmd+,"], &["ctrl+,"]),
    row(
        KeyboardShortcuts,
        Global,
        &["cmd+k cmd+s"],
        &["ctrl+k ctrl+s"],
    ),
    row(NewFile, Global, &["cmd+n"], &["ctrl+n"]),
    row(NewWindow, Global, &["shift+cmd+n"], &["ctrl+shift+n"]),
    row(OpenFile, Global, &["cmd+o"], &["ctrl+o"]),
    row(OpenRecent, Global, &["ctrl+r"], &["ctrl+r"]),
    // 「打开最近的文件」没有对应的命令，不绑定：`Ctrl+E` 在本方案中是快速打开。
    row(Save, Global, &["cmd+s"], &["ctrl+s"]),
    row(SaveAs, Global, &["shift+cmd+s"], &["ctrl+shift+s"]),
    row(SaveAll, Global, &["alt+cmd+s"], &["ctrl+k s"]),
    row(
        SaveWithoutFormatting,
        Global,
        &["cmd+k s"],
        &["ctrl+k ctrl+shift+s"],
    ),
    row(CloseTab, Global, &["cmd+w"], &["ctrl+f4", "ctrl+w"]),
    row(CloseWindow, Global, &["shift+cmd+w"], &["ctrl+shift+w"]),
    row(CloseOtherTabs, Global, &["alt+cmd+t"], &[]),
    row(CloseAllTabs, Global, &["cmd+k cmd+w"], &["ctrl+k ctrl+w"]),
    row(SplitRight, Global, &["cmd+\\"], &["ctrl+\\"]),
    row(SplitDown, Global, &["cmd+k cmd+\\"], &["ctrl+k ctrl+\\"]),
    row(
        NextPane,
        Global,
        &["cmd+k cmd+right"],
        &["ctrl+k ctrl+right"],
    ),
    row(
        PreviousPane,
        Global,
        &["cmd+k cmd+left"],
        &["ctrl+k ctrl+left"],
    ),
    row(SplitTerminal, Terminal, &["cmd+\\"], &["ctrl+shift+5"]),
    row(
        NextTerminalPane,
        Terminal,
        &["alt+cmd+right"],
        &["alt+right"],
    ),
    row(
        PreviousTerminalPane,
        Terminal,
        &["alt+cmd+left"],
        &["alt+left"],
    ),
    row(ReopenClosed, Global, &["shift+cmd+t"], &["ctrl+shift+t"]),
    row(
        NextTab,
        Global,
        &["alt+cmd+right", "shift+cmd+]"],
        &["ctrl+pagedown"],
    ),
    row(
        PreviousTab,
        Global,
        &["alt+cmd+left", "shift+cmd+["],
        &["ctrl+pageup"],
    ),
    // 两套方案在三个系统上都是 Ctrl+Tab（macOS 上同样是 Control），按住期间列出最近使用的标签页。
    row(SwitchTab, Global, &["ctrl+tab"], &["ctrl+tab"]),
    row(
        SwitchTabBack,
        Global,
        &["ctrl+shift+tab"],
        &["ctrl+shift+tab"],
    ),
    row(FocusTab1, Global, &["ctrl+1"], &["alt+1"]),
    row(FocusTab2, Global, &["ctrl+2"], &["alt+2"]),
    row(FocusTab3, Global, &["ctrl+3"], &["alt+3"]),
    row(FocusTab4, Global, &["ctrl+4"], &["alt+4"]),
    row(FocusTab5, Global, &["ctrl+5"], &["alt+5"]),
    row(FocusTab6, Global, &["ctrl+6"], &["alt+6"]),
    row(FocusTab7, Global, &["ctrl+7"], &["alt+7"]),
    row(FocusTab8, Global, &["ctrl+8"], &["alt+8"]),
    row(FocusTab9, Global, &["ctrl+9"], &["alt+9"]),
    row(CloseFolder, Global, &["cmd+k f"], &["ctrl+k f"]),
    row(Quit, Global, &["cmd+q"], &[]),
    row(Paste, Global, &["cmd+v"], &["ctrl+v", "shift+insert"]),
    row(Find, Global, &["cmd+f"], &["ctrl+f"]),
    row(Replace, Global, &["alt+cmd+f"], &["ctrl+h"]),
    row(FindInFiles, Global, &["shift+cmd+f"], &["ctrl+shift+f"]),
    row(ReplaceInFiles, Global, &["shift+cmd+h"], &["ctrl+shift+h"]),
    row(NextResult, Global, &["f4"], &["f4"]),
    row(PreviousResult, Global, &["shift+f4"], &["shift+f4"]),
    // 排在下一处问题之前：编辑 LaTeX 源码时 F8 切换专注模式，其余文件转到下一处问题。
    row(LatexFocusMode, Editor, &["f8"], &["f8"]),
    row(LspNextProblem, Editor, &["f8"], &["f8"]),
    row(LspPreviousProblem, Editor, &["shift+f8"], &["shift+f8"]),
    row(LspHover, Editor, &["cmd+k cmd+i"], &["ctrl+k ctrl+i"]),
    row(
        LspComplete,
        Editor,
        &["ctrl+space", "cmd+i"],
        &["ctrl+space", "ctrl+i"],
    ),
    row(NextDifference, Editor, &["f7", "alt+f5"], &["f7", "alt+f5"]),
    row(
        PreviousDifference,
        Editor,
        &["shift+f7", "shift+alt+f5"],
        &["shift+f7", "shift+alt+f5"],
    ),
    row(
        GitRevertChange,
        Editor,
        &["cmd+k cmd+r"],
        &["ctrl+k ctrl+r"],
    ),
    row(ToggleSidebar, Global, &["cmd+b"], &["ctrl+b"]),
    row(FocusSidebar, Global, &["cmd+0"], &["ctrl+0"]),
    row(ShowFiles, Global, &["shift+cmd+e"], &["ctrl+shift+e"]),
    row(ShowCommit, Global, &["ctrl+shift+g"], &["ctrl+shift+g"]),
    // 本方案没有这个命令；F2 是重命名，编辑提交说明与之相当。
    row(GitRewordCommit, Editor, &["f2"], &["f2"]),
    row(LspRename, Editor, &["f2"], &["f2"]),
    row(LspCodeActions, Editor, &["cmd+."], &["ctrl+."]),
    row(InsertLineBelow, Editor, &["cmd+enter"], &["ctrl+enter"]),
    row(
        InsertLineAbove,
        Editor,
        &["shift+cmd+enter"],
        &["ctrl+shift+enter"],
    ),
    // 本方案没有提交日志，转到子提交、父提交沿用 IDEA 方案的键。
    row(GitGoToChildCommit, Editor, &["left"], &["left"]),
    row(GitGoToParentCommit, Editor, &["right"], &["right"]),
    row(ToggleTerminal, Everywhere, &["ctrl+`"], &["ctrl+`"]),
    row(
        NewTerminal,
        Everywhere,
        &["ctrl+shift+`"],
        &["ctrl+shift+`"],
    ),
    row(ShowPreviewSplit, Editor, &["cmd+k v"], &["ctrl+k v"]),
    row(CompareWithSaved, Editor, &["cmd+k d"], &["ctrl+k d"]),
    // 切换到第几个终端：macOS 上在终端里支持 `Ctrl+数字` 与 `⌘+数字`；其他系统上在所有区域
    // 生效，终端里的 `Ctrl+Shift+5` 仍是拆分终端。
    row(FocusTerminal1, Terminal, &["ctrl+1", "cmd+1"], &[]),
    row(FocusTerminal1, Everywhere, &[], &["ctrl+shift+1"]),
    row(FocusTerminal2, Terminal, &["ctrl+2", "cmd+2"], &[]),
    row(FocusTerminal2, Everywhere, &[], &["ctrl+shift+2"]),
    row(FocusTerminal3, Terminal, &["ctrl+3", "cmd+3"], &[]),
    row(FocusTerminal3, Everywhere, &[], &["ctrl+shift+3"]),
    row(FocusTerminal4, Terminal, &["ctrl+4", "cmd+4"], &[]),
    row(FocusTerminal4, Everywhere, &[], &["ctrl+shift+4"]),
    row(FocusTerminal5, Terminal, &["ctrl+5", "cmd+5"], &[]),
    row(FocusTerminal5, Everywhere, &[], &["ctrl+shift+5"]),
    row(FocusTerminal6, Terminal, &["ctrl+6", "cmd+6"], &[]),
    row(FocusTerminal6, Everywhere, &[], &["ctrl+shift+6"]),
    row(FocusTerminal7, Terminal, &["ctrl+7", "cmd+7"], &[]),
    row(FocusTerminal7, Everywhere, &[], &["ctrl+shift+7"]),
    row(FocusTerminal8, Terminal, &["ctrl+8", "cmd+8"], &[]),
    row(FocusTerminal8, Everywhere, &[], &["ctrl+shift+8"]),
    row(FocusTerminal9, Terminal, &["ctrl+9", "cmd+9"], &[]),
    row(FocusTerminal9, Everywhere, &[], &["ctrl+shift+9"]),
    // 焦点在终端里也开关面板；终端应用优先时 Ctrl+J 交给程序（换行）。
    row(ToggleTerminalPanel, Everywhere, &["cmd+j"], &["ctrl+j"]),
    row(
        ToggleOtherTerminalPanel,
        Everywhere,
        &["alt+cmd+b"],
        &["ctrl+alt+b"],
    ),
    // 调试的命令只在调试期间可用，其余时候同一个键执行后面的命令。
    row(StopDebugging, Global, &["shift+f5"], &["shift+f5"]),
    row(StopConfiguration, Global, &["shift+f5"], &["shift+f5"]),
    row(StartDebugging, Global, &["f5"], &["f5"]),
    row(
        RestartDebugging,
        Global,
        &["shift+cmd+f5"],
        &["ctrl+shift+f5"],
    ),
    row(PauseDebugging, Global, &["f6"], &["f6"]),
    row(StepOver, Global, &["f10"], &["f10"]),
    row(StepInto, Global, &["f11"], &["f11"]),
    row(StepOut, Global, &["shift+f11"], &["shift+f11"]),
    row(ToggleBreakpoint, Editor, &["f9"], &["f9"]),
    row(CopyPath, Global, &[], &["shift+alt+c"]),
    row(CopyRelativePath, Global, &[], &["ctrl+k ctrl+shift+c"]),
    row(OpenFolder, Global, &[], &["ctrl+k ctrl+o"]),
    row(
        ZoomIn,
        Everywhere,
        &["cmd+=", "shift+cmd+=", "cmd+numpad_add"],
        &["ctrl+=", "ctrl+shift+=", "ctrl+numpad_add"],
    ),
    row(
        ZoomOut,
        Everywhere,
        &["cmd+-", "shift+cmd+-", "cmd+numpad_subtract"],
        &["ctrl+-", "ctrl+shift+-", "ctrl+numpad_subtract"],
    ),
    row(ResetZoom, Everywhere, &["cmd+numpad0"], &["ctrl+numpad0"]),
    // Windows、Linux 上的全屏；macOS 上的 ⌃⌘F 见 `COMMON`。
    row(ToggleFullScreen, Global, &[], &["f11"]),
    row(RunConfiguration, Global, &["ctrl+f5"], &["ctrl+f5"]),
    row(SendHttpRequest, Editor, &["alt+cmd+r"], &["ctrl+alt+r"]),
    // macOS 上与系统文本框相同的 `⌃` 字母键。
    row(CursorLineStart, Editor, &["ctrl+a", "ctrl+shift+a"], &[]),
    row(CursorLineEnd, Editor, &["ctrl+e", "ctrl+shift+e"], &[]),
    row(CursorLeft, Editor, &["ctrl+b"], &[]),
    row(CursorRight, Editor, &["ctrl+f"], &[]),
    row(CursorUp, Editor, &["ctrl+p"], &[]),
    row(CursorDown, Editor, &["ctrl+n"], &[]),
    row(DeleteLeft, Editor, &["ctrl+h"], &[]),
    row(DeleteRight, Editor, &["ctrl+d"], &[]),
    row(DeleteAllRight, Editor, &["ctrl+k"], &[]),
    row(TransposeLetters, Editor, &["ctrl+t"], &[]),
    row(InsertLineBreak, Editor, &["ctrl+o"], &[]),
];

/// VS Code 方案在 Linux 上与 Windows 不同的键。
pub(super) const VSCODE_LINUX: &[PresetRow] = &[
    row(CopyLinesUp, Editor, &[], &["ctrl+shift+alt+up"]),
    row(CopyLinesDown, Editor, &[], &["ctrl+shift+alt+down"]),
    row(Format, Editor, &[], &["ctrl+shift+i"]),
    row(AddCursorAbove, Editor, &[], &["shift+alt+up"]),
    row(AddCursorBelow, Editor, &[], &["shift+alt+down"]),
    row(ColumnSelectUp, Editor, &[], &[]),
    row(ColumnSelectDown, Editor, &[], &[]),
    row(ColumnSelectLeft, Editor, &[], &[]),
    row(ColumnSelectRight, Editor, &[], &[]),
    row(CopyPath, NotEditor, &[], &["ctrl+alt+c"]),
    row(CopyPath, EditorOrFind, &[], &["ctrl+k ctrl+alt+c"]),
    row(CopyRelativePath, NotEditor, &[], &["ctrl+shift+alt+c"]),
    row(
        CopyRelativePath,
        EditorOrFind,
        &[],
        &["ctrl+k ctrl+shift+alt+c"],
    ),
    row(RevealInFinder, NotEditor, &[], &["ctrl+alt+r"]),
    row(ToggleBlockComment, Editor, &[], &["ctrl+shift+a"]),
    row(SaveAll, Global, &[], &["ctrl+alt+s"]),
    row(GoBack, Global, &[], &["alt+left", "ctrl+alt+-"]),
    row(GoForward, Global, &[], &["alt+right", "ctrl+shift+-"]),
    row(CloseTab, Global, &[], &["ctrl+w", "ctrl+f4"]),
    row(Quit, Global, &[], &["ctrl+q"]),
    row(CopyPath, Global, &[], &[]),
    row(CopyRelativePath, Global, &[], &[]),
    row(
        ZoomOut,
        Everywhere,
        &[],
        &["ctrl+-", "ctrl+numpad_subtract"],
    ),
];
