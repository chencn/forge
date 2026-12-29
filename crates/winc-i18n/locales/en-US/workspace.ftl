## Common

workspace-open-folder-first = Open a folder first
workspace-no-open-file = No file is open
workspace-file-outside-folders = The current file isn’t in the open folders
workspace-list-separator = { ", " }
workspace-quoted-name = “{ $name }”

## File tree and sidebar

workspace-tree-expand-limit = Too many folders. Only the first { $count } were expanded.
workspace-tree-folder-hidden = This folder isn’t shown in the file tree
workspace-tree-invalid-name = Invalid name
workspace-tree-name-taken = An item with this name already exists
workspace-tree-cannot-rename = This item can’t be renamed
workspace-tree-cannot-move = This item can’t be moved
workspace-tree-move-into-itself = Can’t move an item into itself
workspace-tree-move-across-disks = The destination is on a different disk or file system. Copy the item there, then delete the original.
workspace-tree-name-taken-in = “{ $folder }” already contains an item with this name
workspace-tree-target-outside = The destination isn’t in the current folder
workspace-tree-copy-into-itself = Can’t copy an item into itself
workspace-tree-cannot-copy = This item can’t be copied
workspace-tree-tool-new-file = New file
workspace-tree-tool-new-folder = New folder
workspace-tree-tool-refresh = Refresh
workspace-reloaded-from-disk = Reloaded from disk
workspace-tree-tool-collapse-all = Collapse all folders
workspace-tree-tool-locate = Reveal active file
workspace-sidebar-files = Files
workspace-sidebar-search = Search
workspace-outline-title = Outline
workspace-outline-show = Show Outline
workspace-open-editors = Open Editors
workspace-aux-move-bottom = Move to Terminal
workspace-aux-move-right = Move to Right Panel
workspace-aux-show-bottom = Show Terminal
workspace-aux-hide-bottom = Hide Terminal
workspace-aux-show-right = Show Right Panel
workspace-aux-hide-right = Hide Right Panel
workspace-outline-move-sidebar = Return Below File Tree
workspace-outline-tool-expand-all = Expand All
workspace-outline-tool-collapse-all = Collapse All
workspace-outline-off = The outline is turned off in Settings
workspace-outline-no-file = Open a file to see its outline
workspace-outline-unsupported = The current tab has no outline
workspace-outline-too-large = The file is too large to show an outline
workspace-outline-reading = Reading the table of contents…
workspace-outline-no-bookmarks = This PDF has no bookmarks
workspace-outline-no-contents = This book has no table of contents
workspace-outline-no-symbols = No symbols found in this file
workspace-sidebar-commit = Commit
workspace-sidebar-no-folder = No Folder Open
workspace-tree-open-hint-key = { $key } to open a file or folder
workspace-tree-open-hint = Open a file or folder
workspace-tree-open-folder-hint-key = { $key } to open a folder
workspace-tree-open-folder-hint = Open a folder
workspace-tree-empty = This folder is empty
workspace-tree-empty-hint = Double-click here to create a file
workspace-tree-filter-placeholder = Filter by name
workspace-tree-filter = Filter the tree by name
workspace-tree-filter-capped = Too many matches; opened the folders of the first { $count }
workspace-tree-visual = Visual selection
workspace-tree-no-match = No matching files
workspace-tree-no-match-hint = Ignored files are searched only in expanded folders
workspace-tree-rename-placeholder = New name
workspace-tree-create-placeholder = Name (use / to create subfolders)
workspace-tree-copy-failed = Couldn’t copy “{ $name }”: { $error }
workspace-tree-copying-file = Copying “{ $name }”… { $done } of { $total }
workspace-tree-copying-folder = Copying “{ $name }”… { $done } copied
workspace-tree-copy-canceled = Copy canceled
workspace-download-done-one = Downloaded “{ $name }”
workspace-download-done-many = Downloaded { $count } items
workspace-download-failed = Couldn’t download “{ $name }”: { $error }
workspace-download-skipped = { $downloaded }, skipping { $count ->
        [one] { $count } item
       *[other] { $count } items
    } that can’t be downloaded: { $paths }
workspace-download-failed-skipped = { $failed }. Skipped before the error: { $paths }
workspace-download-skipped-item = { $name } ({ $reason })
workspace-download-skipped-more = { $paths } and { $rest } more
workspace-download-file = Downloading “{ $name }”… { $done } of { $total }
workspace-download-folder = Downloading “{ $name }”… { $done } downloaded
workspace-download-canceled = Download canceled
workspace-tree-move-confirm-one = Move “{ $name }” to “{ $folder }”?
workspace-tree-move-confirm-many = { $count ->
        [one] Move { $count } item to “{ $folder }”?
       *[other] Move { $count } items to “{ $folder }”?
    }
