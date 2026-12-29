//! 鼠标悬停的目标，用于绘制悬停效果；以及哪些目标悬停片刻后显示提示。

use super::*;

/// 窗口最上方 IDE 工具栏上的按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarButton {
    /// 工程名：点击弹出工程菜单。
    Project,
    /// 当前分支：点击展开分支选择器。
    Branch,
    /// 运行配置选择器：点击列出运行配置。
    RunConfig,
    /// 运行当前配置。
    Run,
    /// 停止正在运行的配置。
    Stop,
    /// 在文件中查找（打开搜索侧栏）。
    Search,
    /// 设置。
    Settings,
}

/// 左侧活动栏上的按钮（顶部是项目、提交，底部是终端、运行、Git 日志）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RailButton {
    Files,
    Commit,
    Terminal,
    Run,
    GitLog,
}

/// 鼠标悬停的目标，用于绘制悬停效果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hover {
    None,
    /// 窗口最上方 IDE 工具栏上的按钮。
    Toolbar(ToolbarButton),
    /// 左侧活动栏上的按钮。
    Rail(RailButton),
    /// 文件视图底部大纲里的一处（符号行、行首箭头、标题行及其右端的按钮）。
    Outline(OutlineTarget),
    /// 文件视图顶部「已打开的编辑器」里的一处（标题行、标签行或关闭按钮）。
    OpenEditor(OpenEditorTarget),
    /// 编辑区右侧的缩略图。
    Minimap,
    /// 应用绘制的标题栏上的窗口按钮。
    WindowControl(WindowControl),
    /// 可以拖动改变窗口大小的边缘，参数是方向。
    ResizeEdge(winit::window::ResizeDirection),
    /// 解决合并冲突的按钮。
    Merge(git::merge::MergeTarget),
    /// 快速打开面板或位置浮窗中的一行，参数为结果的序号（从 0 起）。
    PickerRow(usize),
    /// 在文件中查找的对话框中的部位。
    SearchDialog(workspace::search_dialog::DialogPart),
    /// 辅助栏的「搜索」标签中的部位。
    SearchDock(workspace::search_dialog::DialogPart),
    /// 选择面板里的一个按钮。
    PickerPart(PickerPart),
    ProjectName,
    SidebarButton,
    /// 标签栏最左端的「后退」（`false`）或「前进」（`true`）按钮。
    TabNav(bool),
    NewTab,
    /// 标签栏无法容纳全部标签时显示在最右端的「⌄」，用于列出全部标签。
    TabList,
    /// 标签栏右端「源代码 / 分栏 / 预览」三段切换中的一段。
    Preview(winc_editor::PreviewMode),
    /// 栏上的内置按钮或插件按钮。
    BarButton(BarButtonId),
    /// Markdown 预览里的链接（`MarkdownPreview::links` 的序号）。
    MarkdownLink(usize),
    /// 链接地址补全列表的第几行。
    Suggest(usize),
    /// 格式工具栏中的按钮。
    SelectionTool(crate::app::preview::markdown::toolbar::Tool),
    /// 可编辑的 Markdown 预览中鼠标下的链接（单击放置光标，`⌘` 单击才打开）。
    MarkdownLinkText(usize),
    /// Markdown 预览中带有 `title` 属性的图片（`hits.markdown_image_titles` 的下标）。
    MarkdownImage(usize),
    /// 终端中鼠标下的链接：（绝对行号，起始格）。
    TerminalLink(u64, usize),
    /// 可编辑的 Markdown 预览中图片的把手。
    ImageHandle,
    /// Markdown 预览中拖动把手上方或下方的插入块按钮。
    MarkdownInsert(
        preview::markdown::drag::Element,
        preview::markdown::drag::InsertSide,
    ),
    /// Markdown 预览左侧的标题指示条或展开的标题列表。
    MarkdownToc(crate::app::preview::markdown::TocTarget),
    /// 图片标签右下角的 GIF 播放与暂停按钮。
    GifToggle,
    /// PDF 预览右下角工具栏上的按钮。
    PdfTool(crate::app::preview::pdf::PdfTool),
    /// LaTeX 预览右上角的编译状态（有错误时）。
    LatexStatus,
    /// 行号栏里 LaTeX 编译出错的红点，参数是行（从 0 起）。
    LatexProblem(usize),
    /// 悬停在诊断的波浪线或行号标记上。
    LspDiagnostic(usize),
    /// 悬停在内联提示的一部分上。
    Inlay(crate::app::hits::InlaySpot),
    Search(SearchButton),
    TreeRow(usize),
    /// 标签序号，以及是否悬停在该标签的关闭按钮上。
    Tab(usize, bool),
    Splitter,
    /// 编辑区和右侧 Maven 工具窗口之间的间距（拖动可调整工具窗口宽度）。
    MavenDivider,
    /// 编辑区和终端面板之间的间距（拖动可调整面板大小）。
    TerminalDivider(terminal::Dock),
    /// 编辑区和插件面板之间的间距（拖动可调整面板宽度）。
    PluginPanelDivider,
    /// Git 面板中可点击的位置：标题行的标签和按钮、上沿的间距。
    GitPanel(git::panel::PanelHit),
    /// 文件视图中大纲标题行的上沿（上下拖动可调整大纲的高度）。
    OutlineDivider,
    /// 文件树下方第几个插件收缩栏的标题行。
    Section(usize),
    /// 第几个插件收缩栏的上沿（上下拖动可调整它的高度）。
    SectionDivider(usize),
    /// 调试面板中的按钮或行。
    Debug(debug::DebugHit),
    /// 问题面板中的第几条诊断。
    Problem(usize),
    /// 行号栏左侧设置断点的位置，参数是行（从 0 起）。
    Breakpoint(usize),
    /// 提交视图中提交历史、工作树或储藏区域的上沿分隔线（上下拖动可调整该区域的高度）。
    CommitDrawerDivider(git::commit::CommitDrawer),
    /// 分栏预览中间的分隔线（左右拖动可调整两侧的宽度）。
    SplitDivider,
    /// 编辑区窗格之间的第几道分隔线（拖动可调整两侧的大小）。
    PaneDivider(usize),
    /// 拆分的终端标签中第几条分隔线（见 `App::terminal_split_at`）。
    TerminalSplit(usize),
    /// 终端分栏之间第几条分隔线（见 `App::terminal_group_split_at`）。
    TerminalGroupSplit(usize),
    /// 第几栏竖向终端列表的左边缘（见 `App::terminal_list_edge_at`）。
    TerminalListEdge(usize),
    /// 「未提交的更改」标签上的段头、按钮。
    Combined(git::combined::CombinedHit),
    /// 终端面板标签栏上的标签、关闭按钮、「+」和位置按钮。
    TerminalHeader(terminal::HeaderHit),
    /// 终端中命令块的色带与吸顶的命令行。
    TerminalBlock(terminal::BlockHit),
    Placeholder(PlaceholderAction),
    /// 插件页面中的按钮，参数是按钮在本帧命中范围中的序号。
    PluginPage(usize),
    /// 开始页上的一个可点击项。
    Start(StartAction),
    /// 文件树工具栏上的按钮。
    TreeTool(TreeTool),
    /// 文件树工具栏收起后的「⋯」按钮。
    TreeMore,
    /// 侧栏顶部的「文件」「搜索」切换按钮。
    ViewTab(SidebarView),
    /// 搜索面板中的按钮。
    Panel(PanelButton),
    /// 搜索结果的行序号。
    Result(usize),
    /// 悬停某一行搜索结果时出现的按钮，参数依次为行序号和按钮。
    RowAction(usize, RowAction),
    /// 状态栏路径中的一段，参数是段序号。
    Crumb(usize),
    /// 状态栏右侧可点击的一项（缩进、行尾）。
    Status(StatusItem),
    /// 状态栏中被截短的消息。
    StatusMessage,
    /// 编辑区顶部钉住的一层，参数是层级。
    Sticky(usize),
    /// 编辑区行号栏：显示可折叠行的箭头。
    Gutter,
    /// 已折叠行末尾的 `⋯`，参数是行号（从 0 起）。
    Folded(usize),
    /// `.http` 文件行号栏中发送请求的按钮，参数是请求行的行号（从 0 起）。
    HttpRun(usize),
    /// 插件在行尾或行号栏显示的标注。
    PluginNote(plugins::code::NoteKey),
    /// 超长行截断说明中的「显示整行」，参数是行号（从 0 起）。
    LongLine(usize),
    /// 滚动条的可点击区域。
    Scrollbar(Scrollbar),
    /// 提示条，参数是提示的编号。
    Notice(u64),
    /// 提示条上的按钮，参数是提示的编号。
    NoticeButton(u64, crate::app::NoticeButton),
    /// 提示条上的关闭按钮，参数是提示的编号。
    NoticeClose(u64),
    /// 冲突卡片上的按钮。
    ConflictButton(ConflictAction),
    /// 差异标签中的可点击目标。
    Diff(DiffTarget),
    /// 提交视图中的可点击目标。
    Commit(CommitTarget),
    /// 行号栏改动卡片上的按钮。
    Change(ChangeTarget),
    /// 行号栏的改动标记，参数为改动的序号。
    ChangeMark(usize),
    /// 滚动条（概览标尺）上的改动标记，参数为改动的序号。
    RulerChange(usize),
    /// 日志标签中的可点击目标。
    Log(git::log::LogTarget),
    /// 逐行追溯栏中的一行，参数为行序号（从 0 起）。
    Blame(usize),
    /// 行尾当前行追溯标注，参数为行序号（从 0 起）。
    InlineBlame(usize),
}

