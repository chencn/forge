## Menu bar and Dock menu

menu-edit = Edit
menu-emoji-symbols = Emoji & Symbols
menu-settings = Settings…
menu-about = About { $name }
menu-services = Services
menu-hide = Hide { $name }
menu-hide-others = Hide Others
menu-show-all = Show All
menu-quit = Quit { $name }
menu-file = File
menu-find = Find
menu-view = View
menu-help = Help
menu-install-command = Install winc Command…
menu-release-notes = Release Notes
menu-check-updates = Check for Updates
menu-window = Window
menu-window-enter-full-screen = Enter Full Screen
menu-window-minimize = Minimize
menu-window-zoom = Zoom
menu-window-bring-all-to-front = Bring All to Front

## Status bar menus

menu-reopen-with-encoding = Reopen with Encoding
menu-save-with-encoding = Save with Encoding
menu-indent-size = Indent Size
menu-tab-size = Tab Size

## Editor and file menus

menu-table = Table
menu-image-size = Image Size
menu-image-original-size = Original Size
menu-paste-plain = Paste as Plain Text
menu-open-image = Open Image in New Tab
menu-open-with = Open With
menu-open-with-pdf = Forge PDF preview
menu-open-with-image = Forge image preview
menu-open-with-default = Choose default for { $pattern }
plugin-view-fallback = The preferred plugin is unavailable. Forge will open this file.
menu-open-with-text = Text Editor
menu-copy-image = Copy Image
menu-copy-link-text = Copy Link Text
menu-copy-link-url = Copy Link URL
menu-open-recent-in-new-window = Open “{ $name }” in New Window
menu-copied-path = Copied path
menu-copied-relative-path = Copied relative path
menu-copied-file-name = Copied file name
menu-copy-as-prompt = Copy as Prompt
menu-copied-as-prompt = Copied as prompt
menu-copied-as-prompt-skipped =
    { $count ->
        [one] Copied as prompt; skipped 1 file
       *[other] Copied as prompt; skipped { $count } files
    }
menu-copy-as-prompt-empty = No text files to copy as a prompt within the size limit
menu-copy-as-prompt-list-failed = Could not list a selected folder
menu-copy-as-prompt-too-many = Up to { $limit } files can be copied at once; select fewer files
menu-copied-reference = Copied { $reference }
menu-copy-reference-unsaved = The file hasn’t been saved and has no path

## Formatter menu

menu-tool-auto-format-desc = Uses the project’s configured tool first, then an installed one
menu-tool-auto-fix-desc = Uses only the project’s configured fix tool
menu-tool-not-installed = { $name } (Not Installed)
menu-tool-status-unknown = { $name } (Installation Status Unknown)

## Commit menu in the log

menu-log-checkout-branch = Check Out “{ $branch }”
menu-log-new-worktree-branch = Check Out “{ $branch }” in New Worktree
menu-log-cherry-pick-onto = Cherry-Pick onto “{ $branch }”
menu-log-reset-branch = Reset “{ $branch }” to This Commit
menu-log-reset-soft-desc = Keep all changes staged
menu-log-reset-mixed-desc = Keep changes in the working tree, unstaged
menu-log-reset-hard-desc = Discard all uncommitted changes

## Branch menu

menu-git-current-branch = Current Branch
menu-git-switch-to-worktree = Switch to Worktree “{ $name }”
menu-git-checkout-stale-worktree = The worktree’s folder no longer exists. Prune stale worktrees first
menu-git-finish-operation = Finish { $operation }…
menu-git-continue-operation = Continue { $operation }
menu-git-abort-operation = Abort { $operation }
menu-git-continue-desc = Resolve the conflicts in the files, then mark them as resolved
menu-git-abort-desc = Restore the state from before the operation started
menu-git-skip = Skip This Commit
menu-git-skip-desc = Discard this commit’s changes and continue with the rest
menu-git-push-ahead = { $count ->
        [one] { $count } commit → { $target }
       *[other] { $count } commits → { $target }
    }
menu-git-push-up-to-date = To { $target }, nothing to push
menu-git-push-set-upstream = Push “{ $branch }” and set it as upstream
menu-git-push-publish-to = Push “{ $branch }” to { $target }
menu-git-pull-behind = { $count ->
        [one] { $count } commit ← { $upstream }
       *[other] { $count } commits ← { $upstream }
    }
menu-git-pull-from = From { $upstream }
menu-git-pull-no-upstream = The current branch has no upstream
menu-git-fetch-desc = Download remote updates without changing local branches

## Context menu items

