## 預覽：圖片、SVG 和 Markdown 的預覽。

## 預覽模式

preview-mode-unsupported = 僅支援預覽 SVG、Markdown、CSV 和 TSV 檔案
preview-mode-source = 程式碼
preview-mode-split = 分欄
preview-mode-preview = 預覽

## 圖片無法開啟或解碼的原因

preview-image-format-unsupported = 不支援的圖片格式
preview-image-not-regular-file = 不是普通檔案
preview-image-too-large = 圖片過大
preview-image-decode-failed = 無法解碼圖片（{ $error }）
preview-image-format-unknown = 無法識別的圖片格式
preview-image-empty = 圖片為空
preview-image-dimensions-too-large = { $width } × { $height }，尺寸過大
preview-image-size-mismatch = 解碼後的尺寸與宣告不符
preview-image-palette-unexpanded = 調色盤未展開
preview-image-truncated = 檔案不完整
preview-image-size-unreadable = 無法讀取圖片尺寸
preview-image-no-frames = 圖片不包含任何幀
preview-image-bitmap-header-unknown = 無法識別的點陣圖頭
preview-image-width-invalid = 寬度無效
preview-image-bmp-compressed = 不支援壓縮的 BMP
preview-image-palette-incomplete = 調色盤不完整
preview-image-bmp-depth-unsupported = 不支援 { $bits } 位的 BMP
preview-image-icon-empty = 圖示中不包含影像

## SVG 無法開啟的原因

preview-svg-nesting-too-deep = 元素巢狀超過 { $max } 層
preview-svg-entities-too-large = 實體展開後的內容過多
preview-svg-xml-error = XML 格式錯誤（{ $error }）
preview-svg-not-svg = 不是 SVG 檔案

## SVG 中未能繪製的內容（在狀態列列出）

preview-svg-missing-selectors = 部分 CSS 選擇器
preview-svg-missing-too-many-effects = 過多的裁剪、蒙版、圖案和濾鏡
preview-svg-missing-animation = 動畫
preview-svg-missing-foreign-object = 嵌入的網頁內容
preview-svg-missing-markers = 箭頭標記
preview-svg-missing-remote-images = 網路圖片
preview-svg-missing-image-not-found = 無法找到的圖片
preview-svg-missing-nested-svg = 嵌入的 SVG 圖片
preview-svg-missing-image-undecodable = 無法解碼的圖片
preview-svg-missing-images-too-large = 過多的內嵌圖片
preview-svg-missing-filter-effects = 部分濾鏡效果
preview-svg-missing-clip-text = 裁剪路徑中的文字
preview-svg-missing-text = 文字
preview-svg-missing-text-path = 沿路徑排列的文字

## Markdown 預覽

preview-markdown-image-alt = 圖片
preview-markdown-diagram-expand = 展開全部
preview-markdown-diagram-collapse = 收起
preview-markdown-copied = 已複製
preview-markdown-code-wrap-on = 啟用自動換行
preview-markdown-code-wrap-off = 停用自動換行
preview-markdown-link-hint = { $key } 單擊開啟
preview-markdown-heading-not-found = 未在文件中找到此標題
preview-markdown-toc-pin = 釘住標題列表
preview-markdown-toc-unpin = 取消釘住標題列表
preview-markdown-link-file-not-found = 未找到連結指向的檔案
preview-markdown-link-open-failed = 無法開啟連結：{ $error }
preview-markdown-cache-folder-invalid = 快取目錄無效
preview-markdown-download-failed = 下載失敗
preview-markdown-drop-restructures = 無法移到這裡：會改變文件的結構
preview-markdown-insert-above = 在上方插入塊
preview-markdown-insert-below = 在下方插入塊

## Markdown 表格工具欄

preview-table-insert-row = 插入行
preview-table-insert-column = 插入列
preview-table-delete-row = 刪除行
preview-table-delete-column = 刪除列
preview-table-delete = 刪除表格

## 表格預覽
preview-table-invalid = 不是有效的 xlsx 檔案
preview-table-unsupported = 不支援加密或 zip64 格式的 xlsx 檔案
preview-office-damaged = 檔案已損壞（{ $part }）
preview-table-too-large = 檔案過大
preview-table-no-sheets = 工作簿中無可顯示的工作表
preview-table-empty = 此工作表為空
preview-table-truncated = 表格過大，僅顯示前一部分
preview-table-sheet = 工作表 { $number }
preview-table-sort-asc = 升序排列
preview-table-sort-desc = 降序排列
preview-table-filter-placeholder = 搜尋值…
preview-table-filter-select-all = 全選
preview-table-filter-reset = 重設
preview-table-filter-blanks = (空白)
preview-table-filter-empty = 無相符項目
preview-table-filter-truncated = 僅列出前 { $limit } 個唯一值
preview-table-filter-summary = 顯示 { $shown } / { $total } 行
preview-table-filter-clear-all = 清除篩選