workspace-tree-move = Move
workspace-tree-dont-ask = Don’t ask again
workspace-tree-move-failed = Couldn’t move “{ $name }”: { $error }
workspace-tree-drag-items = { $count ->
        [one] { $count } item
       *[other] { $count } items
    }
workspace-tree-drag-copy = Copy { $name }

## Open folder

workspace-open-folder-where = Where do you want to open “{ $name }”?
workspace-open-folder-where-detail = Opening it in this window closes “{ $current }” and its tabs and terminals.
workspace-open-folder-this-window = This Window
workspace-open-folder-new-window = New Window
workspace-open-folder-attach = Add to This Project

## Start page

workspace-start-settings = Settings
workspace-start-new-file = New File
workspace-start-open = Open File or Folder
workspace-start-open-file = Open File
workspace-start-open-folder = Open Folder
workspace-start-clone = Clone Repository
workspace-start-version = Version { $version }
workspace-start-module-remote = SSH Remote
workspace-start-theme = Theme
workspace-start-setup-intro = Your personal workspace starts here.
workspace-start-setup-done = Done
workspace-start-setup-next = Continue
workspace-start-setup-back = Back
workspace-start-keymap-title = Shortcuts
workspace-start-keymap-intro = Choose a keymap, or import your shortcuts from another editor
workspace-start-keymap-import = Import from an editor on this computer
workspace-start-keymap-default = Default
workspace-start-section-start = Start
workspace-start-section-recent = Recent

## Global search

workspace-search-placeholder = Search
workspace-search-replace-placeholder = Replace
workspace-search-include = Include
workspace-search-include-example = e.g. src, *.rs
workspace-search-exclude = Exclude
workspace-search-include-ignored = Search Ignored Files (excluded by .gitignore and similar rules)
workspace-search-open-only = Search Only in Open Files
workspace-search-mask-apply = Apply file mask
workspace-search-mask-pause = Pause file mask
workspace-search-exclude-example = e.g. *.min.js, docs
workspace-search-searching = Searching…
workspace-search-searching-scanned = { $files ->
        [one] { $files } file
       *[other] { $files } files
    } searched, searching…
workspace-search-stopped = Search stopped before finding a match
workspace-search-scope-project = In Project
workspace-search-scope-directory = Directory
workspace-search-scope-file = Current File
workspace-search-scope-open = Open Files
workspace-search-dock-bottom = Show in Terminal
workspace-search-dock-right = Show in Right Panel
workspace-search-dock-tab = Search
workspace-search-empty = Type to find in files
workspace-search-no-folder = Open a folder to search all of its files
workspace-search-hint-select = Select
workspace-search-hint-open = Open
workspace-search-summary = { $total ->
        [one] { $total }{ $more } result
       *[other] { $total }{ $more } results
    } in { $files ->
        [one] { $files } file
       *[other] { $files } files
    }
workspace-search-summary-searching = { $total ->
        [one] { $total }{ $more } result
       *[other] { $total }{ $more } results
    } in { $files ->
        [one] { $files } file
       *[other] { $files } files
    }, searching…
workspace-search-no-results = No results found
workspace-search-no-results-hint = Try different keywords, or adjust the match options and filters
workspace-search-no-results-hint-ignored = Try other keywords or match options. Ignored files aren’t searched; turn them on next to Exclude.
workspace-search-no-results-hint-open = Try other keywords or match options. Only open files are searched; turn this off next to Include.
workspace-search-no-results-hint-no-folder = Try other keywords or match options. Without a folder, only open files are searched.
workspace-search-remote-failed = The search on the remote host didn’t finish
workspace-search-remote-failed-hint = The results are incomplete; search again
workspace-search-not-utf8 = Not UTF-8 encoded; can’t replace
workspace-search-tool-refresh = Search again
workspace-search-tool-stop = Stop searching
workspace-search-tool-clear = Clear search results
workspace-search-tool-open-in-editor = Open results in editor
workspace-search-tool-copy-all = Copy all matching lines
workspace-search-editor-title = Search: { $query }
workspace-search-tool-open-dialog = Open in a dialog
workspace-search-tool-expand-all = Expand all
workspace-search-tool-collapse-all = Collapse all
workspace-search-hide-filters = Hide filters
workspace-search-filter-files = Filter files
workspace-search-row-replace-all = Replace all
workspace-search-row-replace = Replace
workspace-search-row-dismiss = Remove from results
workspace-search-regex-error = Invalid regular expression: { $error }
workspace-search-include-error = Invalid include pattern: { $error }
workspace-search-exclude-error = Invalid exclude pattern: { $error }
workspace-search-line-copied = Line copied

## Global replace

workspace-replace-all-busy = The previous Replace All hasn’t finished; try again later
workspace-replace-all-searching = The search hasn’t finished; try Replace All again later
workspace-replace-all-too-many = More than { $max } results; narrow the search before replacing all
workspace-replace-all-remote-failed = The search on the remote host didn’t finish, so the results are incomplete; can’t replace all
workspace-replace-all-nothing = No results to replace
workspace-replace-all-confirm-delete = Delete { $total ->
        [one] { $total } match
       *[other] { $total } matches
    } in { $files ->
        [one] { $files } file
       *[other] { $files } files
    }?
