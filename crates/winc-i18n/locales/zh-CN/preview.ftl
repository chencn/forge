## 预览：图片、SVG 和 Markdown 的预览。

## 预览模式

preview-mode-unsupported = 仅支持预览 SVG、Markdown、LaTeX、Mermaid、CSV 和 TSV 文件
preview-mode-source = 代码
preview-mode-split = 分栏
preview-mode-preview = 预览

## 图片无法打开或解码的原因

preview-image-format-unsupported = 不支持的图片格式
preview-image-not-regular-file = 不是普通文件
preview-image-too-large = 图片过大
preview-image-decode-failed = 无法解码图片（{ $error }）
preview-image-format-unknown = 无法识别的图片格式
preview-image-empty = 图片为空
preview-image-dimensions-too-large = { $width } × { $height }，尺寸过大
preview-image-size-mismatch = 解码后的尺寸与声明不符
preview-image-palette-unexpanded = 调色板未展开
preview-image-truncated = 文件不完整
preview-image-size-unreadable = 无法读取图片尺寸
preview-image-no-frames = 图片不包含任何帧
preview-image-bitmap-header-unknown = 无法识别的位图头
preview-image-width-invalid = 宽度无效
preview-image-bmp-compressed = 不支持压缩的 BMP
preview-image-palette-incomplete = 调色板不完整
preview-image-bmp-depth-unsupported = 不支持 { $bits } 位的 BMP
preview-image-icon-empty = 图标中不包含图像

## SVG 无法打开的原因

preview-svg-nesting-too-deep = 元素嵌套超过 { $max } 层
preview-svg-entities-too-large = 实体展开后的内容过多
preview-svg-xml-error = XML 格式错误（{ $error }）
preview-svg-not-svg = 不是 SVG 文件

## SVG 中未能绘制的内容（在状态栏列出）

preview-svg-missing-selectors = 部分 CSS 选择器
preview-svg-missing-too-many-effects = 过多的裁剪、蒙版、图案和滤镜
preview-svg-missing-animation = 动画
preview-svg-missing-foreign-object = 嵌入的网页内容
preview-svg-missing-markers = 箭头标记
preview-svg-missing-remote-images = 网络图片
preview-svg-missing-image-not-found = 无法找到的图片
preview-svg-missing-nested-svg = 嵌入的 SVG 图片
preview-svg-missing-image-undecodable = 无法解码的图片
preview-svg-missing-images-too-large = 过多的内嵌图片
preview-svg-missing-filter-effects = 部分滤镜效果
preview-svg-missing-clip-text = 裁剪路径中的文字
preview-svg-missing-text = 文字
preview-svg-missing-text-path = 沿路径排列的文字

## Markdown 预览

preview-markdown-image-alt = 图片
preview-markdown-diagram-expand = 展开全部
preview-markdown-diagram-collapse = 收起
preview-markdown-copied = 已复制
preview-markdown-code-wrap-on = 启用自动换行
preview-markdown-code-wrap-off = 禁用自动换行
preview-markdown-link-hint = { $key } 单击打开
preview-markdown-heading-not-found = 未在文档中找到此标题
preview-markdown-toc-pin = 钉住标题列表
preview-markdown-toc-unpin = 取消钉住标题列表
preview-markdown-link-file-not-found = 未找到链接指向的文件
preview-markdown-link-open-failed = 无法打开链接：{ $error }
preview-markdown-cache-folder-invalid = 缓存目录无效
preview-markdown-download-failed = 下载失败
preview-markdown-drop-restructures = 无法移到这里：会改变文档的结构
preview-markdown-insert-above = 在上方插入块
preview-markdown-insert-below = 在下方插入块

## Markdown 表格工具栏

preview-table-insert-row = 插入行
preview-table-insert-column = 插入列
preview-table-delete-row = 删除行
preview-table-delete-column = 删除列
preview-table-delete = 删除表格

## 表格预览
preview-table-invalid = 不是有效的 xlsx 文件
preview-sqlite-invalid = 不是有效的 SQLite 3 数据库
preview-sqlite-no-tables = 数据库中无可显示的数据表
preview-table-unsupported = 不支持加密或 zip64 格式的 xlsx 文件
preview-office-damaged = 文件已损坏（{ $part }）
preview-table-too-large = 文件过大
preview-table-no-sheets = 工作簿中无可显示的工作表
preview-table-empty = 此工作表为空
preview-table-truncated = 表格过大，仅显示前一部分
preview-table-sheet = 工作表 { $number }
preview-table-sort-asc = 升序排列
preview-table-sort-desc = 降序排列
preview-table-filter-placeholder = 搜索值…
preview-table-filter-select-all = 全选
preview-table-filter-reset = 重置
preview-table-filter-blanks = (空白)
preview-table-filter-empty = 无匹配项
preview-table-filter-truncated = 仅列出前 { $limit } 个唯一值
preview-table-filter-summary = 显示 { $shown } / { $total } 行
preview-table-filter-clear-all = 清除筛选

