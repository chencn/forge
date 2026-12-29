//! 命令与 IDEA、VS Code 中同一操作的标识，导入快捷键时用来对应命令。

use super::*;

use Action::*;

/// 命令与其他编辑器中同一操作的标识：IDEA 的 action id，VS Code 的命令 id。
const IDS: &[(Action, &[&str], &[&str])] = &[
    (QuickOpen, &["GotoFile"], &["workbench.action.quickOpen"]),
    (
        GoToSymbol,
        &["FileStructurePopup"],
        &["workbench.action.gotoSymbol"],
    ),
    (GoToLine, &["GotoLine"], &["workbench.action.gotoLine"]),
    (
        GoToDefinition,
        &["GotoDeclaration"],
        &[
            "editor.action.revealDefinition",
            "editor.action.goToDeclaration",
        ],
    ),
    (
        GoToDefinitionBeside,
        &[],
        &["editor.action.revealDefinitionAside"],
    ),
    (
        GoToImplementation,
        &["GotoImplementation"],
        &["editor.action.goToImplementation"],
    ),
    (
        GoToSupertypes,
        &["GotoSuperMethod"],
        &["editor.showSupertypes"],
    ),
    (GoToDeclaration, &[], &["editor.action.revealDeclaration"]),
    (
        SwitchHeaderSource,
        &["CIDR.Lang.SwitchHeaderSource"],
        &["C_Cpp.SwitchHeaderSource", "clangd.switchheadersource"],
    ),
    (GoToRelatedFile, &["GotoRelated"], &[]),
    (
        GoToTypeDefinition,
        &["GotoTypeDeclaration"],
        &["editor.action.goToTypeDefinition"],
    ),
    (
        FindReferences,
        &["FindUsages", "ShowUsages"],
        &[
            "editor.action.goToReferences",
            "references-view.findReferences",
        ],
    ),
    (GoBack, &["Back"], &["workbench.action.navigateBack"]),
    (
        GoForward,
        &["Forward"],
        &["workbench.action.navigateForward"],
    ),
    (JumpHistory, &["RecentLocations"], &[]),
    (
        ShowCommands,
        &["GotoAction"],
        &["workbench.action.showCommands"],
    ),
    (
        Settings,
        &["ShowSettings"],
        &["workbench.action.openSettings"],
    ),
    (
        KeyboardShortcuts,
        &[],
        &["workbench.action.openGlobalKeybindings"],
    ),
    (RecordKeys, &[], &["keybindings.editor.recordSearchKeys"]),
    (Format, &["ReformatCode"], &["editor.action.formatDocument"]),
    (FormatSelection, &[], &["editor.action.formatSelection"]),
    (
        CompareWithClipboard,
        &["CompareClipboardWithSelection"],
        &["workbench.files.action.compareWithClipboard"],
    ),
    (
        CompareWithSaved,
        &[],
        &["workbench.files.action.compareWithSaved"],
    ),
    (Fix, &["ShowIntentionActions"], &["editor.action.quickFix"]),
    (Find, &["Find"], &["actions.find"]),
    (
        Replace,
        &["Replace"],
        &["editor.action.startFindReplaceAction"],
    ),
    (
        FindNext,
        &["FindNext"],
        &["editor.action.nextMatchFindAction"],
    ),
    (
        FindPrevious,
        &["FindPrevious"],
        &["editor.action.previousMatchFindAction"],
    ),
    (HighlightWord, &["HighlightUsagesInFile"], &[]),
    (ReplaceOne, &[], &["editor.action.replaceOne"]),
    (ReplaceAll, &[], &["editor.action.replaceAll"]),
    (
        SelectAllMatches,
        &["SelectAllOccurrences"],
        &["editor.action.selectAllMatches"],
    ),
    (
        ToggleCase,
        &[],
        &["toggleFindCaseSensitive", "toggleSearchCaseSensitive"],
    ),
    (
        ToggleWord,
        &[],
        &["toggleFindWholeWord", "toggleSearchWholeWord"],
    ),
    (ToggleRegex, &[], &["toggleFindRegex", "toggleSearchRegex"]),
    (
        FindInFiles,
        &["FindInPath"],
        &["workbench.action.findInFiles"],
    ),
    (
        ReplaceInFiles,
        &["ReplaceInPath"],
        &["workbench.action.replaceInFiles"],
    ),
    (ReplaceAllInFiles, &[], &["search.action.replaceAll"]),
    (
        NextResult,
        &["NextOccurence"],
        &["search.action.focusNextSearchResult"],
    ),
    (
        PreviousResult,
        &["PreviousOccurence"],
        &["search.action.focusPreviousSearchResult"],
    ),
    (
        NewFile,
        &["NewScratchFile", "NewElement"],
        &["workbench.action.files.newUntitledFile"],
    ),
    (NewWindow, &[], &["workbench.action.newWindow"]),
    (ReloadFromDisk, &["Synchronize"], &[]),
    (
        OpenFile,
        &["OpenFile"],
        &[
            "workbench.action.files.openFile",
            "workbench.action.files.openFileFolder",
        ],
    ),
    (OpenFolder, &[], &["workbench.action.files.openFolder"]),
    (
        OpenRecent,
        &["ManageRecentProjects"],
        &["workbench.action.openRecent"],
    ),
    (OpenRecentFile, &["RecentFiles"], &[]),
    (Save, &["SaveAll"], &["workbench.action.files.save"]),
    (
        SaveWithoutFormatting,
        &[],
        &["workbench.action.files.saveWithoutFormatting"],
    ),
    (SaveAs, &[], &["workbench.action.files.saveAs"]),
    (SaveAll, &[], &["workbench.action.files.saveAll"]),
    (
        CloseTab,
        &["CloseContent", "CloseEditor"],
        &["workbench.action.closeActiveEditor"],
    ),
    (
        CloseOtherTabs,
        &["CloseAllEditorsButActive"],
        &["workbench.action.closeOtherEditors"],
    ),
    (
        CloseAllTabs,
        &["CloseAllEditors"],
        &["workbench.action.closeAllEditors"],
    ),
    (
        ReopenClosed,
        &["ReopenClosedTab"],
        &["workbench.action.reopenClosedEditor"],
    ),
    (NextTab, &["NextTab"], &["workbench.action.nextEditor"]),
    (
        PreviousTab,
        &["PreviousTab"],
        &["workbench.action.previousEditor"],
    ),
    (
        ToggleExpandedPane,
        &[],
        &["workbench.action.toggleEditorWidths"],
    ),
    (FocusTab1, &[], &["workbench.action.openEditorAtIndex1"]),
    (FocusTab2, &[], &["workbench.action.openEditorAtIndex2"]),
    (FocusTab3, &[], &["workbench.action.openEditorAtIndex3"]),
    (FocusTab4, &[], &["workbench.action.openEditorAtIndex4"]),
    (FocusTab5, &[], &["workbench.action.openEditorAtIndex5"]),
    (FocusTab6, &[], &["workbench.action.openEditorAtIndex6"]),
    (FocusTab7, &[], &["workbench.action.openEditorAtIndex7"]),
    (FocusTab8, &[], &["workbench.action.openEditorAtIndex8"]),
    (FocusTab9, &[], &["workbench.action.openEditorAtIndex9"]),
    (SelectLastTab, &[], &["workbench.action.lastEditorInGroup"]),
    (SendHttpRequest, &[], &["rest-client.request"]),
    (
        SwitchTab,
        &["Switcher"],
        &["workbench.action.quickOpenPreviousRecentlyUsedEditorInGroup"],
    ),
    (
        SwitchTabBack,
        &[],
        &["workbench.action.quickOpenLeastRecentlyUsedEditorInGroup"],
    ),
    (
        CloseFolder,
        &["CloseProject"],
        &["workbench.action.closeFolder"],
    ),
    (CloseWindow, &[], &["workbench.action.closeWindow"]),
    (
        CopyPath,
        &["CopyPaths", "CopyAbsolutePath"],
        &["copyFilePath"],
    ),
    (
        CopyRelativePath,
        &["CopyContentRootPath", "CopySourceRootPath"],
        &["copyRelativeFilePath"],
    ),
    (CopyFileName, &["CopyFileName"], &[]),
    (CopyReference, &["CopyReference"], &[]),
    (CopyAbsoluteReference, &["CopyReference"], &[]),
    (RevealInFinder, &["RevealIn"], &["revealFileInOS"]),
    (
        CopyActivePath,
        &[],
        &["workbench.action.files.copyPathOfActiveFile"],
    ),
    (
        RevealActiveFile,
        &["RevealIn"],
        &["workbench.action.files.revealActiveFileInWindows"],
    ),
    (
        RevealActiveInTree,
        &["SelectInProjectView"],
        &["workbench.files.action.showActiveFileInExplorer"],
    ),
    (
        OpenInTerminal,
        &["Terminal.OpenInTerminal"],
        &["workbench.action.terminal.openNativeConsole"],
    ),
    (Restart, &["RestartIde"], &["workbench.action.reloadWindow"]),
    (Quit, &["Exit"], &["workbench.action.quit"]),
    (Undo, &["$Undo"], &["undo"]),
    (Redo, &["$Redo"], &["redo"]),
    (Cut, &["$Cut"], &["editor.action.clipboardCutAction"]),
    (Copy, &["$Copy"], &["editor.action.clipboardCopyAction"]),
    (Paste, &["$Paste"], &["editor.action.clipboardPasteAction"]),
    (SelectAll, &["$SelectAll"], &["editor.action.selectAll"]),
    (
        ToggleComment,
        &["CommentByLineComment"],
        &["editor.action.commentLine"],
    ),
    (
        ToggleBlockComment,
        &["CommentByBlockComment"],
        &["editor.action.blockComment"],
    ),
    (
        MarkdownBold,
        &["org.intellij.plugins.markdown.ui.actions.styling.ToggleBoldAction"],
        &[],
    ),
    (
        MarkdownItalic,
        &["org.intellij.plugins.markdown.ui.actions.styling.ToggleItalicAction"],
        &[],
    ),
    (
        MarkdownCode,
        &["org.intellij.plugins.markdown.ui.actions.styling.ToggleCodeSpanAction"],
        &[],
    ),
    (
        MarkdownStrikethrough,
        &["org.intellij.plugins.markdown.ui.actions.styling.ToggleStrikethroughAction"],
        &[],
    ),
    (
        DeleteLine,
        &["EditorDeleteLine"],
        &["editor.action.deleteLines"],
    ),
    (
        DeleteAllLeft,
        &["EditorDeleteToLineStart"],
        &["deleteAllLeft"],
    ),
    (
        CursorLineStart,
        &[],
        &["cursorLineStart", "cursorLineStartSelect"],
    ),
    (
        CursorLineEnd,
        &[],
        &["cursorLineEnd", "cursorLineEndSelect"],
    ),
    (CursorParagraphUp, &["EditorBackwardParagraph"], &[]),
    (CursorParagraphDown, &["EditorForwardParagraph"], &[]),
    (
        SelectParagraphUp,
        &["EditorBackwardParagraphWithSelection"],
        &[],
    ),
    (
        SelectParagraphDown,
        &["EditorForwardParagraphWithSelection"],
        &[],
    ),
    (
        DeleteAllRight,
        &["EditorDeleteToLineEnd"],
        &["deleteAllRight"],
    ),
    (CutToLineEnd, &["EditorCutLineEnd"], &[]),
    (TransposeLetters, &[], &["editor.action.transposeLetters"]),
    (InsertLineBreak, &["EditorSplitLine"], &["lineBreakInsert"]),
    (ScrollToCenter, &["EditorScrollToCenter"], &[]),
    (ScrollLineUp, &["EditorScrollUp"], &["scrollLineUp"]),
    (ScrollLineDown, &["EditorScrollDown"], &["scrollLineDown"]),
    (
        IndentLines,
        &["EditorIndentSelection"],
        &["editor.action.indentLines"],
    ),
    (
        OutdentLines,
        &["EditorUnindentSelection"],
        &["editor.action.outdentLines"],
    ),
    (
        MoveLinesUp,
        &["MoveLineUp"],
        &["editor.action.moveLinesUpAction"],
    ),
    (
        MoveLinesDown,
        &["MoveLineDown"],
        &["editor.action.moveLinesDownAction"],
    ),
    (CopyLinesUp, &[], &["editor.action.copyLinesUpAction"]),
    (
        CopyLinesDown,
        &["EditorDuplicateLines"],
        &["editor.action.copyLinesDownAction"],
    ),
    (
        DuplicateLineOrSelection,
        &["EditorDuplicate"],
        &["editor.action.duplicateSelection"],
    ),
    (
        JoinLines,
        &["EditorJoinLines"],
        &["editor.action.joinLines"],
    ),
    (
        ExpandSelection,
        &["EditorSelectWord"],
        &["editor.action.smartSelect.expand"],
    ),
    (
        ShrinkSelection,
        &["EditorUnSelectWord"],
        &["editor.action.smartSelect.shrink"],
    ),
    (SelectLine, &[], &["expandLineSelection"]),
    (
        AddCursorAbove,
        &["EditorCloneCaretAbove"],
        &["editor.action.insertCursorAbove"],
    ),
    (
        AddCursorBelow,
        &["EditorCloneCaretBelow"],
        &["editor.action.insertCursorBelow"],
    ),
    (
        AddNextOccurrence,
        &["SelectNextOccurrence"],
        &["editor.action.addSelectionToNextFindMatch"],
    ),
    (
        SkipToNextOccurrence,
        &[],
        &["editor.action.moveSelectionToNextFindMatch"],
    ),
    (
        SelectAllOccurrences,
        &["SelectAllOccurrences"],
        &["editor.action.selectHighlights"],
    ),
    (
        RemoveSecondaryCursors,
        &["EditorEscape"],
        &["removeSecondaryCursors"],
    ),
    (
        AddCursorsToLineEnds,
        &["EditorAddCaretPerSelectedLine"],
        &["editor.action.insertCursorAtEndOfEachLineSelected"],
    ),
    (CursorUndo, &["UnselectPreviousOccurrence"], &["cursorUndo"]),
    (CursorRedo, &[], &["cursorRedo"]),
    (ColumnSelectUp, &[], &["cursorColumnSelectUp"]),
    (ColumnSelectDown, &[], &["cursorColumnSelectDown"]),
    (ColumnSelectLeft, &[], &["cursorColumnSelectLeft"]),
    (ColumnSelectRight, &[], &["cursorColumnSelectRight"]),
    (
        JumpToBracket,
        &["EditorMatchBrace"],
        &["editor.action.jumpToBracket"],
    ),
    (TransformToggleCase, &["EditorToggleCase"], &[]),
    (
        TrimTrailingWhitespace,
        &[],
        &["editor.action.trimTrailingWhitespace"],
    ),
    (
        ChangeLanguageMode,
        &[],
        &["workbench.action.editor.changeLanguageMode"],
    ),
    (Fold, &["CollapseRegion"], &["editor.fold"]),
    (Unfold, &["ExpandRegion"], &["editor.unfold"]),
    (
        ToggleFold,
        &["CollapseExpandRegion"],
        &["editor.toggleFold"],
    ),
    (
        FoldRecursively,
        &["CollapseRegionRecursively"],
        &["editor.foldRecursively"],
    ),
    (
        UnfoldRecursively,
        &["ExpandRegionRecursively"],
        &["editor.unfoldRecursively"],
    ),
    (FoldAll, &["CollapseAllRegions"], &["editor.foldAll"]),
    (UnfoldAll, &["ExpandAllRegions"], &["editor.unfoldAll"]),
    (FoldLevel1, &["ExpandAllToLevel1"], &["editor.foldLevel1"]),
    (FoldLevel2, &["ExpandAllToLevel2"], &["editor.foldLevel2"]),
    (FoldLevel3, &["ExpandAllToLevel3"], &["editor.foldLevel3"]),
    (FoldLevel4, &["ExpandAllToLevel4"], &["editor.foldLevel4"]),
    (FoldLevel5, &["ExpandAllToLevel5"], &["editor.foldLevel5"]),
    (FoldLevel6, &["ExpandAllToLevel6"], &["editor.foldLevel6"]),
    (FoldLevel7, &["ExpandAllToLevel7"], &["editor.foldLevel7"]),
    (ToggleBookmark, &["ToggleBookmark"], &[]),
    (NextBookmark, &["GotoNextBookmark"], &[]),
    (PreviousBookmark, &["GotoPreviousBookmark"], &[]),
    (ListBookmarks, &["ShowBookmarks"], &[]),
    (
        RenameFile,
        &["RenameElement", "RenameFile"],
        &["renameFile"],
    ),
    (DeleteFile, &["$Delete"], &["moveFileToTrash"]),
    (DeleteFilePermanently, &[], &["deleteFile"]),
    (
        OpenSelected,
        &["EditSource"],
        &["explorer.openAndPassFocus", "list.select"],
    ),
    (PreviewSelected, &[], &["list.toggleExpand"]),
    (
        FindInFolder,
        &["FindInPath"],
        &["filesExplorer.findInFolder"],
    ),
    (
        ToggleSidebar,
        &["HideAllWindows"],
        &["workbench.action.toggleSidebarVisibility"],
    ),
    (
        FocusSidebar,
        &["ActivateProjectToolWindow"],
        &["workbench.action.focusSideBar"],
    ),
    (
        ShowFiles,
        &["ActivateProjectToolWindow"],
        &["workbench.view.explorer"],
    ),
    (ShowOutline, &["ActivateStructureToolWindow"], &[]),
    (
        ToggleProblems,
        &["ActivateProblemsViewToolWindow"],
        &["workbench.actions.view.problems"],
    ),
    (OpenInBrowser, &["OpenInBrowser"], &[]),
    (
        IncreaseFontSize,
        &["EditorIncreaseFontSizeGlobal", "EditorIncreaseFontSize"],
        &["editor.action.fontZoomIn"],
    ),
    (
        DecreaseFontSize,
        &["EditorDecreaseFontSizeGlobal", "EditorDecreaseFontSize"],
        &["editor.action.fontZoomOut"],
    ),
    (
        ResetFontSize,
        &["EditorResetFontSize"],
        &["editor.action.fontZoomReset"],
    ),
    (ZoomIn, &["ZoomInIdeAction"], &["workbench.action.zoomIn"]),
    (
        ZoomOut,
        &["ZoomOutIdeAction"],
        &["workbench.action.zoomOut"],
    ),
    (
        ResetZoom,
        &["ResetIdeScaleAction"],
        &["workbench.action.zoomReset"],
    ),
    (
        ToggleFullScreen,
        &["ToggleFullScreen"],
        &["workbench.action.toggleFullScreen"],
    ),
    (ToggleVimMode, &["VimPluginToggle"], &[]),
    (
        ToggleWordWrap,
        &["EditorToggleUseSoftWraps"],
        &["editor.action.toggleWordWrap"],
    ),
    (ToggleLineNumbers, &["EditorToggleShowLineNumbers"], &[]),
    (ToggleWhitespace, &["EditorToggleShowWhitespaces"], &[]),
    (TogglePreview, &[], &["markdown.showPreview"]),
    (ToggleReadOnly, &["ToggleReadOnlyAttribute"], &[]),
    (ShowCommit, &["CheckinProject"], &["workbench.view.scm"]),
    (GitFocusChanges, &["ActivateCommitToolWindow"], &[]),
    (ChangesShowDiff, &["Compare.SameVersion", "ShowDiff"], &[]),
    (ChangesOpenSource, &["EditSource"], &[]),
    (DiffOpenSource, &["EditSource"], &["git.openFile"]),
    (ChangesRollback, &["ChangesView.Revert"], &[]),
    (GitShowLog, &["ActivateVersionControlToolWindow"], &[]),
    (GitGoToRevision, &["Vcs.Log.GoToRef"], &[]),
    (GitRewordCommit, &["Git.Reword.Commit"], &[]),
    (GitGoToChildCommit, &["Vcs.Log.GoToChild"], &[]),
    (GitGoToParentCommit, &["Vcs.Log.GoToParent"], &[]),
    (GitRefreshLog, &["Vcs.Log.Refresh"], &["git.refresh"]),
    (GitSwitchBranch, &["Git.Branches"], &[]),
    (GitFetch, &["Git.Fetch"], &[]),
    (GitPull, &["Vcs.UpdateProject"], &[]),
    (GitPullFrom, &["Git.Pull"], &["git.pullFrom"]),
    (GitPush, &["Vcs.Push"], &[]),
    (GitPushTo, &[], &["git.pushTo"]),
    (GitStash, &["Git.Stash"], &[]),
    (GitFileHistory, &["Vcs.ShowTabbedFileHistory"], &[]),
    (GitSelectionHistory, &["Vcs.ShowHistoryForBlock"], &[]),
    (GitBlame, &["Annotate"], &[]),
    (
        GitRevertChange,
        &["Vcs.RollbackChangedLines"],
        &["git.revertSelectedRanges"],
    ),
    (
        ToggleTerminal,
        &["ActivateTerminalToolWindow"],
        &["workbench.action.terminal.toggleTerminal"],
    ),
    (
        ToggleTerminalPanel,
        &["HideActiveWindow"],
        &["workbench.action.togglePanel"],
    ),
    (
        ToggleOtherTerminalPanel,
        &[],
        &["workbench.action.toggleAuxiliaryBar"],
    ),
    (
        RunConfiguration,
        &["Run", "RunClass"],
        &["workbench.action.debug.run"],
    ),
    (
        StopConfiguration,
        &["Stop"],
        &["workbench.action.debug.stop"],
    ),
    (EditRunConfigurations, &["editRunConfigurations"], &[]),
    (
        StartDebugging,
        &["Debug", "DebugClass", "Resume"],
        &[
            "workbench.action.debug.start",
            "workbench.action.debug.continue",
        ],
    ),
    (
        RestartDebugging,
        &["Rerun"],
        &["workbench.action.debug.restart"],
    ),
    (
        PauseDebugging,
        &["Pause"],
        &["workbench.action.debug.pause"],
    ),
    (
        StepOver,
        &["StepOver"],
        &["workbench.action.debug.stepOver"],
    ),
    (
        StepInto,
        &["StepInto"],
        &["workbench.action.debug.stepInto"],
    ),
    (StepOut, &["StepOut"], &["workbench.action.debug.stepOut"]),
    (
        ToggleBreakpoint,
        &["ToggleLineBreakpoint"],
        &["editor.debug.action.toggleBreakpoint"],
    ),
    (
        ShowDebugPanel,
        &["ActivateDebugToolWindow"],
        &["workbench.view.debug"],
    ),
    (RunCurrentFile, &[], &["python.execInTerminal"]),
    (SelectPythonInterpreter, &[], &["python.setInterpreter"]),
    (
        NewTerminal,
        &["Terminal.NewTab"],
        &["workbench.action.terminal.new"],
    ),
    (
        ClearTerminal,
        &["Terminal.ClearBuffer"],
        &["workbench.action.terminal.clear"],
    ),
    (
        TerminalCopy,
        &["Terminal.CopySelectedText"],
        &[
            "workbench.action.terminal.copySelection",
            "workbench.action.terminal.copyAndClearSelection",
        ],
    ),
    (TerminalPaste, &[], &["workbench.action.terminal.paste"]),
    (
        FindInTerminal,
        &["Find"],
        &["workbench.action.terminal.focusFind"],
    ),
    (
        MaximizeTerminal,
        &["MaximizeToolWindow"],
        &["workbench.action.toggleMaximizedPanel"],
    ),
    (
        MoveTerminalToEditor,
        &[],
        &["workbench.action.terminal.moveToEditor"],
    ),
    (
        MoveTerminalToPanel,
        &[],
        &["workbench.action.terminal.moveToTerminalPanel"],
    ),
    (
        ScrollTerminalTop,
        &[],
        &["workbench.action.terminal.scrollToTop"],
    ),
    (
        ScrollTerminalBottom,
        &[],
        &["workbench.action.terminal.scrollToBottom"],
    ),
    (
        CloseTerminal,
        &["CloseContent"],
        &["workbench.action.terminal.kill"],
    ),
    (
        NextTerminal,
        &["NextTab"],
        &["workbench.action.terminal.focusNext"],
    ),
    (
        PreviousTerminal,
        &["PreviousTab"],
        &["workbench.action.terminal.focusPrevious"],
    ),
    (
        FocusTerminal1,
        &[],
        &["workbench.action.terminal.focusAtIndex1"],
    ),
    (
        FocusTerminal2,
        &[],
        &["workbench.action.terminal.focusAtIndex2"],
    ),
    (
        FocusTerminal3,
        &[],
        &["workbench.action.terminal.focusAtIndex3"],
    ),
    (
        FocusTerminal4,
        &[],
        &["workbench.action.terminal.focusAtIndex4"],
    ),
    (
        FocusTerminal5,
        &[],
        &["workbench.action.terminal.focusAtIndex5"],
    ),
    (
        FocusTerminal6,
        &[],
        &["workbench.action.terminal.focusAtIndex6"],
    ),
    (
        FocusTerminal7,
        &[],
        &["workbench.action.terminal.focusAtIndex7"],
    ),
    (
        FocusTerminal8,
        &[],
        &["workbench.action.terminal.focusAtIndex8"],
    ),
    (
        FocusTerminal9,
        &[],
        &["workbench.action.terminal.focusAtIndex9"],
    ),
    (
        PreviousCommand,
        &[],
        &["workbench.action.terminal.scrollToPreviousCommand"],
    ),
    (
        NextCommand,
        &[],
        &["workbench.action.terminal.scrollToNextCommand"],
    ),
    (
        NextError,
        &["GotoNextError"],
        &["editor.action.marker.nextInFiles"],
    ),
    (
        PreviousError,
        &["GotoPreviousError"],
        &["editor.action.marker.prevInFiles"],
    ),
    (
        SendToTerminal,
        &["Terminal.RunSelection"],
        &["workbench.action.terminal.runSelectedText"],
    ),
    (
        NextDifference,
        &["NextDiff"],
        &[
            "workbench.action.compareEditor.nextChange",
            "editor.action.dirtydiff.next",
        ],
    ),
    (
        PreviousDifference,
        &["PreviousDiff"],
        &[
            "workbench.action.compareEditor.previousChange",
            "editor.action.dirtydiff.previous",
        ],
    ),
    (NextDiffFile, &["NextDiffFile", "Diff.NextChange"], &[]),
    (PreviousDiffFile, &["PreviousDiffFile"], &[]),
    (ToggleDiffLayout, &["Diff.ToggleDiffAligningMode"], &[]),
    // LSP
    (LspRename, &["RenameElement"], &["editor.action.rename"]),
    (LspHover, &["QuickJavaDoc"], &["editor.action.showHover"]),
    (
        LspComplete,
        &["CodeCompletion"],
        &["editor.action.triggerSuggest"],
    ),
    (
        LspCodeActions,
        &["ShowIntentionActions"],
        &["editor.action.codeAction", "editor.action.refactor"],
    ),
    (
        LspNextProblem,
        &["GotoNextError"],
        &[
            "editor.action.marker.next",
            "editor.action.marker.nextInFiles",
        ],
    ),
    (
        LspPreviousProblem,
        &["GotoPreviousError"],
        &[
            "editor.action.marker.prev",
            "editor.action.marker.prevInFiles",
        ],
    ),
    // 分屏与窗格
    (
        SplitRight,
        &["SplitVertically"],
        &[
            "workbench.action.splitEditor",
            "workbench.action.splitEditorRight",
        ],
    ),
    (
        SplitDown,
        &["SplitHorizontally"],
        &[
            "workbench.action.splitEditorOrthogonal",
            "workbench.action.splitEditorDown",
        ],
    ),
    (
        Unsplit,
        &["Unsplit", "UnsplitAll"],
        &[
            "workbench.action.editorLayoutSingle",
            "workbench.action.joinAllGroups",
        ],
    ),
    (
        NextPane,
        &["NextSplitter"],
        &["workbench.action.focusRightGroup"],
    ),
    (
        PreviousPane,
        &["PrevSplitter"],
        &["workbench.action.focusLeftGroup"],
    ),
    (
        MoveToSplitRight,
        &["MoveTabRight"],
        &["workbench.action.moveEditorToRightGroup"],
    ),
    (
        MoveToSplitDown,
        &["MoveTabDown"],
        &["workbench.action.moveEditorToBelowGroup"],
    ),
    // 常用编辑与视图
    (
        InsertLineBelow,
        &["EditorStartNewLine"],
        &["editor.action.insertLineAfter"],
    ),
    (
        InsertLineAbove,
        &["EditorStartNewLineBefore"],
        &["editor.action.insertLineBefore"],
    ),
    (
        InsertSnippet,
        &["InsertLiveTemplate"],
        &["editor.action.insertSnippet"],
    ),
    (
        TransformToUppercase,
        &[],
        &["editor.action.transformToUppercase"],
    ),
    (
        TransformToLowercase,
        &[],
        &["editor.action.transformToLowercase"],
    ),
    (
        TransformToTitlecase,
        &[],
        &["editor.action.transformToTitlecase"],
    ),
    (
        SortLinesAscending,
        &["EditorSortLines"],
        &["editor.action.sortLinesAscending"],
    ),
    (
        SortLinesDescending,
        &[],
        &["editor.action.sortLinesDescending"],
    ),
    (QuickOpen, &["SearchEverywhere"], &[]),
    (ChangeEndOfLine, &[], &["workbench.action.editor.changeEOL"]),
    (ToggleMinimap, &[], &["editor.action.toggleMinimap"]),
    (
        ToggleStatusBar,
        &[],
        &["workbench.action.toggleStatusbarVisibility"],
    ),
    (
        ToggleStickyScroll,
        &[],
        &["editor.action.toggleStickyScroll"],
    ),
    (
        ToggleWhitespace,
        &[],
        &["editor.action.toggleRenderWhitespace"],
    ),
    (ShowOutline, &[], &["outline.focus"]),
    (ShowPreviewSplit, &[], &["markdown.showPreviewToSide"]),
    // 终端与 Git
    (TerminalPaste, &["Terminal.Paste"], &[]),
    (SplitTerminal, &[], &["workbench.action.terminal.split"]),
    (
        NextTerminalPane,
        &[],
        &["workbench.action.terminal.focusNextPane"],
    ),
    (
        PreviousTerminalPane,
        &[],
        &["workbench.action.terminal.focusPreviousPane"],
    ),
    (
        NewEditorTerminal,
        &[],
        &["workbench.action.createTerminalEditor"],
    ),
    (RenameTerminal, &[], &["workbench.action.terminal.rename"]),
    (GitStageAll, &[], &["git.stageAll"]),
    (GitUnstageAll, &[], &["git.unstageAll"]),
    (GitStageFile, &[], &["git.stage"]),
    (GitClone, &[], &["git.clone"]),
    (GitInit, &[], &["git.init"]),
    (GitSync, &[], &["git.sync"]),
    (GitNewBranch, &[], &["git.branch"]),
    (GitMergeBranch, &["Git.Merge"], &["git.merge"]),
    (GitSwitchBranch, &[], &["git.checkout"]),
    (GitFetch, &[], &["git.fetch"]),
    (GitPull, &[], &["git.pull"]),
    (GitPush, &[], &["git.push"]),
    (GitStash, &[], &["git.stash"]),
];

/// 返回 IDEA 中 action id 为 `id` 的操作对应的全部命令（同一个 id 对应多个命令时一并返回）。
pub(super) fn from_idea(id: &str) -> Vec<Action> {
    let mut out = Vec::new();
    for &(action, idea, _) in IDS {
        if idea.contains(&id) && !out.contains(&action) {
            out.push(action);
        }
    }
    out
}

/// 返回 VS Code 中命令 id 为 `id` 的操作对应的全部命令（同一个 id 对应多个命令时一并返回）。
pub(super) fn from_vscode(id: &str) -> Vec<Action> {
    let mut out = Vec::new();
    for &(action, _, code) in IDS {
        if code.contains(&id) && !out.contains(&action) {
            out.push(action);
        }
    }
    out
}