workspace-replace-all-confirm = Replace { $total ->
        [one] { $total } match
       *[other] { $total } matches
    } in { $files ->
        [one] { $files } file
       *[other] { $files } files
    } with “{ $replacement }”?
workspace-replace-all-button = Replace
workspace-replace-all-warning = Files that aren’t open will be modified directly. This can’t be undone.
workspace-replace-all-changed = The search results have changed; run Replace All again
workspace-replace-all-done = Replaced { $count ->
        [one] { $count } occurrence
       *[other] { $count } occurrences
    } in { $files ->
        [one] { $files } file
       *[other] { $files } files
    }
workspace-replace-all-unsaved = , { $opened } of them open and not yet saved
workspace-replace-all-stale = { $stale ->
        [one] ; { $stale } changed after the search and wasn’t replaced
       *[other] ; { $stale } changed after the search and weren’t replaced
    }
workspace-replace-all-failed = { $count ->
        [one] ; { $count } file wasn’t replaced ({ $error })
       *[other] ; { $count } files weren’t replaced ({ $error })
    }
workspace-replace-stale = The file changed after the search and this no longer matches; search again
workspace-replace-failed = Couldn’t replace: { $error }
workspace-replace-failed-file = { $name }: { $error }

## Find bar and prompt bar

workspace-find-regex-invalid = Invalid regex
workspace-find-searching = Searching…
workspace-find-no-results = No results
workspace-find-count = { $count ->
        [one] { $count }{ $more } match
       *[other] { $count }{ $more } matches
    }
workspace-find-placeholder = Find
workspace-find-replace-placeholder = Replace
workspace-find-toggle-replace = Toggle replace
workspace-find-history = Search history (↑↓)
workspace-find-history-empty = No search history
workspace-find-history-clear = Clear search history
workspace-find-match-case = Match case
workspace-find-whole-word = Match whole word
workspace-find-use-regex = Use regular expression
workspace-find-previous = Previous match
workspace-find-next = Next match
workspace-find-filter-lines = Show only matching lines
workspace-find-close = Close
workspace-find-replace = Replace
workspace-find-replace-all = Replace all
workspace-goto-title = Go to Line
workspace-goto-placeholder = line:column
workspace-goto-total = { $count ->
        [one] { $count } line
       *[other] { $count } lines
    }