## 在浏览器中打开
preview-browser-open = 在浏览器中打开
preview-browser-unsaved = 已在浏览器中打开；浏览器显示上次保存的内容，不含未保存的修改
preview-browser-failed = 无法打开浏览器：{ $error }
preview-browser-none = 未设置默认浏览器

## Word 文档预览

preview-docx-invalid = 不是有效的 docx 文件
preview-docx-unsupported = 不支持加密或 zip64 格式的 docx 文件
preview-docx-too-large = 文件过大
preview-docx-comment = 批注（{ $author }）：
preview-docx-chart = 图表
preview-docx-chart-titled = 图表：{ $title }
preview-docx-chart-series = { $count } 组数据：{ $names }
preview-docx-chart-category = 类别
preview-docx-image-unsupported = 图片「{ $name }」为 { $format } 格式，无法预览

## PowerPoint 演示文稿预览

preview-pptx-invalid = 不是有效的 pptx 文件
preview-pptx-unsupported = 不支持加密或 zip64 格式的 pptx 文件
preview-pptx-too-large = 文件过大
preview-pptx-no-slides = 演示文稿中无可显示的幻灯片
preview-pptx-slide = 第 { $number } 页
preview-pptx-slide-titled = 第 { $number } 页：{ $title }

## EPUB 电子书预览

preview-epub-invalid = 不是有效的 EPUB 文件
preview-epub-unsupported = 不支持加密或 zip64 格式的 EPUB 文件
preview-epub-drm = 无法预览受数字版权保护（DRM）的电子书
preview-epub-too-large = 文件过大
preview-epub-chapter-damaged = 无法读取「{ $name }」：文件已损坏

## PDF 预览

preview-pdf-needs-poppler = 安装 poppler-utils 后才能预览 PDF
preview-pdf-invalid = 不是有效的 PDF 文件
preview-pdf-zoom = PDF 缩放 { $zoom }%
preview-pdf-page = 第 { $page } / { $total } 页
preview-picture-zoom = 图片缩放 { $zoom }%
preview-gif-play = 播放 GIF
preview-gif-pause = 暂停 GIF
preview-pdf-encrypted = 不支持预览加密的 PDF
preview-pdf-empty = PDF 中无页面
preview-pdf-too-large = 文件过大
preview-pdf-not-regular-file = 不是普通文件
preview-pdf-render-failed = 无法渲染此页
preview-pdf-render-failed-code = 无法渲染此页（错误代码 { $code }）
latex-compiling = 正在编译…
latex-progress-download = 正在编译 · 下载宏包 { $name }
latex-progress-pass = 正在编译 · 第 { $pass } 遍
latex-progress-page = 正在编译 · 排到第 { $page } 页
latex-failed = 编译失败
latex-problems = { $count } 个错误
latex-problems-tip = 点击查看各处错误
latex-rc-confirm = 要运行项目中的 latexmkrc 吗？
latex-rc-confirm-detail = 「{ $path }」中的 latexmkrc 是一段程序，编译时由 latexmk 执行。不运行时文档仍然编译，其中的设置不生效。
latex-rc-confirm-button = 运行
latex-rc-skipped = 未运行 latexmkrc
latex-rc-skipped-tip = 项目中的 latexmkrc 没有运行，其中的设置未生效；点击选择是否运行
latex-rc-run = 运行项目中的 latexmkrc…

## 输入 / 呼出的写作命令

preview-slash-heading-1 = 一级标题
preview-slash-heading-2 = 二级标题
preview-slash-heading-3 = 三级标题
preview-slash-heading-4 = 四级标题
preview-slash-heading-5 = 五级标题
preview-slash-heading-6 = 六级标题
preview-slash-bullet = 无序列表
preview-slash-ordered = 有序列表
preview-slash-task = 任务列表
preview-slash-quote = 引用
preview-slash-details = 折叠块
preview-slash-code = 代码块
preview-slash-math = 公式块
preview-slash-table = 表格
preview-slash-divider = 分隔线
preview-slash-image = 图片
preview-slash-link = 链接
preview-slash-callout-note = 提示块：说明
preview-slash-callout-tip = 提示块：技巧
preview-slash-callout-important = 提示块：重要
preview-slash-callout-warning = 提示块：警告
preview-slash-callout-caution = 提示块：注意
preview-slash-inline-math = 行内公式
preview-slash-flowchart = 流程图
preview-slash-sequence = 时序图
preview-slash-gantt = 甘特图
preview-slash-contents = 目录
preview-slash-date = 今天的日期

## 选中文字后的格式工具栏

preview-tool-bold = 粗体
preview-tool-italic = 斜体
preview-tool-strike = 删除线
preview-tool-code = 行内代码
preview-tool-highlight = 高亮
preview-tool-link = 链接
