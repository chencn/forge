## Editor placeholders and welcome page.

editor-preview-failed = Couldn’t show the preview: { $reason }
editor-show-source = Show Source
editor-no-comment = { $language } has no comment syntax
editor-reading = Reading “{ $name }”…
editor-reading-progress = Reading “{ $name }”… { $percent }%
editor-reading-failed = Couldn’t load “{ $name }”
editor-open-in-browser = View in Browser
editor-open-anyway = Open as Text
editor-retry = Retry
editor-page-starting = Starting { $name }…
editor-page-control-play = Play
editor-page-control-pause = Pause
editor-page-control-repeat = Repeat
editor-page-play = Play Animation
editor-page-pause = Pause Animation
editor-page-previous-frame = Previous Frame
editor-page-next-frame = Next Frame
editor-page-restart = Restart
editor-page-show-log = Show Output
editor-page-gone = The plugin for this page is no longer available.
editor-welcome-open = Open File or Folder
editor-welcome-open-file = Open File
editor-welcome-open-folder = Open Folder
editor-welcome-new-file = New File
editor-welcome-go-to-file = Go to File
editor-welcome-find-in-files = Find in Files
editor-welcome-toggle-sidebar = Show or Hide Sidebar
editor-welcome-settings = Settings
editor-line-truncated = … Line too long; showing the first { $count } characters
editor-line-show-whole = Show Whole Line
editor-blame-uncommitted = Uncommitted

## Find, replace, and multiple cursors.

editor-no-other-match = No other matches
editor-no-match = No matches
editor-too-many-matches = Too many matches; selected only the first { $count }
editor-too-many-cursors = Too many cursors; kept only { $count }
editor-replace-none = No matches to replace
editor-replaced = Replaced { $count ->
        [one] { $count } occurrence
       *[other] { $count } occurrences
    }
editor-find-large-multiline = Multiline regex search isn’t supported in large files
editor-replace-all-pending = Search isn’t finished yet; try Replace All again shortly
editor-replace-all-too-many = More than 1,000,000 matches; can’t replace all
editor-replace-all-gave-up = The regular expression backtracked too much on some lines, so the results are incomplete; can’t replace all
editor-replace-too-long = The matched text is too long to replace
editor-large-no-multi-cursor = The file is too large for multi-cursor search

## Word wrap and folding.

editor-word-wrap-on-large = File too large to wrap
editor-word-wrap-on-pending = Word wrap on (large file mode)
editor-word-wrap-on-table = Column-aligned tables can’t be wrapped; turn off “Align CSV and TSV Columns” to wrap them
editor-word-wrap-on = Word wrap on
editor-word-wrap-off = Word wrap off
editor-fold-large = The file is too large to fold
editor-bracket-guides-large = The file is too large to show bracket pair guides
editor-large-whole-file = The file is too large for this operation on the whole file

## Bookmarks, symbols, definitions, and usages.

editor-bookmark-added = Bookmark added
editor-bookmark-removed = Bookmark removed
editor-bookmark-none = No bookmarks in this file
editor-bookmark-none-workspace = No bookmarks in this workspace
editor-bookmark-cleared = Cleared { $count ->
        [one] { $count } bookmark
       *[other] { $count } bookmarks
    }
editor-no-open-file = No open file
editor-symbol-function = Function
editor-symbol-method = Method
editor-symbol-type = Type
editor-symbol-module = Module
editor-symbol-variable = Variable
editor-symbol-heading = Heading
editor-symbol-section = Section
editor-definition-no-name = No name to look up at the cursor
editor-no-link = No link at the cursor
editor-usages-not-found = No other usages of “{ $name }” found
editor-header-source-not-found = No matching header or source file found
editor-related-file-not-found = No related file in this folder
editor-definition-at-caret = The cursor is already at the definition of “{ $name }”
editor-definition-not-found = No definition of “{ $name }” found
editor-implementation-not-found = No implementation of “{ $name }” found
editor-supertypes-not-found = No supertype of “{ $name }” found
editor-declaration-not-found = No declaration of “{ $name }” found
editor-type-definition-not-found = No type definition of “{ $name }” found
editor-implementation-unavailable = The language server can’t find implementations
editor-supertypes-unavailable = The language server can’t find supertypes
editor-declaration-unavailable = The language server can’t find declarations
editor-type-definition-unavailable = The language server can’t find type definitions
editor-open-folder-first = Open a folder first
editor-places-definitions-count = { $count ->
        [one] { $count } definition
       *[other] { $count } definitions
    }
editor-places-usages-count = { $count ->
        [one] { $count } usage
       *[other] { $count } usages
    }
editor-places-implementations-count = { $count ->
        [one] { $count } implementation
       *[other] { $count } implementations
    }