workspace-stash-title = Stash Changes
workspace-stash-placeholder = Message (optional)
workspace-stash-hint = Includes untracked files · { common-key-enter } Stash
workspace-picker-remote-hosts-placeholder = Select a host, or type user@host or host:folder
workspace-picker-remote-folders-placeholder = Type to filter folders, / to enter; paths work too
workspace-picker-remote-connected = Connected
workspace-picker-remote-connect = Connect to { $host }
workspace-picker-remote-open-here = Open This Folder
workspace-picker-remote-hint-open = { common-key-enter } Open
workspace-picker-remote-add-here = Add This Folder
workspace-picker-remote-hint-add = { common-key-enter } Add
workspace-picker-remote-hint-enter = { $platform ->
    [macos] ⇥ Enter Folder · ⌘↩ Open
   *[other] Tab Enter Folder · Ctrl+Enter Open
}
workspace-picker-remote-hint-enter-add = { $platform ->
    [macos] ⇥ Enter Folder · ⌘↩ Add
   *[other] Tab Enter Folder · Ctrl+Enter Add
}
workspace-picker-remote-select-here = Select This Folder
workspace-picker-remote-hint-select = { common-key-enter } Select
workspace-picker-remote-hint-enter-select = { $platform ->
    [macos] ⇥ Enter Folder · ⌘↩ Select
   *[other] Tab Enter Folder · Ctrl+Enter Select
}
workspace-picker-remote-hint-edit = { $platform ->
    [macos] ↩ Connect · ⇥ Edit
   *[other] Enter Connect · Tab Edit
}
workspace-picker-remote-config = Edit SSH Config File…
workspace-picker-remote-local = Open Local Folder…
workspace-remote-config-failed = Couldn’t create the SSH config file: { $error }
workspace-picker-remote-loading = Loading…
workspace-picker-remote-failed = Couldn’t read: { $error }
workspace-picker-remote-no-folders = No matching folders
workspace-picker-remote-no-hosts = No hosts yet: type user@host to connect, or add hosts to ~/.ssh/config
workspace-picker-remote-invalid-host = No matching hosts, and the text isn’t a valid host name
workspace-remote-dialog-title = Connect to SSH Host
workspace-remote-dialog-host = Host
workspace-remote-dialog-host-placeholder = user@host
workspace-remote-dialog-port = Port
workspace-remote-dialog-key = Key File
workspace-remote-dialog-key-placeholder = Optional; otherwise ssh config, agent or password
workspace-remote-dialog-key-choose = Choose Key File
workspace-remote-dialog-missing-key = Key file not found
workspace-remote-dialog-connect = Connect
workspace-remote-dialog-connecting = Connecting…
workspace-remote-dialog-preparing = Preparing Server…
workspace-remote-dialog-installing = Installing Server…
workspace-remote-dialog-starting = Starting Server…
workspace-remote-dialog-invalid-host = Invalid host name
workspace-remote-dialog-invalid-port = Invalid port
workspace-picker-remote-new = New Host…
workspace-picker-remote-no-docker = The docker command was not found
workspace-remote-menu = Connect to SSH Host…
workspace-remote-submenu = Connect to SSH Host
workspace-remote-other = Other Host…
workspace-remote-disconnect = Disconnect from SSH Host
workspace-start-remote = Connect to SSH Host
workspace-remote-status-connected = SSH: { $host }
workspace-remote-status-lost = SSH: { $host } (disconnected)
workspace-remote-status-stalled = SSH: { $host } (not responding)
workspace-remote-wsl-connected = WSL: { $distro }
workspace-remote-wsl-lost = WSL: { $distro } (disconnected)
workspace-remote-wsl-stalled = WSL: { $distro } (not responding)
workspace-port-forward = Forward a Port…
workspace-port-open = Open in Browser
workspace-port-copy = Copy Local Address
workspace-port-stop = Stop Forwarding
workspace-port-retry = Forward Again
workspace-port-forget = Don’t Remember
workspace-port-entry-manual = { $remote } → { $local } (Manual)
workspace-port-entry-link = { $remote } → { $local } (Terminal Link)
workspace-port-entry-failed = { $remote } (Not Forwarded)
workspace-port-dialog-title = Forward a Port
workspace-port-dialog-host = Host
workspace-port-dialog-remote = Remote Port
workspace-port-dialog-remote-placeholder = 5432 or db.internal:5432
workspace-port-dialog-local = Local Port
workspace-port-dialog-local-placeholder = Optional, the remote port when it is free
workspace-port-dialog-forward = Forward
workspace-port-dialog-invalid-remote = Invalid port or host
workspace-port-dialog-invalid-local = Invalid port
workspace-port-local-busy = local port { $local } is in use
workspace-port-forwarded = Forwarded { $remote } on { $host } to { $local }
workspace-port-stopped = Stopped forwarding { $remote }
workspace-port-forgotten = { $remote } is no longer remembered for { $host }
workspace-remote-connecting = Connecting to { $host }…
workspace-remote-preparing = Preparing the server for { $host }…
workspace-remote-installing = Installing the server program on { $host }…
workspace-remote-starting = Starting the server program on { $host }…
workspace-remote-canceled = Connection canceled
workspace-remote-failed = Couldn’t connect to { $host }: { $error }
workspace-remote-not-project = “{ $name }” isn’t a folder or project file
workspace-remote-no-server = the installation is missing the remote server program; reinstall Forge
workspace-remote-server-offline = Cannot get the remote server program: { $reason }. On a computer with internet access, download { $url }, rename it to { $name } and put it in { $dir }, then connect again.
workspace-remote-unsupported-system = the host’s system ({ $system }) is not supported
workspace-remote-install-timed-out = installing the server program timed out
workspace-remote-download-failed = Couldn’t download the server: { $error }
workspace-remote-disabled = Couldn’t open: the SSH Remote module is turned off
workspace-remote-lost = The connection to { $host } was lost
workspace-remote-error-lost = the connection to the remote host was lost
workspace-remote-error-not-connected = not connected to the remote host
workspace-remote-reconnecting = The connection to { $host } was lost. Reconnecting…
workspace-notice-reconnect = Reconnect
workspace-notice-cancel = Cancel
workspace-notice-release-notes = View Release Notes
workspace-release-notes-title = Release Notes
workspace-release-notes-missing = There are no release notes for { $version } yet. Earlier releases are shown below.
workspace-release-notes-updated = Forge was updated to { $version }
workspace-rename-branch-title = Rename Branch
workspace-rename-branch-placeholder = Branch name
workspace-rename-branch-hint = { common-key-enter } Rename
workspace-tag-title = New Tag
workspace-tag-placeholder = Tag name
workspace-tag-hint = From { $commit } · { common-key-enter } Create

## Quick open

workspace-picker-languages = { $count ->
        [one] { $count } language
       *[other] { $count } languages
    }
workspace-picker-wsl = { $count ->
        [one] { $count } distribution
       *[other] { $count } distributions
    }
workspace-picker-notices = { $count ->
        [one] { $count } notice
       *[other] { $count } notices
    }
workspace-picker-commands = { $count ->
        [one] { $count } command
       *[other] { $count } commands
    }
