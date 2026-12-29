//! 本帧绘制的输出：各区域在绘制时记录的可点击范围与位置，供点击、悬停和滚动的命中测试使用。
//!
//! 这些数据每帧重建，不属于持久状态；没有绘制的区域在该帧没有命中范围。

use super::*;

/// 内联提示中一部分文字的命中范围。
#[derive(Debug, Clone, Copy)]
pub(crate) struct InlayHit {
    /// 提示中一部分文字的命中范围；整条提示只有一部分时为整个小块。
    pub(crate) rect: Rect,
    /// 该部分所在的提示。
    pub(crate) spot: InlaySpot,
}

/// 内联提示中的一部分：读取该提示所需的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct InlaySpot {
    /// 提示所在的文档。
    pub(crate) doc: DocumentId,
    /// 提示所在的行（从 0 起）。
    pub(crate) line: usize,
    /// 提示在 `Document::inlays` 给出的该行提示中的序号（从 0 起）。
    pub(crate) nth: usize,
    /// 这一部分在提示的各部分中的序号（从 0 起）。
    pub(crate) part: usize,
}

/// 诊断下划线或问题圆点的命中范围，以及读取该诊断所需的位置。
#[derive(Debug, Clone, Copy)]
pub(crate) struct DiagnosticHit {
    /// 命中范围。
    pub(crate) rect: Rect,
    /// 诊断所在的文档。
    pub(crate) doc: DocumentId,
    /// 诊断所在的行（从 0 起）。
    pub(crate) line: usize,
    /// 诊断在 `Document::diagnostics` 给出的该行诊断中的序号（从 0 起）。
    pub(crate) nth: usize,
    /// 是否为行号栏的问题圆点：圆点代表整行的诊断，下划线只代表它所标的一条及与之重叠的诊断。
    pub(crate) gutter: bool,
}

/// 诊断卡片的位置。
#[derive(Debug, Clone, Copy)]
pub(crate) struct DiagnosticCardHit {
    /// 卡片及其与诊断所在行之间的空隙；指针在其中时卡片保持显示。
    pub(crate) zone: Rect,
    /// 「快速修复」的点击区域；该处没有快速修复时为 `None`。
    pub(crate) fix: Option<Rect>,
    /// 右上角复制按钮的点击区域；指针不在卡片上时不显示，为 `None`。
    pub(crate) copy: Option<Rect>,
    /// 卡片所用的诊断排版缓存（见 `App::lsp_entry_layout`）。
    pub(crate) slot: usize,
    /// 卡片所属的文档。
    pub(crate) doc: DocumentId,
    /// 卡片所挂的字符偏移，也是查询快速修复的位置。
    pub(crate) at: usize,
}

/// 「在文件中查找」或位置浮窗的预览区中代码的一帧几何，横向滚动用。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SearchPreview {
    /// 代码所在的区域（不含行号）。
    pub area: Rect,
    /// 此刻的横向滚动量（逻辑像素）。
    pub scroll: f32,
    /// 最大的横向滚动量（逻辑像素）：最长的一行刚好露出时；放得下时为 0。
    pub max: f32,
}

/// 上一帧在 Markdown 预览中绘制的链接命中项：区域、地址、完整文字与悬停标题。
pub(crate) type MarkdownLinkHit = (
    cpui_render::Rect,
    String,
    Option<Arc<str>>,
    Option<Arc<str>>,
);