editor-places-supertypes-count = { $count ->
        [one] { $count } supertype
       *[other] { $count } supertypes
    }
editor-places-declarations-count = { $count ->
        [one] { $count } declaration
       *[other] { $count } declarations
    }
editor-places-type-definitions-count = { $count ->
        [one] { $count } type definition
       *[other] { $count } type definitions
    }
editor-places-bookmarks-count = { $count ->
        [one] { $count } bookmark
       *[other] { $count } bookmarks
    }
editor-places-jump-history-count = { $count ->
        [one] { $count } location
       *[other] { $count } locations
    }
editor-places-search-count = { $count ->
        [one] { $count } result
       *[other] { $count } results
    }
editor-places-no-match = No matching locations
editor-places-usages-suffix = { " " }usages
editor-places-definitions-suffix = { " " }definitions
editor-places-implementations-suffix = { " " }implementations
editor-places-supertypes-suffix = { " " }supertypes
editor-places-declarations-suffix = { " " }declarations
editor-places-type-definitions-suffix = { " " }type definitions
editor-places-definitions = Definitions
editor-places-implementations = Implementations
editor-places-supertypes = Supertypes
editor-places-declarations = Declarations
editor-places-type-definitions = Type Definitions
editor-places-usages = Usages
editor-places-bookmarks = Bookmarks
editor-places-jump-history = Jump History
editor-jump-history-none = No jump history

## Diff view.

editor-diff-identical = No Differences
editor-diff-unchanged-lines = { $count ->
        [one] { $count } unchanged line
       *[other] { $count } unchanged lines
    }
editor-diff-empty-file = Empty File

## Encodings.

editor-encoding-gb18030 = Simplified Chinese (GB18030)
editor-encoding-gbk = Simplified Chinese (GBK)
editor-encoding-big5 = Traditional Chinese (Big5)
editor-encoding-shift-jis = Japanese (Shift JIS)
editor-encoding-euc-jp = Japanese (EUC-JP)
editor-encoding-euc-kr = Korean (EUC-KR)
editor-encoding-windows-1252 = Western (Windows 1252)
editor-encoding-mac-roman = Western (Mac Roman)
editor-encoding-windows-1250 = Central European (Windows 1250)
editor-encoding-windows-1251 = Cyrillic (Windows 1251)
editor-encoding-koi8-r = Cyrillic (KOI8-R)
editor-encoding-windows-1253 = Greek (Windows 1253)
editor-encoding-windows-1254 = Turkish (Windows 1254)
editor-encoding-windows-1255 = Hebrew (Windows 1255)
editor-encoding-windows-1256 = Arabic (Windows 1256)
editor-encoding-windows-1257 = Baltic (Windows 1257)
editor-encoding-windows-1258 = Vietnamese (Windows 1258)
editor-encoding-windows-874 = Thai (Windows 874)
editor-encoding-lossy = Non-UTF-8
editor-encoding-binary = Binary
editor-encoding-unicode-escapes = Unicode Escapes (\uXXXX)
editor-encoding-unicode-escapes-short = Unicode Escapes
editor-encoding-unencodable = “{ $char }” can’t be saved in { $encoding }; use “Save with Encoding” to save as UTF-8

## Reading and writing files.