workspace-picker-symbols = { $count ->
        [one] { $count } symbol
       *[other] { $count } symbols
    }
workspace-picker-files-matched = { $total ->
        [one] { $matched } / { $total } file
       *[other] { $matched } / { $total } files
    }
workspace-picker-files = { $count ->
        [one] { $count } file
       *[other] { $count } files
    }
workspace-picker-files-incomplete = { $files }, index incomplete
workspace-picker-placeholder = Search files by name…
workspace-picker-recent-files = { $count ->
        [one] { $count } recent file
       *[other] { $count } recent files
    }
workspace-picker-recent-files-placeholder = Filter recent files…
workspace-picker-no-folder = Enter a full path to open a file, or > for commands
workspace-picker-watch-disabled = Directory watching is disabled for this host. Enter a full path, or > for commands
workspace-picker-indexing = Indexing files…
workspace-restoring-tabs = Restoring tabs…
workspace-picker-goto-line-column = Go to line { $line }, column { $column }
workspace-picker-goto-line = Go to line { $line }
workspace-picker-goto-last-line = Go to line { $line } from the end
workspace-picker-goto-range = Select from { $start } to { $end }
workspace-picker-goto-hint = Type a line number, optionally with a column or range
workspace-picker-place-line = line { $line }
workspace-picker-place-line-column = line { $line }, column { $column }
workspace-picker-folder-empty = No files in this folder
workspace-picker-unlisted = The remote host couldn’t list its files; reopen this panel to retry
workspace-picker-no-matching-files = No matching files. Ignored files are listed only after you open them in this window.
workspace-picker-no-recent-files = No recently opened files
workspace-picker-no-matching-recent-files = No matching recent files
workspace-picker-recently-opened = Recently opened
workspace-picker-no-matching-commands = No matching commands
workspace-picker-no-matching-languages = No matching languages
workspace-picker-no-matching-wsl = No matching WSL distributions
workspace-picker-no-notices = No notices yet
workspace-picker-no-matching-notices = No matching notices
workspace-picker-recently-used = Recently used
workspace-picker-symbols-too-large = File too large to list symbols
workspace-picker-no-symbols = No symbols found in this file
workspace-picker-no-matching-symbols = No matching symbols
workspace-picker-folders-placeholder = Search by name or path…
workspace-picker-languages-placeholder = Select a language…
workspace-project-icon-title = Change Project Icon
workspace-project-icon-choose-file = Choose Image…
workspace-picker-wsl-placeholder = Select a WSL distribution…
workspace-picker-notices-placeholder = Filter notices…
workspace-picker-folders-new-window = { $platform ->
    [macos] ⌥↩
   *[other] Alt+Enter
} Open in New Window
workspace-picker-no-recent-folders = No recently opened folders or files
workspace-picker-no-matching-folders = No matching folders or files
workspace-conflict-modified = “{ $name }” was changed by another app

## Tooltips

workspace-tip-continue-rebase = Continue rebase
workspace-tip-finish-operation = Complete { $operation }
workspace-tip-amend = Amend last commit
workspace-tip-commit-to = Commit to { $branch }
workspace-tip-commit-push-to = Commit and push { $branch }
workspace-tip-commit = Commit
workspace-tip-open-file = Open file
workspace-tip-revert-change = Revert change
workspace-tip-commit-menu = More commit options
workspace-tip-git-log = Git log
workspace-tip-git-refresh = Refresh
workspace-tip-more-actions = More actions
workspace-tip-more-buttons = More Buttons
workspace-tip-file-details = { $size } · Modified { $time }
workspace-tip-missed-notices = Missed notices
workspace-tip-notices = Recent notices
workspace-tip-show-as-tree = Show as Tree
workspace-tip-show-as-list = Show as List
workspace-tip-previous-conflict = Previous conflict
workspace-tip-next-conflict = Next conflict
workspace-tip-worktree-of = Worktree of “{ $name }” · { $path }
workspace-tip-previous-change = Previous change
workspace-tip-next-change = Next change
workspace-tip-previous-file = Previous file
workspace-tip-next-file = Next file
workspace-tip-diff-inline = Switch to inline view
workspace-tip-diff-side-by-side = Switch to side-by-side view
workspace-tip-open-diff = Open in diff view
workspace-tip-close-esc = Close (Esc)
workspace-tip-revert-to-left = Revert change (restore left side)
workspace-tip-include-change = Include this change in the commit
workspace-tip-include-line = Include this line in the commit
workspace-tip-expand-unchanged = Expand all unchanged regions
workspace-tip-collapse-unchanged = Collapse unchanged regions
workspace-tip-close-tab = Close
workspace-tip-unpin-tab = Unpin
workspace-tip-all-tabs = Show all tabs
workspace-tip-commit-changes = { $count ->
    [one] Commit · 1 change
   *[other] Commit · { $count } changes
}
workspace-tip-log-go-to = Go to { $commit } { $subject }
workspace-tip-log-target-not-loaded = The target commit hasn’t loaded yet