impl Hover {
    /// 是否为悬停足够久后会显示提示文字的按钮。
    pub fn has_tooltip(self) -> bool {
        matches!(
            self,
            Hover::TreeTool(_)
                | Hover::TerminalHeader(
                    terminal::HeaderHit::New
                        | terminal::HeaderHit::Tab(_)
                        | terminal::HeaderHit::Pane(..)
                        | terminal::HeaderHit::More
                        | terminal::HeaderHit::OutlineFold
                        | terminal::HeaderHit::AuxClose(_)
                        | terminal::HeaderHit::SearchDialog
                        | terminal::HeaderHit::Maximize
                        | terminal::HeaderHit::Panel
                        | terminal::HeaderHit::Split
                        | terminal::HeaderHit::TerminalPicker
                        | terminal::HeaderHit::Find(_)
                        | terminal::HeaderHit::FindOpen
                        | terminal::HeaderHit::Hide
                        | terminal::HeaderHit::Run(_),
                )
                | Hover::Status(
                    StatusItem::Position
                        | StatusItem::Terminal
                        | StatusItem::OtherTerminal
                        | StatusItem::GitPanel
                        | StatusItem::Remote
                        | StatusItem::Notices
                        | StatusItem::Lsp
                        | StatusItem::Settings
                        | StatusItem::Debug
                        | StatusItem::PluginPanel(_)
                        | StatusItem::Plugin(_)
                )
                | Hover::StatusMessage
                | Hover::Start(StartAction::Recent(_) | StartAction::RecentFile(_))
                | Hover::TreeMore
                // 文件树、搜索结果和改动列表的行：文件详情，或放不下的完整路径。
                | Hover::TreeRow(_)
                | Hover::Result(_)
                | Hover::Commit(
                    CommitTarget::File(_) | CommitTarget::Dir(_) | CommitTarget::Sticky(..)
                )
                | Hover::GitPanel(
                    git::panel::PanelHit::ToEditor
                        | git::panel::PanelHit::ToPanel
                        | git::panel::PanelHit::Hide
                )
                | Hover::Commit(CommitTarget::Generate)
                | Hover::SidebarButton
                | Hover::TabNav(_)
                | Hover::Tab(..)
                | Hover::TabList
                | Hover::Preview(_)
                | Hover::GifToggle
                | Hover::Problem(_)
                | Hover::BarButton(_)
                | Hover::Debug(
                    debug::DebugHit::Start
                        | debug::DebugHit::Pause
                        | debug::DebugHit::Step(_)
                        | debug::DebugHit::Restart
                        | debug::DebugHit::Stop
                        | debug::DebugHit::Variable(_)
                        | debug::DebugHit::CopyVariable(_)
                        | debug::DebugHit::CopyOutput
                        | debug::DebugHit::ClearOutput
                )
                | Hover::Rail(_)
                | Hover::Toolbar(_)
                | Hover::Outline(OutlineTarget::FoldAll)
                | Hover::MarkdownToc(
                    preview::markdown::TocTarget::Pin | preview::markdown::TocTarget::Heading(_),
                )
                | Hover::MarkdownInsert(..)
                | Hover::MarkdownLink(_)
                | Hover::MarkdownLinkText(_)
                | Hover::MarkdownImage(_)
                | Hover::TerminalLink(..)
                | Hover::Search(_)
                | Hover::Panel(
                    PanelButton::OpenFolder
                        | PanelButton::Tool(_)
                        | PanelButton::Details
                        | PanelButton::Expand
                        | PanelButton::History
                        | PanelButton::Case
                        | PanelButton::Word
                        | PanelButton::Regex
                        | PanelButton::Ignored
                        | PanelButton::OpenOnly
                        | PanelButton::Mask
                        | PanelButton::ReplaceAll
                )
                | Hover::RowAction(..)
                | Hover::SearchDialog(
                    workspace::search_dialog::DialogPart::Option(_)
                        | workspace::search_dialog::DialogPart::MaskToggle
                        | workspace::search_dialog::DialogPart::Ignored
                        | workspace::search_dialog::DialogPart::Dock
                        | workspace::search_dialog::DialogPart::Stop
                        | workspace::search_dialog::DialogPart::Close
                        | workspace::search_dialog::DialogPart::Scope(1 | 2)
                )
                | Hover::SearchDock(
                    workspace::search_dialog::DialogPart::Option(_)
                        | workspace::search_dialog::DialogPart::Stop
                        | workspace::search_dialog::DialogPart::CopyAll
                        | workspace::search_dialog::DialogPart::OpenInEditor
                )
                | Hover::Change(_)
                | Hover::RulerChange(_)
                | Hover::Log(
                    git::log::LogTarget::CopyOid
                        | git::log::LogTarget::CompareTarget
                        | git::log::LogTarget::CompareSwap
                        | git::log::LogTarget::ToggleMessage
                        | git::log::LogTarget::Refresh
                        | git::log::LogTarget::Fetch
                        | git::log::LogTarget::CompareWorktree
                        | git::log::LogTarget::CherryPick
                        | git::log::LogTarget::LocateHead
                        | git::log::LogTarget::BranchesToggle
                        | git::log::LogTarget::DetailsToggle
                        | git::log::LogTarget::Columns
                        | git::log::LogTarget::BranchesExpandAll
                        | git::log::LogTarget::BranchesCollapseAll
                        | git::log::LogTarget::FilesFoldAll
                        | git::log::LogTarget::Avatar(_)
                        | git::log::LogTarget::RefBadge(..)
                        | git::log::LogTarget::RefsMore(_)
                        | git::log::LogTarget::CopyRef(_)
                        | git::log::LogTarget::Row(_)
                        | git::log::LogTarget::File(_)
                        | git::log::LogTarget::Line(..)
                        | git::log::LogTarget::BranchRow(_)
                        | git::log::LogTarget::StarBranch(_)
                )
                | Hover::Blame(_)
                | Hover::InlineBlame(_)
                | Hover::PluginNote(_)
                | Hover::PickerPart(
                    PickerPart::Pull
                        | PickerPart::StarRow(_)
                        | PickerPart::Push
                        | PickerPart::Fetch
                        | PickerPart::ConfigureShortcut(_)
                )
                | Hover::Combined(
                    git::combined::CombinedHit::OpenFile(_)
                        | git::combined::CombinedHit::OpenDiff(_)
                        | git::combined::CombinedHit::Previous
                        | git::combined::CombinedHit::Next
                        | git::combined::CombinedHit::Collapse
                        | git::combined::CombinedHit::Layout
                        | git::combined::CombinedHit::View
                )
                | Hover::Commit(
                    CommitTarget::Log
                        | CommitTarget::History(HistoryTarget::Log | HistoryTarget::Commit(_))
                        | CommitTarget::Sync
                        | CommitTarget::Location
                        | CommitTarget::StashDropAll
                        | CommitTarget::WorktreeNew
                        | CommitTarget::WorktreeMenu(_)
                        | CommitTarget::Refresh
                        | CommitTarget::CollapseAll
                        | CommitTarget::More
                        | CommitTarget::Commit
                        | CommitTarget::CommitMenu
                        | CommitTarget::OpenFile(_)
                        | CommitTarget::RevertFile(_)
                        | CommitTarget::GroupRevert(_)
                        | CommitTarget::Check(_)
                        | CommitTarget::StageFile(..)
                        | CommitTarget::GroupStage(_)
                        | CommitTarget::DirStage(..)
                        | CommitTarget::DirRevert(_)
                        | CommitTarget::OtherOpen(..)
                        | CommitTarget::OtherRevert(..)
                        | CommitTarget::OtherStage(..)
                        | CommitTarget::OtherGroupStage(..)
                        | CommitTarget::OtherGroupRevert(..)
                        | CommitTarget::OtherDirRevert(_)
                        | CommitTarget::OtherDirStage(..)
                )
                | Hover::Diff(
                    DiffTarget::Combined
                        | DiffTarget::Previous
                        | DiffTarget::Next
                        | DiffTarget::PreviousFile
                        | DiffTarget::NextFile
                        | DiffTarget::OpenFile
                        | DiffTarget::ImageZoom
                        | DiffTarget::Blame(..)
                        | DiffTarget::Layout
                        | DiffTarget::Collapse
                        | DiffTarget::FilesToggle
                        | DiffTarget::FilesLayout
                        | DiffTarget::FilesFoldAll
                        | DiffTarget::File(_)
                        | DiffTarget::Revert(_)
                        | DiffTarget::Include(_)
                        | DiffTarget::IncludeLine(..)
                )
                | Hover::Merge(
                    git::merge::MergeTarget::Previous
                        | git::merge::MergeTarget::Next
                        | git::merge::MergeTarget::BlameCell(..)
                )
                | Hover::LatexStatus
                | Hover::LatexProblem(_)
                | Hover::LspDiagnostic(_)
        )
    }
}
