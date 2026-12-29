## Previews: image, SVG and Markdown previews.

## Preview mode

preview-mode-unsupported = Only SVG, Markdown, LaTeX, Mermaid, CSV, and TSV files can be previewed
preview-mode-source = Source
preview-mode-split = Split
preview-mode-preview = Preview

## Reasons an image can’t be opened or decoded

preview-image-format-unsupported = Unsupported image format
preview-image-not-regular-file = Not a regular file
preview-image-too-large = Image is too large
preview-image-decode-failed = Can’t decode image ({ $error })
preview-image-format-unknown = Unrecognized image format
preview-image-empty = Image is empty
preview-image-dimensions-too-large = { $width } × { $height }, dimensions too large
preview-image-size-mismatch = Decoded size doesn’t match the declared size
preview-image-palette-unexpanded = Palette not expanded
preview-image-truncated = File is incomplete
preview-image-size-unreadable = Can’t read image dimensions
preview-image-no-frames = Image contains no frames
preview-image-bitmap-header-unknown = Unrecognized bitmap header
preview-image-width-invalid = Invalid width
preview-image-bmp-compressed = Compressed BMP isn’t supported
preview-image-palette-incomplete = Palette is incomplete
preview-image-bmp-depth-unsupported = { $bits }-bit BMP isn’t supported
preview-image-icon-empty = Icon contains no images

## Reasons an SVG can’t be opened

preview-svg-nesting-too-deep = Elements nested more than { $max } levels deep
preview-svg-entities-too-large = Entities expand to too much content
preview-svg-xml-error = Malformed XML ({ $error })
preview-svg-not-svg = Not an SVG file

## SVG content that couldn’t be drawn (listed in the status bar)

preview-svg-missing-selectors = some CSS selectors
preview-svg-missing-too-many-effects = too many clips, masks, patterns and filters
preview-svg-missing-animation = animations
preview-svg-missing-foreign-object = embedded web content
preview-svg-missing-markers = markers
preview-svg-missing-remote-images = remote images
preview-svg-missing-image-not-found = missing images
preview-svg-missing-nested-svg = embedded SVG images
preview-svg-missing-image-undecodable = undecodable images
preview-svg-missing-images-too-large = too many embedded images
preview-svg-missing-filter-effects = some filter effects
preview-svg-missing-clip-text = text in clip paths
preview-svg-missing-text = text
preview-svg-missing-text-path = text on paths

## Markdown preview

preview-markdown-image-alt = Image
preview-markdown-diagram-expand = Show All
preview-markdown-diagram-collapse = Show Less
preview-markdown-copied = Copied
preview-markdown-code-wrap-on = Enable Word Wrap
preview-markdown-code-wrap-off = Disable Word Wrap
preview-markdown-link-hint = { $key }-click to open
preview-markdown-heading-not-found = This heading isn’t in the document
preview-markdown-toc-pin = Pin Heading List
preview-markdown-toc-unpin = Unpin Heading List
preview-markdown-link-file-not-found = The linked file wasn’t found
preview-markdown-link-open-failed = Couldn’t open the link: { $error }
preview-markdown-cache-folder-invalid = Invalid cache folder
preview-markdown-download-failed = Download failed
preview-markdown-drop-restructures = Can’t move here: this would change the document structure
preview-markdown-insert-above = Insert Block Above
preview-markdown-insert-below = Insert Block Below

## Markdown table toolbar

preview-table-insert-row = Insert Row
preview-table-insert-column = Insert Column
preview-table-delete-row = Delete Row
preview-table-delete-column = Delete Column
preview-table-delete = Delete Table

## Table preview
preview-table-invalid = Not a valid xlsx file
preview-sqlite-invalid = Not a valid SQLite 3 database
preview-sqlite-no-tables = The database has no tables to show
preview-table-unsupported = Encrypted and zip64 xlsx files aren’t supported
preview-office-damaged = The file is damaged ({ $part })
preview-table-too-large = The file is too large
preview-table-no-sheets = The workbook has no sheets to show
preview-table-empty = This sheet is empty
preview-table-truncated = The table is too large; only the first part is shown
preview-table-sheet = Sheet { $number }
preview-table-sort-asc = Sort A → Z
preview-table-sort-desc = Sort Z → A
preview-table-filter-placeholder = Filter values…
preview-table-filter-select-all = Select All
preview-table-filter-reset = Reset
preview-table-filter-blanks = (Blanks)
preview-table-filter-empty = No matching values
preview-table-filter-truncated = Showing first { $limit } unique values
preview-table-filter-summary = { $shown } / { $total ->
        [one] { $total } row
       *[other] { $total } rows
    }