## Status bar

workspace-status-spaces = Spaces: { $size }
workspace-status-update = Update
workspace-status-update-restart = Restart
workspace-status-update-retry = Retry
workspace-status-update-pacman = Run sudo pacman -Syu to update Forge
workspace-status-update-scoop = Run scoop update winc to update Forge
workspace-status-not-shown = Not shown: { $features }
workspace-status-position-selected = { $position } ({ $count } selected)
workspace-status-position-lines = { $position } ({ $lines } lines, { $count } selected)
workspace-status-words =
    { $count ->
        [one] { $count } word
       *[other] { $count } words
    }
workspace-status-words-selected = { $selected } / { $count ->
        [one] { $count } word
       *[other] { $count } words
    }
workspace-status-selections = { $count ->
        [one] { $count } selection
       *[other] { $count } selections
    }
workspace-status-selections-chars = { $count ->
        [one] { $count } selection ({ $chars } selected)
       *[other] { $count } selections ({ $chars } selected)
    }
workspace-status-readonly = Read-Only
workspace-status-large-file = Large File
workspace-status-branch-running = { $task }…
workspace-status-branch-operation = { $operation } in progress
workspace-status-formatting = Formatting…
workspace-status-fixing = Fixing…
workspace-status-organizing-imports = Organizing imports…
workspace-status-vim-insert = INSERT
workspace-status-vim-visual = VISUAL
workspace-status-vim-visual-line = VISUAL LINE
workspace-status-vim-visual-block = VISUAL BLOCK
workspace-status-vim-replace = REPLACE
workspace-status-vim-recording = recording @{ $name }
workspace-status-vim-confirm = replace with { $text }? (y/n/a/q/l)
workspace-picker-vim-registers = Registers: { common-key-enter } pastes
workspace-picker-vim-marks = Marks: { common-key-enter } jumps
workspace-picker-vim-buffers = Documents: { common-key-enter } switches
workspace-picker-vim-empty = No matching items
workspace-reopen-discard = Discard Changes and Reopen
workspace-reopen-confirm = Discard changes and reopen with a different encoding?
workspace-reopen-confirm-detail = All unsaved changes will be lost.
workspace-reopen-dirty = There are unsaved changes; save or undo them before reopening
workspace-reopen-failed = Couldn’t reopen: { $error }
workspace-reopen-lossy = Some content couldn’t be decoded as { $encoding }; opened as read-only
workspace-indent-detected = Detected indentation from content: { $indent }

## Breadcrumbs

workspace-breadcrumb-read-failed = Couldn’t read: { $error }
workspace-breadcrumb-empty = Empty folder
workspace-breadcrumb-more = { $count ->
        [one] { $count } more item not shown
       *[other] { $count } more items not shown
    }
workspace-key-path-copied = Copied { $path }
workspace-key-path-none = The cursor isn’t in a JSON, YAML, or TOML key

## Compare files

workspace-compare-read-failed = Couldn’t read “{ $name }”: { $error }
workspace-compare-too-large = “{ $name }” is too large to compare
workspace-compare-binary = “{ $name }” is a binary file and can’t be compared
workspace-compare-identical = “{ $left }” and “{ $right }” are identical

## Opening and saving files