menu-new-file = New File…
menu-new-folder = New Folder…
menu-remove-folder = Remove from Project
menu-rename-group = Rename Project…
menu-open-group = Open Project
menu-save-project = Save Project…
menu-close-project = Close Project
menu-open-in-new-window = Open in New Window
menu-open-in-terminal = Open in Terminal
menu-run-in-terminal = Run in Terminal
menu-close-tabs-right = Close Tabs to the Right
menu-close-tabs-left = Close Tabs to the Left
menu-close-saved-tabs = Close Saved Tabs
menu-compare-selected = Compare Selected Files
menu-compare = Compare
menu-compare-with-clipboard = Compare with Clipboard
menu-compare-selection-with-clipboard = Compare Selection with Clipboard
menu-compare-with-saved = Compare with Saved Version
menu-compare-with-branch = Compare with Branch…
menu-compare-with-previous = Compare with Previous Version
menu-compare-with-tab = Compare with “{ $name }”
menu-compare-with-active-tab = Compare with Current Tab
menu-compare-with-other-tab = Compare with Other Tab
menu-download = Download…
menu-reveal-in-tree = Reveal in File Tree
menu-tree-collapse-all = Collapse All Folders
menu-tree-locate = Reveal Active File
menu-tree-filter = Filter by Name
menu-tree-sort-order = Sort Order
menu-reveal-source = Show in Source
menu-filter-no-match = No matches
menu-text-width = Text Width
menu-markdown-line-numbers = Show Line Numbers
menu-add-bookmark = Add Bookmark
menu-remove-bookmark = Remove Bookmark
menu-detect-language = Detect from File Name
menu-search-dismiss = Remove from Results
menu-terminal-clear = Clear Terminal
menu-terminal-maximize = Maximize Panel
menu-terminal-move-right = Move to New Group Right
menu-terminal-move-down = Move to New Group Below
menu-terminal-move-to-right-panel = Move to Right Panel
menu-terminal-move-to-bottom-panel = Move to Bottom
menu-terminal-close = Close Terminal
menu-terminal-copy-command = Copy Command
menu-terminal-copy-output = Copy Output
menu-terminal-rerun = Run Again

## Table menu

menu-table-insert-row-above = Insert Row Above
menu-table-insert-row-below = Insert Row Below
menu-table-insert-column-left = Insert Column Left
menu-table-insert-column-right = Insert Column Right
menu-table-align-left = Align Left
menu-table-align-center = Align Center
menu-table-align-right = Align Right

## Git menu items

