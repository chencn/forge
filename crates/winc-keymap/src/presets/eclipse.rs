//! Eclipse 方案：Eclipse 默认方案（`Default`）中的快捷键，macOS 上 `Ctrl` 换成 `⌘`。
//!
//! Eclipse 没有对应命令的（终端、Git、侧栏视图等），沿用 IDEA 方案中没有被本表占用的键（见
//! [`Preset::bindings`]），与 IntelliJ 的 Eclipse 方案以默认方案为基础相同；[`RESERVED`] 中的键
//! 除外。

use super::*;

/// Eclipse 常用、Winc 没有对应命令的键（类型层次、打开类型、整理导入、上次编辑位置、最大化、
/// 增量查找、全部构建、调试、跳过全部断点），分 macOS 和其他系统：不沿用 IDEA 方案中的键，避免
/// 按惯用的键执行意思不同的命令（例如 IDEA 方案的 `Ctrl+T` 是 Git 拉取）。macOS 上 `⌘Q`、`⌘M`
/// 是系统的退出、最小化，不在其中。
pub(crate) const RESERVED: (&[&str], &[&str]) = (
    &[
        "cmd+t",
        "shift+cmd+t",
        "shift+cmd+o",
        "cmd+j",
        "cmd+b",
        "alt+cmd+b",
        "shift+cmd+b",
    ],
    &[
        "ctrl+t",
        "ctrl+shift+t",
        "ctrl+shift+o",
        "ctrl+q",
        "ctrl+m",
        "ctrl+j",
        "ctrl+b",
        "ctrl+alt+b",
        "ctrl+shift+b",
        "f11",
    ],
);