## 在瀏覽器中開啟
preview-browser-open = 在瀏覽器中開啟
preview-browser-unsaved = 已在瀏覽器中開啟；瀏覽器顯示上次儲存的內容，不含未儲存的修改
preview-browser-failed = 無法開啟瀏覽器：{ $error }
preview-browser-none = 未設定預設瀏覽器

## Word 文件預覽

preview-docx-invalid = 不是有效的 docx 檔案
preview-docx-unsupported = 不支援加密或 zip64 格式的 docx 檔案
preview-docx-too-large = 檔案過大
preview-docx-comment = 批註（{ $author }）：
preview-docx-chart = 圖表
preview-docx-chart-titled = 圖表：{ $title }
preview-docx-chart-series = { $count } 組資料：{ $names }
preview-docx-chart-category = 類別
preview-docx-image-unsupported = 圖片「{ $name }」為 { $format } 格式，無法預覽

## EPUB 電子書預覽

preview-epub-invalid = 不是有效的 EPUB 檔案
preview-epub-unsupported = 不支援加密或 zip64 格式的 EPUB 檔案
preview-epub-drm = 無法預覽受數字版權保護（DRM）的電子書
preview-epub-too-large = 檔案過大
preview-epub-chapter-damaged = 無法讀取「{ $name }」：檔案已損壞

## PDF 預覽

preview-pdf-needs-poppler = 安裝 poppler-utils 後才能預覽 PDF
preview-pdf-invalid = 不是有效的 PDF 檔案
preview-pdf-zoom = PDF 縮放 { $zoom }%
preview-pdf-page = 第 { $page } / { $total } 頁
preview-picture-zoom = 圖片縮放 { $zoom }%
preview-gif-play = 播放 GIF
preview-gif-pause = 暫停 GIF
preview-pdf-encrypted = 不支援預覽加密的 PDF
preview-pdf-empty = PDF 中無頁面
preview-pdf-too-large = 檔案過大
preview-pdf-not-regular-file = 不是普通檔案
preview-pdf-render-failed = 無法渲染此頁
preview-pdf-render-failed-code = 無法渲染此頁（錯誤程式碼 { $code }）
latex-compiling = 正在編譯…
latex-progress-download = 正在編譯 · 下載宏包 { $name }
latex-progress-pass = 正在編譯 · 第 { $pass } 遍
latex-progress-page = 正在編譯 · 排到第 { $page } 頁
latex-failed = 編譯失敗
latex-problems = { $count } 個錯誤
latex-problems-tip = 點選檢視各處錯誤
latex-rc-confirm = 要執行專案中的 latexmkrc 嗎？
latex-rc-confirm-detail = 「{ $path }」中的 latexmkrc 是一段程式，編譯時由 latexmk 執行。不執行時文件仍然編譯，其中的設定不生效。
latex-rc-confirm-button = 執行
latex-rc-skipped = 未執行 latexmkrc
latex-rc-skipped-tip = 專案中的 latexmkrc 沒有執行，其中的設定未生效；點選選擇是否執行
latex-rc-run = 執行專案中的 latexmkrc…

## 輸入 / 撥出的寫作命令

preview-slash-heading-1 = 一級標題
preview-slash-heading-2 = 二級標題
preview-slash-heading-3 = 三級標題
preview-slash-heading-4 = 四級標題
preview-slash-heading-5 = 五級標題
preview-slash-heading-6 = 六級標題
preview-slash-bullet = 無序列表
preview-slash-ordered = 有序列表
preview-slash-task = 任務列表
preview-slash-quote = 引用
preview-slash-details = 摺疊塊
preview-slash-code = 程式碼塊
preview-slash-math = 公式塊
preview-slash-table = 表格
preview-slash-divider = 分隔線
preview-slash-image = 圖片
preview-slash-link = 連結
preview-slash-callout-note = 提示塊：說明
preview-slash-callout-tip = 提示塊：技巧
preview-slash-callout-important = 提示塊：重要
preview-slash-callout-warning = 提示塊：警告
preview-slash-callout-caution = 提示塊：注意
preview-slash-inline-math = 行內公式
preview-slash-flowchart = 流程圖
preview-slash-sequence = 時序圖
preview-slash-gantt = 甘特圖
preview-slash-contents = 目錄
preview-slash-date = 今天的日期

## 選取文字後的格式工具欄

preview-tool-bold = 粗體
preview-tool-italic = 斜體
preview-tool-strike = 刪除線
preview-tool-code = 行內程式碼
preview-tool-highlight = 高亮
preview-tool-link = 連結