preview-table-filter-clear-all = Clear Filters

## Open in browser
preview-browser-open = Open in Browser
preview-browser-unsaved = Opened in the browser. It shows the last saved version; you have unsaved changes.
preview-browser-failed = Couldn’t open the browser: { $error }
preview-browser-none = No default browser is set

## Word document preview

preview-docx-invalid = Not a valid docx file
preview-docx-unsupported = Encrypted and zip64 docx files aren’t supported
preview-docx-too-large = The file is too large
preview-docx-comment = Comment ({ $author }):
preview-docx-chart = Chart
preview-docx-chart-titled = Chart: { $title }
preview-docx-chart-series = { $count } series: { $names }
preview-docx-chart-category = Category
preview-docx-image-unsupported = The image “{ $name }” is in { $format } format and can’t be previewed

## PowerPoint presentation preview

preview-pptx-invalid = Not a valid pptx file
preview-pptx-unsupported = Encrypted and zip64 pptx files aren’t supported
preview-pptx-too-large = The file is too large
preview-pptx-no-slides = The presentation has no slides to show
preview-pptx-slide = Slide { $number }
preview-pptx-slide-titled = Slide { $number }: { $title }

## EPUB book preview

preview-epub-invalid = Not a valid EPUB file
preview-epub-unsupported = Encrypted and zip64 EPUB files aren’t supported
preview-epub-drm = Books protected by DRM can’t be previewed
preview-epub-too-large = The file is too large
preview-epub-chapter-damaged = Can’t read “{ $name }”: the file is damaged

## PDF preview

preview-pdf-needs-poppler = Install poppler-utils to preview PDF files
preview-pdf-invalid = Not a valid PDF file
preview-pdf-zoom = PDF zoom { $zoom }%
preview-pdf-page = Page { $page } of { $total }
preview-picture-zoom = Image zoom { $zoom }%
preview-gif-play = Play GIF
preview-gif-pause = Pause GIF
preview-pdf-encrypted = Encrypted PDFs can’t be previewed
preview-pdf-empty = The PDF has no pages
preview-pdf-too-large = The file is too large
preview-pdf-not-regular-file = Not a regular file
preview-pdf-render-failed = The page couldn’t be rendered
preview-pdf-render-failed-code = The page couldn’t be rendered (error { $code })
latex-compiling = Compiling…
latex-progress-download = Compiling · downloading { $name }
latex-progress-pass = Compiling · pass { $pass }
latex-progress-page = Compiling · page { $page }
latex-failed = Compile failed
latex-problems =
    { $count ->
        [one] 1 error
       *[other] { $count } errors
    }
latex-problems-tip = Click to list the errors
latex-rc-confirm = Run the project’s latexmkrc?
latex-rc-confirm-detail = The latexmkrc in “{ $path }” is a program that latexmk executes when compiling. Without it the document still compiles, but its settings do not apply.
latex-rc-confirm-button = Run
latex-rc-skipped = latexmkrc Not Run
latex-rc-skipped-tip = The project’s latexmkrc wasn’t run, so its settings don’t apply; click to choose whether to run it
latex-rc-run = Run the Project’s latexmkrc…

## Writing commands opened with /

preview-slash-heading-1 = Heading 1
preview-slash-heading-2 = Heading 2
preview-slash-heading-3 = Heading 3
preview-slash-heading-4 = Heading 4
preview-slash-heading-5 = Heading 5
preview-slash-heading-6 = Heading 6
preview-slash-bullet = Bulleted List
preview-slash-ordered = Numbered List
preview-slash-task = Task List
preview-slash-quote = Quote
preview-slash-details = Toggle Block
preview-slash-code = Code Block
preview-slash-math = Math Block
preview-slash-table = Table
preview-slash-divider = Divider
preview-slash-image = Image
preview-slash-link = Link
preview-slash-callout-note = Callout: Note
preview-slash-callout-tip = Callout: Tip
preview-slash-callout-important = Callout: Important
preview-slash-callout-warning = Callout: Warning
preview-slash-callout-caution = Callout: Caution
preview-slash-inline-math = Inline Math
preview-slash-flowchart = Flowchart
preview-slash-sequence = Sequence Diagram
preview-slash-gantt = Gantt Chart
preview-slash-contents = Table of Contents
preview-slash-date = Today's Date

## Selection toolbar

preview-tool-bold = Bold
preview-tool-italic = Italic
preview-tool-strike = Strikethrough
preview-tool-code = Inline Code
preview-tool-highlight = Highlight
preview-tool-link = Link