editor-file-no-path = The file has no path yet
editor-original-changed = The file on disk was changed by another program after it was opened
editor-large-identity = The file has multiple hard links or belongs to another user, and saving a large file replaces it, which would break the links or change the owner
editor-large-handed-save = Large files can’t be saved as administrator
editor-remote-path-unavailable = Could not expand $PATH on the remote host
editor-moved-while-saving = The file was moved while it was being saved
editor-large-cannot-compare = The file is too large to compare
editor-compare-no-text = This tab has no text to compare
editor-compare-clipboard-empty = The clipboard has no text
editor-compare-changed = The files changed after they were compared. The comparison was refreshed.
editor-compare-copy-edited = The file was edited after the copy. Undo it in the file’s tab.
editor-compare-clipboard-too-large = The clipboard text is too large to compare
editor-compare-clipboard-identical = “{ $name }” matches the clipboard
editor-compare-clipboard-identical-selection = The selection matches the clipboard
editor-compare-clipboard-title = Clipboard ↔ { $name }
editor-compare-saved-untitled = “{ $name }” hasn’t been saved yet
editor-compare-saved-failed = Couldn’t read “{ $name }”: { $error }
editor-compare-saved-identical = “{ $name }” matches the saved version
editor-compare-saved-title = Saved Version ↔ { $name }
editor-compare-side-clipboard = Clipboard
editor-compare-side-saved = Saved Version
editor-compare-side-line = { $name }, line { $line }
editor-compare-side-lines = { $name }, lines { $first }–{ $last }
editor-large-no-unicode-escapes = The file is too large for Unicode escapes
editor-remote-copy-no-cache = Can’t find a local cache folder; large remote files are copied there before they open
editor-file-read-only = The file is read-only
editor-temp-file-failed = Couldn’t create a temporary file
editor-large-original-truncated = Reading the original file failed or it was truncated; the content is incomplete
editor-paste-cannot-copy = Can’t copy this item
editor-paste-into-itself = Can’t copy an item into itself
editor-download-skipped-special = not a regular file
editor-download-skipped-link-missing = symbolic link target not found
editor-download-skipped-link-folder = symbolic link to a folder
editor-download-skipped-link-loop = symbolic link loop
editor-open-binary = This file is binary and can’t be opened
editor-open-too-large = The file is too large ({ $size } MB); the limit is { $limit } GB
editor-unreadable-not-found = The file doesn’t exist
editor-new-file = New file, written to disk when saved
editor-unreadable-permission = No permission to read the file
editor-unreadable-failed = Reading failed ({ $error })
editor-unsupported-image = Image
editor-unsupported-workbook = Workbook
editor-unsupported-sqlite = SQLite database
editor-unsupported-docx = Word document
editor-unsupported-pptx = PowerPoint presentation
editor-unsupported-epub = EPUB book
editor-unsupported-pdf = PDF document
editor-unsupported-binary = Binary file or unsupported text encoding ({ $size }); can’t show a preview
editor-unsupported-too-large = The file is too large ({ $size } GB, limit { $limit } GB) to show a preview
editor-unsupported-unreadable = { $reason }; can’t show a preview
editor-size-bytes = { $count ->
        [one] { $count } byte
       *[other] { $count } bytes
    }

## External programs.

editor-process-timeout = Timed out
editor-latex-stalled = The compile produced no output for { $minutes } minutes and was stopped
editor-process-too-large = Too much output
editor-process-cancelled = Cancelled
editor-process-no-stdout = Couldn’t get standard output

## Why a document is read-only or can’t be edited.

editor-readonly-pending = The file hasn’t been read yet
editor-readonly-unsupported = The file can’t be previewed or edited
editor-readonly-previewing = Previewing; switch to the source to edit
editor-readonly-tab = This tab is read-only
editor-readonly-all = All files are set to read-only
editor-readonly-locked = The file is set to read-only
editor-readonly-binary = Binary file; opened as read-only
editor-readonly-long-lines = The file has lines longer than 16 MB; opened as read-only
editor-readonly-not-utf8 = The file isn’t UTF-8 encoded; opened as read-only
editor-selection-too-large-to-edit = The selection is larger than 16 MB and can’t be edited
editor-vim-unsupported = This command isn’t supported in Vim mode yet
editor-vim-too-large = Too much text involved; nothing was done
editor-vim-register-empty = Register { $name } is empty
editor-vim-register-read-only = Register { $name } can’t be written
editor-vim-not-found = Pattern not found
editor-vim-bad-pattern = Unsupported item at character { $column } of the pattern
editor-vim-no-search = No previous search
editor-vim-no-mark = Mark { $name } is not set
editor-vim-bad-command = Not an editor command
editor-vim-bad-argument = Invalid argument
editor-vim-bad-range = Invalid range
editor-vim-no-substitute = No previous substitute
editor-vim-no-command = No previous command line
editor-vim-interrupted = Stopped: too many steps or too much time
editor-vim-unknown-option = Unknown option { $name }
editor-vim-substituted = { $count ->
    [one] { $count } substitution
   *[other] { $count } substitutions
}
editor-vim-substituted-lines =
    { $count ->
        [one] { $count } substitution
       *[other] { $count } substitutions
    } on { $lines ->
        [one] { $lines } line
       *[other] { $lines } lines
    }
editor-vim-matched =
    { $count ->
        [one] { $count } match
       *[other] { $count } matches
    } on { $lines ->
        [one] { $lines } line
       *[other] { $lines } lines
    }