/// Eclipse 方案。
pub(crate) const ECLIPSE: &[PresetRow] = &[
    row(RenameFile, Tree, &["f2"], &["f2"]),
    row(DeleteFile, Tree, &["backspace", "delete"], &["delete"]),
    row(OpenSelected, Tree, &["enter", "f3"], &["enter", "f3"]),
    row(FindInFolder, Tree, &["ctrl+h"], &["ctrl+h"]),
    row(Cut, Tree, &["cmd+x"], &["ctrl+x"]),
    row(Copy, Tree, &["cmd+c"], &["ctrl+c"]),
    // 「打开资源」「快速大纲」「快速访问」「转到行」。
    row(QuickOpen, Global, &["shift+cmd+r"], &["ctrl+shift+r"]),
    row(GoToSymbol, Global, &["cmd+o"], &["ctrl+o"]),
    row(ShowCommands, Global, &["cmd+3"], &["ctrl+3"]),
    row(GoToLine, Global, &["cmd+l"], &["ctrl+l"]),
    row(GoToDefinition, Editor, &["f3"], &["f3"]),
    row(SwitchHeaderSource, Editor, &["alt+o"], &["alt+o"]),
    row(
        GoToRelatedFile,
        Editor,
        &["ctrl+cmd+up"],
        &["ctrl+alt+home"],
    ),
    row(FindReferences, Editor, &["shift+cmd+g"], &["ctrl+shift+g"]),
    row(GoBack, Global, &["cmd+["], &["alt+left"]),
    row(GoForward, Global, &["cmd+]"], &["alt+right"]),
    row(Settings, Global, &["cmd+,"], &[]),
    row(
        KeyboardShortcuts,
        Global,
        &["shift+cmd+l"],
        &["ctrl+shift+l"],
    ),
    row(Format, Editor, &["shift+cmd+f"], &["ctrl+shift+f"]),
    row(Undo, Editor, &["cmd+z"], &["ctrl+z"]),
    row(Redo, Editor, &["shift+cmd+z"], &["ctrl+y"]),
    row(Cut, Editor, &["cmd+x"], &["ctrl+x", "shift+delete"]),
    row(Copy, Editor, &["cmd+c"], &["ctrl+c", "ctrl+insert"]),
    row(SelectAll, Editor, &["cmd+a"], &["ctrl+a"]),
    row(SelectAll, NotEditor, &["cmd+a"], &["ctrl+a"]),
    row(
        ToggleComment,
        Editor,
        &["cmd+/", "cmd+7"],
        &["ctrl+/", "ctrl+7"],
    ),
    row(DeleteLine, Editor, &["cmd+d"], &["ctrl+d"]),
    row(MoveLinesUp, Editor, &["alt+up"], &["alt+up"]),
    row(MoveLinesDown, Editor, &["alt+down"], &["alt+down"]),
    row(CopyLinesUp, Editor, &["alt+cmd+up"], &["ctrl+alt+up"]),
    row(CopyLinesDown, Editor, &["alt+cmd+down"], &["ctrl+alt+down"]),
    row(JoinLines, Editor, &["alt+cmd+j"], &["ctrl+alt+j"]),
    row(
        ExpandSelection,
        Editor,
        &["shift+alt+up"],
        &["shift+alt+up"],
    ),
    row(
        ShrinkSelection,
        Editor,
        &["shift+alt+down"],
        &["shift+alt+down"],
    ),
    row(JumpToBracket, Editor, &["shift+cmd+p"], &["ctrl+shift+p"]),
    row(InsertLineBelow, Editor, &["shift+enter"], &["shift+enter"]),
    row(
        InsertLineAbove,
        Editor,
        &["shift+cmd+enter"],
        &["ctrl+shift+enter"],
    ),
    row(
        TransformToUppercase,
        Editor,
        &["shift+cmd+x"],
        &["ctrl+shift+x"],
    ),
    row(
        TransformToLowercase,
        Editor,
        &["shift+cmd+y"],
        &["ctrl+shift+y"],
    ),
    row(
        Fold,
        Editor,
        &["cmd+numpad_subtract"],
        &["ctrl+numpad_subtract"],
    ),
    row(Unfold, Editor, &["cmd+numpad_add"], &["ctrl+numpad_add"]),
    row(
        FoldAll,
        Editor,
        &["shift+cmd+numpad_divide"],
        &["ctrl+shift+numpad_divide"],
    ),
    row(
        UnfoldAll,
        Editor,
        &["cmd+numpad_multiply"],
        &["ctrl+numpad_multiply"],
    ),
    // 排在提示之前：日志中的 F2 编辑提交说明，其余位置显示提示。
    row(GitRewordCommit, Editor, &["f2"], &["f2"]),
    row(LspHover, Editor, &["f2"], &["f2"]),
    row(LspComplete, Editor, &["ctrl+space"], &["ctrl+space"]),
    row(LspCodeActions, Editor, &["cmd+1"], &["ctrl+1"]),
    row(LspRename, Editor, &["alt+cmd+r"], &["shift+alt+r"]),
    // 「下一处、上一处标注」：差异中是改动，其余位置是问题。macOS 上 `⌘,` 是设置。
    row(LspNextProblem, Editor, &["cmd+."], &["ctrl+."]),
    row(LspPreviousProblem, Editor, &["shift+cmd+."], &["ctrl+,"]),
    row(NextDifference, Editor, &["cmd+."], &["ctrl+."]),
    row(PreviousDifference, Editor, &["shift+cmd+."], &["ctrl+,"]),
    row(FindNext, EditorOrFind, &["cmd+k"], &["ctrl+k"]),
    row(
        FindPrevious,
        EditorOrFind,
        &["shift+cmd+k"],
        &["ctrl+shift+k"],
    ),
    row(Find, Global, &["cmd+f"], &["ctrl+f"]),
    row(FindInFiles, Global, &["ctrl+h"], &["ctrl+h"]),
    row(NewFile, Global, &["cmd+n"], &["ctrl+n"]),
    row(Save, Global, &["cmd+s"], &["ctrl+s"]),
    row(SaveAll, Global, &["shift+cmd+s"], &["ctrl+shift+s"]),
    // 「快速切换编辑器」列出打开过的文件。
    row(OpenRecentFile, Global, &["cmd+e"], &["ctrl+e"]),
    row(CloseTab, Global, &["cmd+w"], &["ctrl+w", "ctrl+f4"]),
    row(
        CloseAllTabs,
        Global,
        &["shift+cmd+w"],
        &["ctrl+shift+w", "ctrl+shift+f4"],
    ),
    row(NextTab, Global, &["shift+cmd+]"], &["ctrl+pagedown"]),
    row(PreviousTab, Global, &["shift+cmd+["], &["ctrl+pageup"]),
    // 与其他方案一样另有 `Ctrl+Tab`：按住期间列出最近使用的标签页。
    row(
        SwitchTab,
        Global,
        &["ctrl+tab", "cmd+f6"],
        &["ctrl+tab", "ctrl+f6"],
    ),
    row(
        SwitchTabBack,
        Global,
        &["ctrl+shift+tab", "shift+cmd+f6"],
        &["ctrl+shift+tab", "ctrl+shift+f6"],
    ),
    row(RevealActiveInTree, Global, &["alt+cmd+w"], &["shift+alt+w"]),
    row(Paste, Global, &["cmd+v"], &["ctrl+v", "shift+insert"]),
    row(Quit, Global, &["cmd+q"], &[]),
    row(RunConfiguration, Global, &["cmd+f11"], &["ctrl+f11"]),
    row(StopConfiguration, Global, &["cmd+f2"], &["ctrl+f2"]),
    row(IncreaseFontSize, Global, &["cmd+="], &["ctrl+="]),
    row(DecreaseFontSize, Global, &["cmd+-"], &["ctrl+-"]),
    row(
        ToggleTerminal,
        Everywhere,
        &["shift+alt+cmd+t"],
        &["ctrl+shift+alt+t"],
    ),
];