menu-new-worktree = New Worktree…
menu-git = Git
menu-git-fetch = Fetch
menu-git-pull = Pull
menu-git-push = Push
menu-git-continue = Continue
menu-git-show-diff = Show Diff
menu-git-open-file = Open File
menu-git-pull-rebase = Pull with Rebase
menu-git-pull-merge = Pull with Merge
menu-git-pull-mode = { $detail } · { $mode }
menu-git-pull-mode-merge = merge
menu-git-pull-mode-rebase = rebase
menu-log-tag = Tag “{ $name }”
menu-log-branch = Branch “{ $name }”
menu-log-branches = Branches
menu-log-tags = Tags
menu-log-copy = Copy
menu-log-edit-history = Edit History
menu-log-navigate = Go To
menu-log-show-refs = Show All Refs…
menu-git-add = Add
menu-git-commit-file = Commit File…
menu-git-roll-back = Roll Back
menu-git-stash-files = Stash…
menu-git-ignore = Add to .gitignore
menu-git-exclude = Add to .git/info/exclude
menu-git-ignore-file = This File
menu-git-ignore-directory = This Folder
menu-git-ignore-extension = All Files with This Extension
menu-git-ignore-folder = Containing Folder
menu-git-roll-back-change = Roll Back This Change
menu-git-file-history = Show File History
menu-git-blame = Blame
menu-git-stash = Stash Changes…
menu-log-checkout = Check Out Commit
menu-log-new-worktree = Check Out This Commit in New Worktree
menu-log-cherry-pick = Cherry-Pick onto Current Branch
menu-log-revert = Revert Commit
menu-log-reset-soft = Soft Reset
menu-log-reset-mixed = Mixed Reset
menu-log-reset-hard = Hard Reset…
menu-log-new-branch = New Branch…
menu-log-new-tag = New Tag…
menu-log-interactive-rebase = Interactively Rebase from Here…
menu-log-reword = Edit Commit Message…
menu-log-fixup = Fixup…
menu-log-squash-into = Squash Into…
menu-log-squash-commits = Squash Commits…
menu-log-squash-count = Squash { $count } Commits…
menu-log-compare-commits = Compare These Commits
menu-log-drop-commit = Drop Commit…
menu-log-drop-count = Drop { $count } Commits…
menu-log-undo-commit = Undo Commit…
menu-log-push-up-to = Push All up to Here…
menu-log-go-to-child = Go to Child Commit
menu-log-go-to-parent = Go to Parent Commit
menu-log-copy-oid = Copy Commit Hash
menu-log-copy-short-oid = Copy Short Commit Hash
menu-log-copy-patch = Copy as Patch
menu-log-compare-with-local = Compare with Local
menu-log-copy-message = Copy Commit Message
menu-log-compare-worktree = Compare with Working Tree
menu-log-compare-revision = Compare with Revision…
menu-log-go-to = Go to Hash, Branch or Tag…
menu-log-show-in-log = Show in Log
menu-log-all-branches = All Branches
menu-log-all-dates = All Dates
menu-log-all-paths = All Paths
menu-log-other-path = Other Path…
menu-log-last-day = Last 24 Hours
menu-log-last-days = Last { $count } Days
menu-log-last-year = Last Year
menu-log-author-me = Me
menu-log-column-refs = Branches Column
menu-log-column-author = Author
menu-log-column-date = Date
menu-log-column-hash = Hash
menu-log-all-authors = All Authors
menu-commit-check = Check
menu-commit-uncheck = Uncheck
menu-git-stage = Stage
menu-git-unstage = Unstage
menu-commit-list = Show as List
menu-commit-change-list = Changelist
menu-commit-sort-path = Sort by Path
menu-commit-sort-name = Sort by Name
menu-commit-sort-status = Sort by Status
menu-commit-view = View and Sort
menu-commit-discard-all = Discard All Changes…
menu-commit-discard-checked = Discard Checked Changes…
menu-commit-check-all = Check All
menu-commit-uncheck-all = Uncheck All
menu-commit-commits = Commit
menu-commit-changes = Changes
menu-git-tags = Tags
menu-commit-tree = Show as Tree
menu-commit-staging-area = Staging Area Layout
menu-git-branches = Branches
menu-git-worktrees = Worktrees
menu-git-repositories = Repositories
menu-commit-all-repositories = Show All Repositories
menu-git-show-output = Show Git Output
menu-commit-expand-all = Expand All
menu-commit-collapse-all = Collapse All
menu-commit-undo = Undo Commit
menu-commit-and-push = Commit and Push
menu-commit-and-sync = Commit and Sync
menu-commit-amend = Amend Last Commit
menu-commit-sign-off = Sign Off (Signed-off-by)
menu-commit-checks = Commit Checks
menu-commit-reformat = Reformat Code
menu-commit-check-todo = Check TODOs
menu-commit-recent-messages = Recent Commit Messages
menu-commit-co-author = Add Co-Author
menu-commit-no-verify = Skip Hooks for This Commit
menu-set-read-only = Set Read-Only
menu-clear-read-only = Clear Read-Only
menu-set-read-only-all = Set All Read-Only
menu-clear-read-only-all = Clear Read-Only for All
menu-shortcut-change = Change Shortcut…
menu-edit-theme = Edit Theme
menu-delete-theme = Delete Theme…
menu-shortcut-add = Add Shortcut…
menu-shortcut-remove = Remove Shortcut
menu-shortcuts-reset-all = Reset All Shortcuts to Default
menu-shortcut-reset = Reset to Default

menu-hex-copy-text = Copy as Text
menu-hex-go-to = Go to Offset…

menu-clear-recent = Clear Recent…
menu-remove-from-recent = Remove from Recent
menu-recent-rename = Rename…
menu-pin-tab = Pin Tab
menu-unpin-tab = Unpin Tab
menu-recent-pin = Pin to Top
menu-recent-unpin = Unpin

menu-customize-snippet = Customize Snippet
menu-customize-snippet-project = Customize in Project
## Block handle menu

menu-md-block-copy = Copy
menu-md-block-cut = Cut
menu-md-block-paste = Paste
menu-md-block-delete = Delete
menu-md-block-move-up = Move Up
menu-md-block-move-down = Move Down
menu-md-block-insert-above = Insert Block Above
menu-md-block-insert-below = Insert Block Below
menu-md-block-paragraph = Paragraph
menu-md-block-callout = Convert to Callout
menu-md-block-callout-note = Note
menu-md-block-callout-tip = Tip
menu-md-block-callout-important = Important
menu-md-block-callout-warning = Warning
menu-md-block-callout-caution = Caution

# 上游新增（同步合入，功能未启用前休眠）
menu-copy-markdown = Copy as Markdown
menu-search-language = Search Language…
menu-log-restore-file = Restore This Version