/// 本帧绘制时记录的可点击范围与位置。
#[derive(Default)]
pub struct Hits {
    /// 可见诊断的命中范围。提示内容在悬停时按位置从文档中读取。
    pub(crate) lsp_diagnostics: Vec<DiagnosticHit>,
    /// 可见内联提示各部分的命中范围。
    pub(crate) inlays: Vec<InlayHit>,
    /// 快速修复灯泡的点击区域。
    pub(crate) lsp_actions: Option<Rect>,
    /// 语言提示卡片（签名、悬停说明或诊断说明）的位置。
    pub(crate) lsp_card: Option<Rect>,
    /// 诊断卡片的位置和「快速修复」的点击区域。
    pub(crate) lsp_diagnostic_card: Option<DiagnosticCardHit>,
    /// 可以滚动、选择文字的语言提示卡片，按绘制的先后。
    pub(crate) lsp_tips: Vec<crate::app::lsp::tip::TipHit>,
    /// 名字旁提示气泡的卡片（不含细边框）和小三角尖端的位置；只供测试核对版式。
    #[cfg(test)]
    pub(crate) name_hint: Option<(Rect, (f32, f32))>,
    /// 开始页上可点击的区域，绘制时记录。
    ///
    /// 同一位置有两个区域时（最近列表的一行及其 ✕），✕ 排在前面。
    pub(crate) start: Vec<(Rect, StartAction)>,
    /// 无法打开的文件的占位页上，各按钮的位置。
    pub(crate) placeholder: Vec<(Rect, PlaceholderAction)>,
    /// 插件页面中各按钮的位置和标识。
    pub(crate) plugin_page: Vec<(Rect, crate::app::plugins::page_input::PageHit)>,
    /// 插件页面中悬浮弹层的矩形范围与对应的 `plugin_page` 命中区间，按绘制顺序排列。
    pub(crate) page_popovers: Vec<(Rect, std::ops::Range<usize>)>,
    /// 插件页面中接收放下的文件的输入框和容器，绘制时记录。
    pub(crate) page_drops: Vec<crate::app::plugins::page_input::PageDrop>,
    /// 只在指针进入图片时检查其中的热点。
    pub(crate) page_images: Vec<crate::app::plugins::page_input::ImageHit>,
    /// 插件页面中本帧绘制的可见图片区域，右键菜单据此提供「复制图片」。
    pub(crate) page_media: Vec<(Rect, DocumentId, crate::app::plugins::pages::MediaSource)>,
    /// 插件页面的树形列表中本帧绘制的各行：所示的项的标识，文字是否没有完整显示。
    pub(crate) page_items: Vec<(std::sync::Arc<str>, bool)>,
    /// 插件页面中比正文列宽、可以横向滚动的表格的位置。
    pub(crate) page_tables: Vec<crate::app::plugins::page_input::PageTable>,
    /// 已折叠行末尾 `⋯` 的可点击区域和行号，绘制时记录，点击后展开。
    pub(crate) folded: Vec<(Rect, usize)>,
    /// 超长行截断说明中「显示整行」的可点击区域和行号，绘制时记录。
    pub(crate) long_lines: Vec<(Rect, usize)>,
    /// 光标所在行末尾的当前行追溯标注的可点击区域和行号，绘制时记录。
    pub(crate) inline_blame: Option<(Rect, usize)>,
    /// 行尾追溯的悬停卡片，绘制时记录。
    pub(crate) blame_card: Option<crate::app::git::blame::BlameCardHit>,
    /// 提交视图中的可点击区域，绘制时更新。
    pub(crate) commit: Vec<(Rect, CommitTarget)>,
    /// 侧栏搜索空状态中「打开目录」按钮的位置。
    pub(crate) search_open_folder: Option<Rect>,
    /// 冲突卡片及其按钮的位置，绘制时记录；当前文档没有冲突时为 `None`。
    pub(crate) conflict_card: Option<(Rect, Vec<(Rect, ConflictAction)>)>,
    /// 侧栏标题行项目名的可点击区域，绘制时填入。
    pub(crate) project: Rect,
    /// 窗口最上方 IDE 工具栏上各按钮的可点击区域，绘制时填入。
    pub(crate) toolbar: Vec<(Rect, crate::app::ToolbarButton)>,
    /// 差异标签中的可点击区域（标题栏按钮、折叠的行），绘制时更新。
    pub(crate) diff: Vec<(Rect, DiffTarget)>,
    /// 状态栏右侧各可点击项的区域。
    pub(crate) status: Vec<(Rect, StatusItem)>,
    /// 状态栏内置按钮（`STATUS`）的区域与动作，绘制时填入。
    pub(crate) status_buttons: Vec<(Rect, winc_keymap::Action)>,
    pub(crate) plugin_status: Vec<(Rect, usize)>,
    /// 文件树标题行上插件按钮的区域，绘制时填入。
    pub(crate) plugin_sidebar: Vec<(Rect, usize)>,
    /// 状态栏路径中各段的可点击区域，以及段序号。
    pub(crate) crumbs: Vec<(Rect, usize)>,
    /// 文件树工具栏各按钮的位置，绘制时填入，点击时使用。
    pub(crate) tree_tools: Vec<(Rect, TreeTool)>,
    /// 工具栏收起后「⋯」按钮的位置；所有按钮都放得下时为 `None`。
    pub(crate) tree_more: Option<Rect>,
    /// 鼠标所在的文件树行的位置，文件详情的悬停提示对着它；不在文件树的行上时为 `None`。
    pub(crate) tree_hovered: Option<Rect>,
    /// 用提示框显示长名称时，鼠标所在、放不下名称的那一行和完整路径。
    pub(crate) name_tip: Option<(Rect, String)>,
    /// 合并显示的目录在屏幕上的横向范围，绘制时测量。
    ///
    /// 各项依次为所在行的下标、左右边界（逻辑像素）和目录路径。
    pub(crate) tree_segments: Vec<(usize, f32, f32, PathBuf)>,
    /// 选择面板本帧绘制的按钮区域，点击和悬停据此判定目标。
    pub(crate) picker_parts: Vec<(Rect, PickerPart)>,
    /// 各标签的位置，按绘制顺序排列。
    pub(crate) tabs: Vec<TabHit>,
    /// 绘制时记下的可点击位置。
    pub(crate) outline: Vec<(Rect, OutlineTarget)>,
    /// 「已打开的编辑器」绘制时记下的可点击位置。
    pub(crate) open_editors: Vec<(Rect, OpenEditorTarget)>,
    /// 调试面板中的可点击区域，绘制时更新。
    pub(crate) debug: Vec<(Rect, debug::DebugHit)>,
    /// 问题面板中各条诊断的位置，绘制时更新。
    pub(crate) problems: Vec<(Rect, usize)>,
    /// 可点击的区域，绘制时更新。
    pub(crate) log: Vec<(Rect, crate::app::git::log::LogTarget)>,
    /// Git 面板标题行中可点击的区域（日志的标签和按钮），绘制时更新。
    pub(crate) git_panel: Vec<(Rect, crate::app::git::panel::PanelHit)>,
    /// 可点击的区域，绘制时更新。
    pub(crate) merge: Vec<(Rect, crate::app::git::merge::MergeTarget)>,
    /// 右上角的卡片；没有时为 `None`。
    pub(crate) merge_card: Option<Rect>,
    /// 标签栏上各个按钮的位置，绘制时记下。
    pub(crate) terminal: Vec<(Rect, crate::app::terminal::HeaderHit)>,
    /// 分栏时各栏标签栏上的按钮，按栏的排列顺序；正在用的一栏的同时在 `terminal` 里。
    pub(crate) terminal_groups: Vec<Vec<(Rect, crate::app::terminal::HeaderHit)>>,
    /// 右侧 Maven 工具窗口中可点击的区域。
    pub(crate) maven: Vec<(Rect, crate::app::maven::MavenTarget)>,
    /// 「未提交的更改」标签上可以点的地方，绘制时记下。
    pub(crate) combined: Vec<(Rect, crate::app::git::combined::CombinedHit)>,
    /// 卡片上可点击的控件，绘制时更新。
    pub(crate) changes: Vec<(Rect, ChangeTarget)>,
    /// 卡片的位置，绘制时更新；点击卡片外部时关闭卡片。
    pub(crate) changes_card: Option<Rect>,
    /// 各条提示及其按钮的位置，绘制时记录；提示条浮在编辑区上方，点击、悬停和右键不穿透到
    /// 下方的文字。
    pub(crate) notices: Vec<crate::app::NoticeHit>,
    /// 状态栏中被截短的消息的位置，悬停时提示全文；消息完整显示时为 `None`。
    pub(crate) status_message: Option<Rect>,
    /// 跳转条或 Vim 命令行的位置，绘制时记录。跳转条按前台的布局只绘制一次，其他窗格不能按
    /// 自身的编辑区推算它的位置。
    pub(crate) prompt_bar: Option<Rect>,
    /// 上一帧绘制的链接：区域、地址、跨越折行的完整文字（预览控件没有文字）与悬停标题。
    pub(crate) markdown_links: Vec<MarkdownLinkHit>,
    /// 上一帧绘制的带有 `title` 属性的图片及其标题，悬停时据此提示。
    pub(crate) markdown_image_titles: Vec<(cpui_render::Rect, Arc<str>)>,
    /// 上一帧在可编辑的预览中绘制的、原文可以改写的图片。
    pub(crate) markdown_images: Vec<crate::app::preview::markdown::resize::ImageAt>,
    /// 上一帧绘制的本地图片及其文件。
    pub(crate) markdown_pictures: Vec<(cpui_render::Rect, std::path::PathBuf)>,
    /// 上一帧绘制的代码块（屏幕坐标）：鼠标移入、移出时重绘，以显示或隐藏复制按钮。
    pub(crate) markdown_codes: Vec<cpui_render::Rect>,
    /// 编辑区顶部钉住的各行，绘制时记录，点击和悬停时使用。
    pub(crate) sticky: Vec<StickyRow>,
    /// 上一帧绘制了复制按钮的代码块的内容；按钮在 `links` 中只记录 `COPY`，点击时才取这里的
    /// 文字。
    ///
    /// 与排版结果共用同一段文字：鼠标停在代码块上时每帧都要绘制按钮，无需每帧复制整块。
    pub(crate) markdown_copy: Option<std::sync::Arc<str>>,
    /// 上一帧绘制了全屏按钮的图的源码。
    ///
    /// `links` 中的按钮只记录 `EXPAND`，点击时从这里取源码，绘制时不必复制源码。
    pub(crate) markdown_expand: Option<std::sync::Arc<str>>,
    /// 上一帧绘制了滚动条的可横向滚动的表格；没有时为 `None`。
    ///
    /// 同一时刻只显示一个表格的滚动条：鼠标所在的表格，或最近一次横向滚动的表格。
    pub(crate) markdown_table_bar: Option<crate::app::preview::markdown::TableBar>,
    /// 上一帧绘制的格式工具栏；没有显示时为 `None`。
    pub(crate) selection_card: Option<Rect>,
    /// 上一帧绘制的格式工具栏中各按钮的位置。
    pub(crate) selection_tools: Vec<(Rect, crate::app::preview::markdown::toolbar::Tool)>,
    /// 上一帧绘制的链接地址补全列表的卡片；没有画出列表时为 `None`。
    pub(crate) suggest_card: Option<Rect>,
    /// 上一帧绘制的「在文件中查找」预览区的代码，横向滚动按它限制范围；没有画出时为 `None`。
    pub(crate) search_preview: Option<SearchPreview>,
    /// 上一帧绘制的位置浮窗预览区的代码，没有画出时为 `None`。
    pub(crate) places_preview: Option<SearchPreview>,
    /// 上一帧绘制的链接地址补全列表的各行：位置和行号。
    pub(crate) suggest: Vec<(Rect, usize)>,
    /// 上一帧在补全列表旁绘制的候选说明卡片；没有画出时为 `None`。
    pub(crate) suggest_doc: Option<Rect>,
    /// 上一帧绘制的标题指示条和标题列表的可点击位置，见 `view::markdown` 的 `draw_toc`。
    pub(crate) markdown_toc: Vec<(cpui_render::Rect, crate::app::preview::markdown::TocTarget)>,
    /// 上一帧标题指示条列出的各标题在内容里的高度（逻辑像素），与 [`TocTarget::Heading`] 的
    /// 序号对应；点击标题时滚动到该处。
    pub(crate) markdown_toc_tops: Vec<f32>,
    /// 标题指示条列出的各标题所在的顶层块，与 `markdown_toc_tops` 对应。
    pub(crate) markdown_toc_blocks: Vec<usize>,
    /// 上一帧标题列表中因宽度不足被省略（`…`）的标题序号，悬停时显示完整标题提示。
    pub(crate) markdown_toc_ellipsized: Vec<usize>,
    /// 上一帧 Markdown 预览左侧行号栏（含与正文的间距）的宽度，拖动把手据此定位。
    pub(crate) markdown_numbers: f32,
    /// PDF 预览缩略图栏中各页的位置，以及点击后正文滚动到的位置（逻辑像素）。
    pub(crate) pdf_thumbs: Vec<(Rect, f32)>,
    /// 图片标签右下角播放与暂停按钮的位置。
    pub(crate) gif_toggle: Rect,
    /// PDF 预览右下角工具栏上各按钮的位置。
    pub(crate) pdf_tools: Vec<(Rect, crate::app::preview::pdf::PdfTool)>,
    /// LaTeX 预览右上角编译状态的位置；没有错误时为空矩形。
    pub(crate) latex_status: Rect,
    /// 当前帧绘制出的「安装方法…」链接的位置，以及链接所属的设置项。
    ///
    /// 文字宽度要到绘制时才知道，悬停和点击使用这里记录的位置。
    pub(crate) install_links: Vec<(crate::layout::Setting, Rect)>,
    /// 当前帧绘制出的「恢复默认」的位置，以及它所属的设置项；位置随名称的宽度而定。
    pub(crate) reset_links: Vec<(crate::layout::Setting, Rect)>,
    /// 当前帧「快捷键」页中绘制出的按钮、链接和键帽上的 ×；位置随文字宽度而定，悬停和点击用
    /// 这里的。
    pub(crate) keys_parts: Vec<(Rect, crate::layout::SettingsPart)>,
    /// 标签页切换列表中各行的位置和行号（见 `SwitchList::rows`）。
    pub(crate) tab_switch: Vec<(Rect, usize)>,
    /// `.http` 文件行号栏中发送请求的按钮的位置和请求行的行号（从 0 起）。
    pub(crate) http_runs: Vec<(Rect, usize)>,
    /// 编辑区中插件标注的行尾文字和行号栏图标的位置，只含有提示或可以点击的。
    pub(crate) plugin_notes: Vec<(Rect, crate::app::plugins::code::NoteKey)>,
}