editor-vim-more-lines = { $count } more lines
editor-vim-fewer-lines = { $count } fewer lines
editor-vim-no-buffer = No such document
editor-vim-no-file = No file at that path under the cursor
editor-vim-file-exists = File exists; add ! to overwrite
editor-vim-file-unknown = Can’t tell whether the remote file exists; add ! to write
editor-vim-written = Wrote { $name }
editor-vim-diff-read-only = This side of the diff is read-only
editor-vim-help-title = Vim Mode: Commands
editor-vim-help-modes = Modes: N normal, V visual, O operator-pending, I insert
editor-vim-help-keys = Keys
editor-vim-help-mode = Modes
editor-vim-help-kind = Kind
editor-vim-help-status = Status
editor-vim-help-motion = motion
editor-vim-help-operator = operator
editor-vim-help-object = text object
editor-vim-help-command = command
editor-vim-help-prefix = prefix
editor-vim-help-supported = supported
editor-vim-help-unsupported = unsupported
editor-vim-help-ex = Command-line commands (the bracketed part is optional)
editor-vim-help-options = Options for :set (abbreviation in parentheses)
editor-vim-help-lists = Lists and read-only views (file tree, search results, outline, commit list, Git log, read-only previews)
editor-vim-help-list-move = Move up and down
editor-vim-help-list-ends = Move to the first or last row
editor-vim-help-list-page = Page down or up
editor-vim-help-list-fold = Collapse or expand (lists only)
editor-vim-help-list-open = Open (lists only)
editor-vim-help-list-focus = Move focus between the sidebar, editor and terminal
editor-vim-help-tree = File tree
editor-vim-key-notice = { $key } was handled by Vim, so { $action } didn’t run

## Copy and paste.

editor-selection-copied = Copied selection
editor-selection-too-large-to-copy = The selection is larger than { $size } MB and can’t be copied
editor-paste-copied-item = Copied “{ $name }”
editor-paste-copied-items = { $count ->
        [one] Copied { $count } item
       *[other] Copied { $count } items
    }
editor-paste-cut-copied-across-hosts = Items can’t be moved between hosts, so they were copied
editor-paste-cut-item = Cut “{ $name }”
editor-paste-cut-items = { $count ->
        [one] Cut { $count } item
       *[other] Cut { $count } items
    }
editor-paste-copy-failed = Couldn’t copy “{ $name }”: { $error }
editor-paste-failed = Couldn’t paste “{ $name }”: { $error }
editor-paste-image-save-first = Save this file first; the image will be saved in its folder
editor-paste-image-markdown-only = Images can only be pasted into Markdown files or the file tree
editor-paste-image-save-failed = Couldn’t save the image to “{ $folder }”: { $error }
editor-paste-image-no-project-root = Couldn’t resolve { "${ProjectRoot}" }: the current file is not inside an open project folder
editor-paste-link-skipped = The document changed before the paste finished; the files were saved, but no links were inserted
editor-paste-clipboard-empty = The clipboard is empty
editor-paste-clipboard-unavailable = Couldn’t write to the system clipboard
editor-copied-image = Copied image
editor-copy-image-failed = Couldn’t copy the image: { $error }
editor-paste-copy-name = { $stem } copy{ $ext }
editor-paste-copy-name-numbered = { $stem } copy { $number }{ $ext }

editor-show-hex = Open as Hex
editor-search-marketplace = Search for Plugins
editor-encoding-hex = Hexadecimal
hex-offset = Offset
hex-status-offset = Offset { $offset }
hex-status-selected = Offset { $offset } · { $count } bytes selected
hex-copy-too-large = The selection is larger than { $limit }, so it wasn't copied
hex-copy-failed = Couldn’t read the selected bytes: { $error }
hex-goto-title = Go to Offset
hex-goto-placeholder = 0x4E, 78, or 0x10+8
hex-goto-total = { $size } in total
editor-readonly-hex = The hex view is read-only
editor-definition-in-dependencies = “{ $name }” isn’t defined in the project; searching dependencies…

## HTTP request files.

editor-http-sending = Sending request…
editor-http-cancel = Cancel Request
editor-http-cancelled = Request canceled
editor-http-received = Received { $status } in { $millis } ms
editor-http-failed = Couldn’t send the request: { $error }
editor-http-no-request = No request at the cursor
editor-http-undefined-variable = Couldn’t send the request: the variable “{ $name }” isn’t defined
editor-http-response-title = Response: { $request }
editor-http-binary-body = { $size ->
    [one] (Binary content, { $size } byte)
   *[other] (Binary content, { $size } bytes)
}
editor-http-body-truncated = { $size ->
    [one] (Showing the first { $shown } of { $size } byte)
   *[other] (Showing the first { $shown } of { $size } bytes)
}
editor-http-curl-missing = curl wasn’t found
editor-http-too-large = The response is too large

## Pretty-printing and minifying JSON.

editor-json-not-found = No JSON found
editor-json-invalid = Couldn’t { $action ->
        [compact] minify
       *[pretty] pretty-print
    } JSON: invalid syntax at line { $line }, column { $column }
editor-json-incomplete = Couldn’t { $action ->
        [compact] minify
       *[pretty] pretty-print
    } JSON: the content ends before the JSON is complete
editor-json-too-deep = Couldn’t { $action ->
        [compact] minify
       *[pretty] pretty-print
    } JSON: nesting is deeper than { $depth } levels
editor-readonly-preview-locked = Editing in the preview is locked
editor-lock-preview = Lock Editing
editor-unlock-preview = Enable Editing