workspace-open-default-app-failed = Couldn’t open with the default app: { $error }
workspace-reveal-failed = { $action } failed: { $error }
workspace-add-folder-none = Open a folder first
workspace-add-folder-overlaps = That folder is already in the project, or contains one of its folders
workspace-folder-open-elsewhere = “{ $name }” is already open in another window
workspace-exclude-invalid = Some excluded file patterns aren’t valid: { $patterns }
workspace-add-folder-failed = Couldn’t add “{ $name }”: { $error }
workspace-add-folder-skipped = These folders are no longer available and were not restored: { $names }
workspace-project-saved = Saved project “{ $name }”
workspace-project-files = Project Files
workspace-project-unsaved = Unsaved
workspace-recent-project-tag = Project
workspace-recent-project = { $name } (Project)
workspace-project-file-opened = “{ $name }” is a project file
workspace-notice-open-project = Open Project
workspace-notice-trust-repository = Trust Repository…
workspace-title-unsaved = { $name } (Unsaved)
workspace-project-read-failed = Couldn’t open project “{ $name }”: { $error }
workspace-project-invalid = “{ $name }” isn’t a valid project file
workspace-project-write-failed = Couldn’t update project file “{ $name }”: { $error }
workspace-group-rename-title = Rename Project
workspace-group-rename-label = Name
workspace-group-rename-placeholder = Leave empty to use the original name
workspace-group-rename-button = Rename
workspace-group-count = { $name } +{ $count }
workspace-drop-folder-ask = Add “{ $name }” as a folder, or open it?
workspace-drop-folder-ask-copy = Add “{ $name }” as a folder, or copy it into “{ $folder }”?
workspace-drop-folder-ask-detail = An added folder joins the project beside the current one; opening replaces the current project.
workspace-drop-folder-add = Add
workspace-drop-folder-open = Open
workspace-drop-folder-copy = Copy
workspace-drop-folder-copy-detail = An added folder joins the project beside the current one, and nothing on disk changes.
workspace-remote-local-only = Files on a remote host can’t be opened with programs on this computer
workspace-remote-reveal-unmapped = To show remote files here, add the local folder they are mounted at to remote.localFolders in the config file
workspace-remote-terminal = Folders on a remote host open only in the built-in terminal; enable Terminal in Settings first
workspace-terminal-app-fallback = Terminal
workspace-open-app-failed = Couldn’t open “{ $app }”: { $error }
workspace-deleted-on-disk-key = “{ $name }” was deleted from disk and wasn’t auto-saved; press { $key } to recreate it
workspace-watch-limit = “{ $name }” has too many folders to watch live and updates when you return to the window; raise fs.inotify.max_user_watches
workspace-deleted-on-disk = “{ $name }” was deleted from disk and wasn’t auto-saved; save it to recreate it
workspace-save-as-dirty-elsewhere = Couldn’t save as “{ $name }”: that file has unsaved changes in another tab
workspace-save-conflict = Couldn’t save “{ $name }”: the file was changed by another app; choose which version to keep first
workspace-save-failed = Couldn’t save “{ $name }”: { $error }
workspace-save-config-utf8 = The user configuration must be UTF-8. Choose UTF-8 in “Save with Encoding”.
workspace-save-config-private = The user configuration must be saved privately. Check write permissions for its directory.
workspace-save-admin = Retry as Administrator…
workspace-save-admin-cancelled = Saving as administrator was canceled
workspace-save-admin-failed = Writing as administrator failed
workspace-save-admin-unavailable = Can’t ask for administrator rights: no authorization agent (pkexec) is available
workspace-save-admin-prompt = Forge wants to save “{ $name }” as administrator.
workspace-saved = Saved { $name }
workspace-move-saving-one = “{ $name }” is still saving and wasn’t moved to the new window
workspace-move-saving-many = { $count ->
        [one] { $count } file is still saving and wasn’t moved to the new window
       *[other] { $count } files are still saving and weren’t moved to the new window
    }
workspace-drop-to-open = Drag a file or folder into the window to open it
workspace-picker-unavailable = No file chooser is available. Install xdg-desktop-portal with a backend for your desktop, such as xdg-desktop-portal-gtk, or drag files into the window to open them
workspace-picker-failed = Couldn’t open the file chooser: { $error }
workspace-open-folder-failed = Couldn’t open folder “{ $name }”: { $error }
workspace-open-folder-unreadable = Couldn’t read the contents of “{ $name }”
workspace-recent-missing = Couldn’t find “{ $path }”; removed it from the recent list
workspace-folder-missing = Couldn’t find “{ $path }”
workspace-jump-list-recent = Recent Folders
workspace-jump-list-recent-files = Recent Files
workspace-reloaded = Reloaded { $names }
workspace-disk-conflicts = { $names } changed on disk and conflict with unsaved changes; switch to each tab to choose which version to keep

## Closing

workspace-close-save-one = Do you want to save the changes you made to “{ $name }”?
workspace-close-save-detail = Your changes will be lost if you don’t save them.
workspace-close-save = Save
workspace-close-more-files = { $count ->
        [one] …and { $count } more file
       *[other] …and { $count } more files
    }
workspace-close-save-many = { $count ->
        [one] Do you want to save the changes to the following { $count } file?
       *[other] Do you want to save the changes to the following { $count } files?
    }
workspace-close-save-all = Save All
workspace-close-dont-save = Don’t Save
workspace-reopen-tab-none = No closed tabs to reopen

## Notices and window

workspace-notice-show-output = Show Output
workspace-notice-install = How to Install
workspace-notice-open-settings = Open Settings
workspace-notices-copied = Copied the notice text
workspace-notices-just-now = Just now
workspace-notices-minutes-ago = { $count ->
        [one] { $count } minute ago
       *[other] { $count } minutes ago
    }
workspace-notices-hours-ago = { $count ->
        [one] { $count } hour ago
       *[other] { $count } hours ago
    }
workspace-format-output-title = Formatter Output
workspace-font-missing-key = Couldn’t use the configured fonts { $fonts }; using the default font instead (press { $key } to open Settings)
workspace-font-missing = Couldn’t use the configured fonts { $fonts }; using the default font instead
workspace-font-missing-item = { $key } “{ $name }”
workspace-font-unusable = This font can’t be used; choose another font
workspace-stdin-title = Standard Input
workspace-stdin-read-failed = Couldn’t read standard input: { $error }
workspace-stdin-truncated = Only the first { $size } MB of standard input was read
workspace-backup-locked = This folder is open in another Forge window; unsaved changes in this window won’t be backed up automatically
workspace-backup-failed = Couldn’t back up unsaved changes: { $error }