impl Hits {
    /// 返回覆盖窗口坐标 (`x`, `y`) 的最顶层插件悬浮弹层及其命中区间。
    pub(crate) fn page_popover_at(&self, x: f32, y: f32) -> Option<(Rect, std::ops::Range<usize>)> {
        self.page_popovers
            .iter()
            .rev()
            .find(|(rect, _)| rect.contains(x, y))
            .cloned()
    }

    /// 清空记录，保留各列表已分配的内存；每帧开始绘制前调用。
    ///
    /// `keep_partial_hits` 为真时是光标闪烁的局部重绘帧：顶栏与编辑区各行未受损的部分不重绘，
    /// 也不重新记录其命中（见 `view::draw_pane` 与编辑区绘制），故保留标签、折叠标记、超长行、
    /// 行尾追溯、内联提示、HTTP 运行按钮与插件标注的上一帧记录；其余区域本帧仍全量绘制并重新
    /// 记录，照常清空。被保留的字段在本帧不会被追加（重绘顶栏时标签列表先自行清空），不会重复。
    ///
    /// 字段在此逐个列出：新增字段而未在此处理时无法通过编译。
    pub(crate) fn clear(&mut self, keep_partial_hits: bool) {
        let Hits {
            lsp_diagnostics,
            inlays,
            lsp_actions,
            lsp_card,
            lsp_diagnostic_card,
            lsp_tips,
            #[cfg(test)]
            name_hint,
            start,
            placeholder,
            plugin_page,
            page_popovers,
            page_drops,
            page_images,
            page_media,
            page_items,
            page_tables,
            folded,
            long_lines,
            inline_blame,
            blame_card,
            commit,
            search_open_folder,
            conflict_card,
            project,
            toolbar,
            diff,
            status,
            status_buttons,
            plugin_status,
            plugin_sidebar,
            crumbs,
            tree_tools,
            tree_more,
            tree_hovered,
            name_tip,
            tree_segments,
            picker_parts,
            tabs,
            outline,
            open_editors,
            debug,
            problems,
            log,
            git_panel,
            merge,
            merge_card,
            terminal,
            terminal_groups,
            maven,
            combined,
            changes,
            changes_card,
            notices,
            status_message,
            prompt_bar,
            markdown_links,
            markdown_image_titles,
            markdown_images,
            markdown_pictures,
            markdown_codes,
            sticky,
            markdown_copy,
            markdown_expand,
            markdown_table_bar,
            markdown_toc,
            markdown_toc_tops,
            markdown_toc_blocks,
            markdown_toc_ellipsized,
            markdown_numbers,
            suggest_card,
            search_preview,
            places_preview,
            suggest,
            suggest_doc,
            selection_card,
            selection_tools,
            pdf_thumbs,
            gif_toggle,
            pdf_tools,
            latex_status,
            install_links,
            reset_links,
            keys_parts,
            tab_switch,
            http_runs,
            plugin_notes,
        } = self;
        lsp_diagnostics.clear();
        if !keep_partial_hits {
            inlays.clear();
        }
        *lsp_actions = None;
        *lsp_card = None;
        *lsp_diagnostic_card = None;
        lsp_tips.clear();
        #[cfg(test)]
        {
            *name_hint = None;
        }
        *markdown_numbers = 0.0;
        start.clear();
        *suggest_card = None;
        *search_preview = None;
        *places_preview = None;
        *suggest_doc = None;
        *selection_card = None;
        selection_tools.clear();
        suggest.clear();
        placeholder.clear();
        plugin_page.clear();
        page_popovers.clear();
        page_drops.clear();
        page_images.clear();
        page_media.clear();
        page_items.clear();
        page_tables.clear();
        if !keep_partial_hits {
            folded.clear();
            long_lines.clear();
            *inline_blame = None;
        }
        *blame_card = None;
        commit.clear();
        *search_open_folder = None;
        *conflict_card = None;
        *project = Rect::default();
        toolbar.clear();
        diff.clear();
        status.clear();
        status_buttons.clear();
        plugin_status.clear();
        plugin_sidebar.clear();
        crumbs.clear();
        tree_tools.clear();
        *tree_more = None;
        *tree_hovered = None;
        *name_tip = None;
        tree_segments.clear();
        picker_parts.clear();
        if !keep_partial_hits {
            tabs.clear();
        }
        outline.clear();
        open_editors.clear();
        debug.clear();
        problems.clear();
        log.clear();
        git_panel.clear();
        merge.clear();
        *merge_card = None;
        terminal.clear();
        terminal_groups.clear();
        maven.clear();
        combined.clear();
        changes.clear();
        *changes_card = None;
        notices.clear();
        *status_message = None;
        *prompt_bar = None;
        markdown_links.clear();
        markdown_image_titles.clear();
        markdown_images.clear();
        markdown_pictures.clear();
        markdown_codes.clear();
        sticky.clear();
        *markdown_copy = None;
        *markdown_expand = None;
        *markdown_table_bar = None;
        markdown_toc.clear();
        markdown_toc_tops.clear();
        markdown_toc_blocks.clear();
        markdown_toc_ellipsized.clear();
        pdf_thumbs.clear();
        *gif_toggle = Rect::default();
        pdf_tools.clear();
        *latex_status = Rect::default();
        install_links.clear();
        reset_links.clear();
        keys_parts.clear();
        tab_switch.clear();
        if !keep_partial_hits {
            http_runs.clear();
            plugin_notes.clear();
        }
    }
}