workspace-recent-clear = Clear
workspace-recent-clear-title = Clear Recent?
workspace-recent-clear-detail = Only recent records, including recently used commands, will be removed. Files and folders on disk will stay as they are.
workspace-recent-more = More…
workspace-recent-remote = { $name } ({ $host })

workspace-picker-snippets = { $count ->
    [one] { $count } snippet
   *[other] { $count } snippets
}
workspace-picker-snippets-placeholder = Search snippets
workspace-picker-no-matching-snippets = No matching snippets

workspace-sidebar-project = Project

workspace-tip-maven = Maven
maven-skip-tests = Skip tests
maven-goal-placeholder = e.g. compile or spring-boot:run
maven-profile-placeholder = Add profile
maven-profiles = Profiles
maven-source-roots = Source roots
maven-lifecycle = Lifecycle
maven-dependencies = Dependencies
maven-no-dependencies = No dependencies
maven-run = Run
maven-invalid-goal = That goal contains characters that cannot be passed to the shell
maven-scan-failed = Could not read this Maven project:
maven-kind-main-java = java
maven-kind-main-resources = resources
maven-kind-test-java = test java
maven-kind-test-resources = test resources
maven-panel-maximize = Maximize
maven-panel-restore = Restore
maven-panel-close = Close Panel

# Top bar project picker (Forge ProjectPicker)
project-picker-open-count = Open ({ $count })
project-picker-recent = Recent projects
project-picker-none = No folders opened yet
project-picker-add-folder = Add folder…
project-picker-close-named = Close “{ $name }”
project-picker-remove-recent = Remove “{ $name }” from recent
project-picker-running = Background tasks or terminals running
project-picker-dirty = Has unsaved changes
project-picker-more = More project actions…


# 上游新增（同步合入，功能未启用前休眠）
workspace-move-untitled = { $count ->
        [one] Do you want to move the untitled document into “{ $name }”?
       *[other] Do you want to move the { $count } untitled documents into “{ $name }”?
    }
workspace-move-untitled-detail = If you don’t move them, “{ $name }” opens in a new window and they stay in this window.
workspace-move-untitled-move = Move

## Start page
workspace-picker-remote-containers-placeholder = Filter containers by name or image…
workspace-picker-remote-terminal-placeholder = Select a host, or type user@host
workspace-remote-dialog-downloading = Downloading Server ({ $percent }%)…
workspace-remote-connection-failed = SSH connection failed
workspace-remote-key-permissions = SSH ignored the key due to open permissions.
workspace-remote-publickey-failed = Public key rejected. Check username and key.
workspace-remote-auth-failed = SSH authentication failed.
workspace-remote-host-key-changed = Host key changed. Verify the host first.
workspace-remote-host-key-failed = Host key verification failed.
workspace-picker-remote-containers = Docker Containers…
workspace-picker-remote-containers-on = Containers on { $host }…
workspace-picker-remote-no-containers = No running containers
workspace-picker-remote-no-matching-containers = No matching containers
workspace-remote-container-connected = Docker: { $host }
workspace-remote-container-lost = Docker: { $host } (disconnected)
workspace-remote-container-stalled = Docker: { $host } (not responding)
workspace-remote-downloading = Downloading the server for { $host } ({ $percent }%)…
workspace-remote-download-notice = Couldn’t download remote server: { $reason }
workspace-remote-error-proxy = Unable to connect to proxy
workspace-remote-error-proxy-auth = Proxy authentication failed
workspace-remote-error-timeout = Download timed out
workspace-remote-error-network = Unable to reach download server
workspace-remote-error-certificate = TLS certificate verification failed
workspace-remote-error-not-found = Server package not found (HTTP 404)
workspace-remote-error-rate-limited = Download request rate-limited (HTTP 403/429)
workspace-remote-error-checksum = SHA-256 verification failed
workspace-remote-import-action = Import…
workspace-remote-import-choose = Select Remote Server Binary
workspace-remote-import-ok = Imported { $system } remote server. Reconnecting…
workspace-remote-import-mismatch = File doesn’t match the { $system } remote server (check version and architecture)
workspace-remote-import-read-failed = Couldn’t read file: { $error }
workspace-remote-import-write-failed = Couldn’t save to cache: { $error }
workspace-picker-no-workspace-symbols = No running language server offers workspace symbols
workspace-project-icon-images = Image Files
workspace-project-icon-change-failed = Couldn’t change the project icon: { $error }
workspace-move-already-open = The other window already has { $names } open. These tabs stayed here.
workspace-close-keep-untitled = Keep Untitled
workspace-close-keep-detail = Keep Untitled leaves the untitled documents open outside the folder.
