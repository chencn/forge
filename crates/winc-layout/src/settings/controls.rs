//! 设置各行控件的几何：控件在行中的位置、步进器的各部分、主题缩略图。

use super::*;

impl Setting {
    /// 是否为填写的文本（程序路径、列表、接口地址、模型名、密钥）：没有可选的菜单，始终绘制为
    /// 输入框。
    pub fn is_text_field(self) -> bool {
        matches!(
            self,
            Setting::GitPath
                | Setting::LatexPath
                | Setting::DebugAdapter(_)
                | Setting::TerminalStartFolder
                | Setting::EditorRulers
                | Setting::WordSeparators
                | Setting::FilesExclude
                | Setting::AiHeader(_)
                | Setting::GithubToken
                | Setting::RemoteServerDir
                | Setting::RemoteEnv(_)
                | Setting::HostServerDir
                | Setting::HostEnv(_)
        ) || matches!(
            self,
            Setting::PluginValue(
                _,
                _,
                winc_config::plugin::SettingType::String
                    | winc_config::plugin::SettingType::Number
                    | winc_config::plugin::SettingType::Secret
            )
        ) || self.is_plugin_path()
            || self.is_ai_text()
            || self.is_markdown_image()
    }

    /// 是否为照原样保存在配置中、提交时不做检查的文本设置。
    pub fn is_plain_text(self) -> bool {
        self.is_ai_text()
            || self.is_markdown_image()
            || matches!(self, Setting::TerminalStartFolder | Setting::WordSeparators)
    }

    /// 是否为插件的文件或文件夹设置：输入框右端带「浏览」按钮。
    pub fn is_plugin_path(self) -> bool {
        matches!(
            self,
            Setting::PluginValue(
                _,
                _,
                winc_config::plugin::SettingType::File | winc_config::plugin::SettingType::Folder
            )
        )
    }

    /// 是否为粘贴的图片在 Markdown 文件旁保存的位置：目录或文件名。
    pub fn is_markdown_image(self) -> bool {
        matches!(
            self,
            Setting::MarkdownImageFolder | Setting::MarkdownImageName
        )
    }

    /// 是否为「请求头」一组中填写的一行：某个请求头，或「添加请求头…」。
    pub fn is_ai_header(self) -> bool {
        matches!(self, Setting::AiHeader(_) | Setting::AddAiHeader)
    }

    /// 是否为远程默认或当前主机的文本/环境变量设置：默认服务程序目录、全局远端环境变量、
    /// 主机默认 shell、主机服务程序目录、主机环境变量，或「添加变量…」。
    pub fn is_host_setting(self) -> bool {
        matches!(
            self,
            Setting::RemoteServerDir
                | Setting::RemoteEnv(_)
                | Setting::AddRemoteEnv
                | Setting::HostShell
                | Setting::HostServerDir
                | Setting::HostEnv(_)
                | Setting::AddHostEnv
        )
    }

    /// 是否为调用模型的一项文本设置：接口地址、模型名、推理强度或密钥。
    pub fn is_ai_text(self) -> bool {
        matches!(
            self,
            Setting::AiBaseUrl | Setting::AiModel | Setting::AiReasoningEffort | Setting::AiApiKey
        )
    }
}

impl Setting {
    /// 返回设置项右侧的控件种类。
    pub fn control(self) -> SettingControl {
        match self {
            Setting::PluginValue(_, _, kind) => match kind {
                winc_config::plugin::SettingType::Boolean => SettingControl::Switch,
                winc_config::plugin::SettingType::Choice => SettingControl::Choice,
                winc_config::plugin::SettingType::Flags => SettingControl::Checks,
                _ => SettingControl::Command,
            },
            Setting::EditorFont
            | Setting::UiFont
            | Setting::TerminalFont
            | Setting::MarkdownFont => SettingControl::Font,
            Setting::EditorSize
            | Setting::EditorLineHeight
            | Setting::EditorFontWeight
            | Setting::UiSize
            | Setting::FontWeight
            | Setting::BackgroundOpacity
            | Setting::TerminalSize
            | Setting::TerminalLineHeight
            | Setting::TerminalFontWeight
            | Setting::MarkdownSize
            | Setting::TabWidth
            | Setting::MaxTabs
            | Setting::GitScanDepth
            | Setting::LspInitializeTimeout
            | Setting::AiTimeout => SettingControl::Stepper,
            Setting::Theme => SettingControl::Themes,
            Setting::LightTheme | Setting::DarkTheme => SettingControl::ThemeList,
            Setting::AppIcon => SettingControl::AppIcons,
            Setting::SystemTitleBar
            | Setting::HotExit
            | Setting::CloseWithoutSaving
            | Setting::ConfirmClose
            | Setting::QuitOnLastWindowClose
            | Setting::CloseWhenEmpty
            | Setting::RestoreFolder
            | Setting::RecordRecentFolders
            | Setting::RecordRecentFiles
            | Setting::DetectLanguageOnPaste
            | Setting::DragAndDrop
            | Setting::AutoPair(_)
            | Setting::CompactFolders
            | Setting::TreeDetails
            | Setting::TreeStickyScroll
            | Setting::TreeIndentGuides
            | Setting::ExpandLongNames
            | Setting::AutoReveal
            | Setting::ConfirmDragAndDrop
            | Setting::PreviewOnClick
            | Setting::StickyScroll
            | Setting::VimMode
            | Setting::VimFindBar
            | Setting::VimRelativeNumber
            | Setting::VimYankHighlight
            | Setting::InsertSpaces
            | Setting::WordWrap
            | Setting::AlignColumns
            | Setting::WholeLines
            | Setting::Minimap
            | Setting::UnsavedChanges
            | Setting::RenderLineEndings
            | Setting::RenderControlCharacters
            | Setting::ColorDecorators
            | Setting::InlineDiagnostics
            | Setting::HoverAbove
            | Setting::PreviewImagesOnHover
            | Setting::BracketColorization
            | Setting::HighlightActiveBracketPair
            | Setting::CursorBlinking
            | Setting::EditorLigatures
            | Setting::ItalicComments
            | Setting::WheelZoom
            | Setting::HttpResponseBeside
            | Setting::Outline
            | Setting::LineNumbers
            | Setting::DiffInline
            | Setting::DiffCollapse
            | Setting::DiffIndentHeuristic
            | Setting::StatusBar
            | Setting::FullTabNames
            | Setting::CloseTabOnDoubleClick
            | Setting::RenameOnTabClick
            | Setting::NewFileOnDoubleClick
            | Setting::RestoreWindow
            | Setting::OpenFilesInNewWindow
            | Setting::Animations
            | Setting::SmoothScrolling
            | Setting::RemoteImages
            | Setting::MarkdownFitTables
            | Setting::MarkdownLineNumbers
            | Setting::MarkdownStrictBreaks
            | Setting::MarkdownFrontVertical
            | Setting::MarkdownOutline
            | Setting::MarkdownNumberHeadings
            | Setting::MarkdownDrag
            | Setting::MarkdownShortcuts
            | Setting::MarkdownFocus
            | Setting::LatexFocus
            | Setting::MarkdownTypewriter
            | Setting::MarkdownSelectionToolbar
            | Setting::CheckUpdates
            | Setting::AiVerifyCertificate
            | Setting::TrimTrailingWhitespace
            | Setting::InsertFinalNewline
            | Setting::FormatOnSave
            | Setting::FixOnSave
            | Setting::LspAutoStart
            | Setting::LspInlayHints
            | Setting::LspProblems
            | Setting::GitModule
            | Setting::ProxyGit
            | Setting::ProxyAi
            | Setting::GitConfirmPush
            | Setting::GitRememberCredentials
            | Setting::GitTrustAllRepositories
            | Setting::GitInlineBlame
            | Setting::GitCommitHistory
            | Setting::GitLineCounts
            | Setting::GitAutoFetch
            | Setting::GitLogAllBranches
            | Setting::GitTree
            | Setting::GitStagingArea
            | Setting::GitConfirmCommitAll
            | Setting::GitCombinedDiff
            | Setting::GitGenerateCommitMessage
            | Setting::ExplorerMenu
            | Setting::FileAssociations
            | Setting::TerminalModule
            | Setting::RemoteModule
            | Setting::LspModule
            | Setting::PluginsModule
            | Setting::DebugModule
            | Setting::PluginCheckUpdates
            | Setting::Plugin(_)
            | Setting::PluginHeader(_)
            | Setting::RemoteRememberPasswords
            | Setting::RemoteGitIdentity
            | Setting::TerminalCursorBlinking
            | Setting::TerminalCopyOnSelect
            | Setting::TerminalConfirmClose
            | Setting::TerminalRestoreSession
            | Setting::TerminalRestoreOutput
            | Setting::TerminalPrompt
            | Setting::TerminalGitEditor
            | Setting::TerminalShellIntegration
            | Setting::TerminalMarkErrors
            | Setting::TerminalApplicationPriority => SettingControl::Switch,
            Setting::FormatCommand(_)
            | Setting::FixCommand(_)
            | Setting::LspCommand(..)
            | Setting::TerminalShell
            | Setting::Proxy
            | Setting::GitPath
            | Setting::LatexPath
            | Setting::DebugAdapter(_)
            | Setting::MarkdownImageFolder
            | Setting::MarkdownImageName
            | Setting::TerminalStartFolder
            | Setting::EditorRulers
            | Setting::WordSeparators
            | Setting::FilesExclude
            | Setting::AiBaseUrl
            | Setting::AiModel
            | Setting::AiReasoningEffort
            | Setting::AiApiKey
            | Setting::GithubToken
            | Setting::AiHeader(_)
            | Setting::RemoteServerDir
            | Setting::RemoteEnv(_)
            | Setting::HostShell
            | Setting::HostServerDir
            | Setting::HostEnv(_) => SettingControl::Command,
            Setting::SkipOnSave
            | Setting::Language
            | Setting::BackgroundImage
            | Setting::BackgroundFit
            | Setting::TextWidth
            | Setting::SplitPreviewPosition
            | Setting::OutlinePosition
            | Setting::DefaultLanguage
            | Setting::Zoom
            | Setting::RenderWhitespace
            | Setting::BracketGuides
            | Setting::BracketGuidesHorizontal
            | Setting::VimClipboard
            | Setting::VimKey(_)
            | Setting::TerminalPosition
            | Setting::TerminalTabPosition
            | Setting::TerminalOptionAsMeta
            | Setting::OpenFolderInNewWindow
            | Setting::DropFolder
            | Setting::TreeSortOrder
            | Setting::FindInFiles
            | Setting::AutoSave
            | Setting::CursorStyle
            | Setting::TerminalCursorStyle
            | Setting::TerminalTheme
            | Setting::SmoothCaret
            | Setting::TerminalRightClick
            | Setting::GitOpenWorktree
            | Setting::GitLogPlacement
            | Setting::GitPullMode
            | Setting::StartupView
            | Setting::CopyPathSeparator
            | Setting::CopyRelativePathSeparator
            | Setting::AiProtocol
            | Setting::AiCommitPrompt
            | Setting::Keymap => SettingControl::Choice,
            Setting::AddLanguage
            | Setting::AddFixLanguage
            | Setting::AddLspLanguage
            | Setting::AddAiHeader
            | Setting::AddRemoteEnv
            | Setting::AddHostEnv
            | Setting::NewTheme(_)
            | Setting::ImportTheme
            | Setting::SaveTheme
            | Setting::ReplaceTheme
            | Setting::CancelTheme
            | Setting::PluginEditInputs(_)
            | Setting::PluginForgetInputs(_)
            | Setting::PluginResetAll(_) => SettingControl::Action,
            Setting::PluginsEmpty
            | Setting::CommunityStatus
            | Setting::PluginRememberedEmpty(_)
            | Setting::PluginRememberedValue(..)
            | Setting::PluginActions(_)
            | Setting::PluginBreadcrumb
            | Setting::PluginReset(..)
            | Setting::PluginDetails(_)
            | Setting::PluginProvides(_)
            | Setting::PluginGlobalScope
            | Setting::PluginKeysNote(_)
            | Setting::PluginShownNote
            | Setting::PluginKey(..)
            | Setting::PluginProject
            | Setting::PluginProblem(..)
            | Setting::PluginRequired(..)
            | Setting::PluginShown(..) => SettingControl::Search,
            Setting::KeySearch | Setting::PluginSearch => SettingControl::Search,
            Setting::Version => SettingControl::Product,
            Setting::ThemePreview => SettingControl::Preview,
            Setting::ReleaseNotes
            | Setting::Website
            | Setting::Repository
            | Setting::Community
            | Setting::Discord
            | Setting::Sponsor
            | Setting::License => SettingControl::Link,
            Setting::Updates
            | Setting::KeyMatches
            | Setting::InstallPlugin
            | Setting::CommunityLoad
            | Setting::CommunityRefresh
            | Setting::CommunityRetry
            | Setting::PluginUpdateAll
            | Setting::PluginStarter(_)
            | Setting::PluginRun(..)
            | Setting::PluginLog(_)
            | Setting::CommunityPlugin(_) => SettingControl::Button,
            Setting::OpenConfig
            | Setting::DefaultApps
            | Setting::ExportSettings
            | Setting::ImportSettings
            | Setting::GitTrustedRepo(_)
            | Setting::GitClearTrustedRepos => SettingControl::Button,
        }
    }
}

/// 设置项右边的控件种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingControl {
    /// 字体名输入框。
    Font,
    /// 加减数值。
    Stepper,
    /// 外观（跟随系统、浅色、深色）的缩略图，在名称右边。
    Themes,
    /// 一排主题缩略图，在名称下面。
    ThemeList,
    /// 应用图标的各个款式，在名称下面。
    AppIcons,
    /// 开关。
    Switch,
    /// 默认 shell、代理及工具命令的菜单，选择自定义项后显示输入框。
    Command,
    /// 组下方的文字按钮（「添加语言…」）。
    Action,
    /// 点击后弹出菜单的值，显示当前选择（如「语言」「排除的语言」）。
    Choice,
    /// 「快捷键」页的搜索框；不按设置行排列，整页单独布局（[`KeysLayout`]）。
    Search,
    /// 「关于」页顶部的产品信息：图标、名称和版本号，水平居中，没有左侧的名称；点击版本号复制
    /// （见 [`ProductParts`]）。
    Product,
    /// 只读的主题配色预览。
    Preview,
    /// 右侧一段链接文字，后跟外链箭头；点击后在浏览器中打开。
    Link,
    /// 右侧的按钮（「检查更新」）。
    Button,
    /// 插件多选设置的一列勾选框，在名称右边，每个选项一行。
    Checks,
}

/// 布局中要量宽度的文字，决定测量所用的字号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsText {
    /// 设置项名称下方的说明，用界面小字号。
    Description,
    /// 组下方文字按钮的标签，用界面正文字号。
    Label,
}

/// 组下方的文字按钮（如「添加语言…」）：标签和标签前是否有加号。
pub struct ActionButton {
    /// 按钮上的文字。
    pub label: &'static str,
    /// 标签前是否画加号：主题的保存、替换、取消三个按钮没有。
    pub plus: bool,
}

impl ActionButton {
    /// 加号的边长（逻辑像素），中心距按钮左边 [`SETTINGS_INSET`]。
    pub const PLUS: f32 = 9.0;

    /// 返回设置项 `setting` 的按钮；导入主题时「保存」写作「保存副本」。
    pub fn new(setting: Setting, listed: &Listed) -> Self {
        let label = if setting == Setting::SaveTheme && listed.theme_import == Some(true) {
            t!("theme-import-copy")
        } else {
            setting.label()
        };
        let plus = !matches!(
            setting,
            Setting::SaveTheme
                | Setting::ReplaceTheme
                | Setting::CancelTheme
                | Setting::PluginEditInputs(_)
                | Setting::PluginForgetInputs(_)
                | Setting::PluginResetAll(_)
        );
        Self { label, plus }
    }

    /// 标签左端到按钮左边的距离（逻辑像素）：有加号时让出加号和 7.5 的间距。
    pub fn text_inset(&self) -> f32 {
        if self.plus {
            SETTINGS_INSET + Self::PLUS / 2.0 + 7.5
        } else {
            SETTINGS_INSET
        }
    }

    /// 宽度为 `text_w` 的标签所需的按钮宽度，不小于 [`SETTINGS_LINK_MIN_W`]，不超过组宽 `group_w`。
    pub(super) fn width(&self, text_w: f32, group_w: f32) -> f32 {
        (self.text_inset() + text_w.ceil() + SETTINGS_INSET)
            .max(SETTINGS_LINK_MIN_W)
            .min(group_w)
    }
}

/// 返回社区插件详情操作栏中主按钮右侧的「⋯」菜单按钮位置。
pub fn plugin_menu_rect(control: Rect) -> Rect {
    Rect::new(
        control.right() + 6.0,
        control.y + (control.h - SETTINGS_CONTROL_H) / 2.0,
        SETTINGS_CONTROL_H,
        SETTINGS_CONTROL_H,
    )
}

/// 返回字体输入框 `control` 右端下拉按钮的位置。
pub fn font_menu_button(control: Rect) -> Rect {
    const WIDTH: f32 = 26.0;
    Rect::new(control.right() - WIDTH, control.y, WIDTH, control.h)
}

/// 返回模式分段控件的宽度：各段加上段间距和底槽的内边距。
pub(super) fn segmented_width() -> f32 {
    let n = SETTINGS_SEGMENT_W.len() as f32;
    let w: f32 = SETTINGS_SEGMENT_W.iter().sum();
    w + (n - 1.0) * SEGMENT_SPACING + 4.0
}

/// 返回一行中控件的位置：靠右、垂直居中；主题缩略图占满控件区的高度。
pub(super) fn control_rect(setting: Setting, row: Rect, editing: bool) -> Rect {
    let (w, h) = match setting.control() {
        // 「添加请求头…」「添加变量…」输入时排在组内，换成与命令同宽的输入框。
        SettingControl::Action
            if editing
                && matches!(
                    setting,
                    Setting::AddAiHeader | Setting::AddRemoteEnv | Setting::AddHostEnv
                ) =>
        {
            (SETTINGS_COMMAND_W, SETTINGS_CONTROL_H)
        }
        // 整行都可点击。
        SettingControl::Action | SettingControl::Search => return row,
        // 与「外观」页同一组的模式分段控件同宽。
        SettingControl::Font => (segmented_width(), SETTINGS_CONTROL_H),
        SettingControl::Choice if setting == Setting::Language => {
            (segmented_width(), SETTINGS_CONTROL_H)
        }
        // 需要填写参数或地址的命令项在编辑时换成较宽的输入框。
        SettingControl::Command
            if editing
                && matches!(
                    setting,
                    Setting::FormatCommand(_)
                        | Setting::FixCommand(_)
                        | Setting::LspCommand(..)
                        | Setting::DebugAdapter(_)
                        | Setting::Proxy
                ) =>
        {
            (SETTINGS_COMMAND_W, SETTINGS_CONTROL_H)
        }
        SettingControl::Command | SettingControl::Choice | SettingControl::Link => {
            (SETTINGS_CHOICE_W, SETTINGS_CONTROL_H)
        }
        // 产品信息铺满整行。
        SettingControl::Product | SettingControl::Preview => return row,
        SettingControl::Checks => return plugins::checks_rect(row),
        SettingControl::Button if setting == Setting::CommunityRefresh => {
            (SETTINGS_CONTROL_H, SETTINGS_CONTROL_H)
        }
        SettingControl::Button if setting == Setting::CommunityLoad => {
            (SETTINGS_CHOICE_W, SETTINGS_CONTROL_H)
        }
        SettingControl::Button
            if matches!(
                setting,
                Setting::CommunityPlugin(_) | Setting::PluginLog(_) | Setting::PluginRun(..)
            ) =>
        {
            (76.0, SETTINGS_CONTROL_H)
        }
        SettingControl::Button => (SETTINGS_BUTTON_W, SETTINGS_CONTROL_H),
        SettingControl::Switch => (SETTINGS_SWITCH_W, SETTINGS_SWITCH_H),
        SettingControl::Stepper => (SETTINGS_STEP_W * 2.0 + SETTINGS_VALUE_W, SETTINGS_CONTROL_H),
        // 没有名称（组标题就是名称），缩略图排满整行。
        SettingControl::ThemeList => {
            return row.inset(SETTINGS_INSET, THEME_GRID_PAD);
        }
        SettingControl::AppIcons => {
            return row.inset(SETTINGS_INSET, ICON_GRID_PAD);
        }
        SettingControl::Themes => (segmented_width(), SETTINGS_CONTROL_H),
    };
    // 控件宽度不超过行宽减去左右内边距，并给左侧名称至少留出 80 像素。
    let w = w.min((row.w - SETTINGS_INSET * 2.0 - 80.0).max(0.0));
    // 可见内容的右缘对齐组内分隔线的右端：文字、图标类控件的底色向外多出内边距。
    let pad = match setting.control() {
        SettingControl::Choice | SettingControl::Link | SettingControl::Stepper => {
            SETTINGS_GLYPH_PAD
        }
        SettingControl::Font | SettingControl::Command if !editing => SETTINGS_GLYPH_PAD,
        // 已安装插件行和插件设置页标题行的开关左移，行末留给操作菜单「⋯」。
        _ if matches!(setting, Setting::Plugin(_) | Setting::PluginHeader(_)) => {
            -(SETTINGS_CONTROL_H + SETTINGS_INSET)
        }
        _ => 0.0,
    };
    Rect::new(
        row.right() - SETTINGS_INSET + pad - w,
        row.y + (row.h - h) / 2.0,
        w,
        h,
    )
}

/// 加减控件：左右两个按钮，中间是数值。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StepperParts {
    /// 左侧的减号按钮。
    pub minus: Rect,
    /// 中间显示数值的区域。
    pub value: Rect,
    /// 右侧的加号按钮。
    pub plus: Rect,
}

impl StepperParts {
    /// 根据控件的矩形 `control` 计算减号、数值和加号的位置。
    pub fn new(control: Rect) -> StepperParts {
        let minus = Rect::new(control.x, control.y, SETTINGS_STEP_W, control.h);
        let plus = Rect::new(
            control.right() - SETTINGS_STEP_W,
            control.y,
            SETTINGS_STEP_W,
            control.h,
        );
        let value = Rect::new(
            minus.right(),
            control.y,
            (plus.x - minus.right()).max(0.0),
            control.h,
        );
        StepperParts { minus, value, plus }
    }
}

/// 主题缩略图每排几张。
///
/// 浅色、深色两组用同一个格子，上下两组的缩略图对齐。
pub const THEME_COLUMNS: usize = 4;
/// 主题缩略图之间横竖的间距（逻辑像素）：留出能分清两张缩略图的缝，同时保证一行
/// 装得下 `THEME_COLUMNS` 张。
pub(super) const THEME_GRID_GAP: f32 = 14.0;
/// 主题缩略图和组上下边的距离（逻辑像素）：与行内控件的 `SETTINGS_INSET` 相仿，组的上沿不贴
/// 住缩略图。
pub(super) const THEME_GRID_PAD: f32 = 14.0;
/// 缩略图下面一行名称的高度（逻辑像素，含与缩略图之间的空）：够放下一行说明文字。
const THEME_NAME_H: f32 = 24.0;

/// 宽 `width` 的格子里一张主题缩略图（连同下方的名称）的宽和高；缩略图是 16∶10。
pub(super) fn theme_tile_size(width: f32) -> (f32, f32) {
    let columns = THEME_COLUMNS as f32;
    let w = ((width - (columns - 1.0) * THEME_GRID_GAP) / columns).floor();
    (w, (w * 0.625).round() + THEME_NAME_H)
}

/// 宽 `width` 的格子排下 `count` 张主题缩略图时整组的高度（逻辑像素），含上下的留白。
pub(super) fn theme_grid_height(count: usize, width: f32) -> f32 {
    let rows = count.div_ceil(THEME_COLUMNS) as f32;
    let tile = theme_tile_size(width);
    rows * tile.1 + (rows - 1.0) * THEME_GRID_GAP + THEME_GRID_PAD * 2.0
}

/// 返回主题一行中 `(x, y)` 处的缩略图。
pub(super) fn theme_part(
    row: &SettingRow,
    themes: &Themes,
    x: f32,
    y: f32,
) -> Option<SettingsPart> {
    let dark = row.setting == Setting::DarkTheme;
    (0..themes.list(dark).len())
        .find(|&i| theme_tile(row.control, i).contains(x, y))
        .map(|i| SettingsPart::NamedTheme(dark, i))
}

/// 返回主题格子 `control` 里第 `index` 张缩略图（从 0 起，连同下方一行名称）占的区域。
pub fn theme_tile(control: Rect, index: usize) -> Rect {
    let (w, h) = theme_tile_size(control.w);
    let col = (index % THEME_COLUMNS) as f32;
    let row = (index / THEME_COLUMNS) as f32;
    Rect::new(
        control.x + col * (w + THEME_GRID_GAP),
        control.y + row * (h + THEME_GRID_GAP),
        w,
        h,
    )
}

/// 返回缩略图本身（不含名称）的区域，位于 `tile` 的上部。
pub fn theme_thumb(tile: Rect) -> Rect {
    Rect::new(tile.x, tile.y, tile.w, tile.h - THEME_NAME_H)
}

/// 应用图标缩略图的边长（逻辑像素），含图标四周的透明边。
const ICON_THUMB: f32 = 60.0;
/// 应用图标 SVG 中底板四周的透明边占边长的比例（52 / 1024）。
pub const ICON_MARGIN: f32 = 52.0 / 1024.0;
/// 应用图标下面一行名称的高度（逻辑像素，含与图标之间的空）。
const ICON_NAME_H: f32 = 22.0;
/// 应用图标两排之间的间距（逻辑像素）。
const ICON_ROW_GAP: f32 = 8.0;
/// 应用图标一组上下的留白（逻辑像素）。
const ICON_GRID_PAD: f32 = 12.0;

/// 应用图标全部款式排成每排 [`THEME_COLUMNS`] 个时整组的高度（逻辑像素），含上下的留白。
pub(super) fn icon_grid_height() -> f32 {
    let rows = winc_config::AppIcon::ALL.len().div_ceil(THEME_COLUMNS) as f32;
    rows * (ICON_THUMB + ICON_NAME_H) + (rows - 1.0) * ICON_ROW_GAP + ICON_GRID_PAD * 2.0
}

/// 返回应用图标一行中 `(x, y)` 处的款式。
pub(super) fn icon_part(row: &SettingRow, x: f32, y: f32) -> Option<SettingsPart> {
    winc_config::AppIcon::ALL
        .into_iter()
        .enumerate()
        .find(|&(i, _)| icon_tile(row.control, i).contains(x, y))
        .map(|(_, icon)| SettingsPart::AppIcon(icon))
}

/// 返回应用图标格子 `control` 里第 `index` 个款式（连同下方的名称）占的区域：每排均分，
/// 图标和名称在其中水平居中。
pub fn icon_tile(control: Rect, index: usize) -> Rect {
    let w = (control.w / THEME_COLUMNS as f32).floor();
    let left = ((control.w - w * THEME_COLUMNS as f32) / 2.0).floor();
    let col = (index % THEME_COLUMNS) as f32;
    let row = (index / THEME_COLUMNS) as f32;
    Rect::new(
        control.x + left + col * w,
        control.y + row * (ICON_THUMB + ICON_NAME_H + ICON_ROW_GAP),
        w,
        ICON_THUMB + ICON_NAME_H,
    )
}

/// 返回款式的图标本身（含四周的透明边）的区域：在 `tile` 上部水平居中。
pub fn icon_thumb(tile: Rect) -> Rect {
    Rect::new(
        (tile.x + (tile.w - ICON_THUMB) / 2.0).round(),
        tile.y,
        ICON_THUMB,
        ICON_THUMB,
    )
}

/// 返回「模式」分段控件 `control` 里第 `index` 段的区域；底槽四周留 2 像素，相邻两段隔
/// `SEGMENT_SPACING`。
///
/// # Panics
///
/// `index` 不小于 3（即超出 `SETTINGS_SEGMENT_W` 的长度）时 panic。
pub fn theme_segment(control: Rect, index: usize) -> Rect {
    let before: f32 = SETTINGS_SEGMENT_W[..index].iter().sum();
    Rect::new(
        control.x + 2.0 + before + index as f32 * SEGMENT_SPACING,
        control.y + 2.0,
        SETTINGS_SEGMENT_W[index],
        control.h - 4.0,
    )
}

/// 返回一行中说明文字可用的宽度（逻辑像素）：从名称的左缘到控件左侧，留出 16 的间隔。
pub fn description_room(row: Rect, control: Rect) -> f32 {
    (control.x - row.x - SETTINGS_INSET - 16.0).max(0.0)
}

/// 把 `setting` 的说明 `text` 按宽度 `room` 折成多行，最多 [`SETTINGS_DESC_LINES`] 行。
/// 放不下时最后一行是剩下的全部文字，由绘制时在末尾截短。
///
/// 「软件更新」一行下方是单行的更新状态，不折行。
pub fn description_lines<'a>(
    setting: Setting,
    text: &'a str,
    room: f32,
    measure: &mut dyn FnMut(&str) -> f32,
) -> Vec<&'a str> {
    if setting == Setting::Updates {
        return vec![text];
    }
    let mut lines = crate::wrap_text(text, room, measure);
    if lines.len() > SETTINGS_DESC_LINES {
        // 各行都是 `text` 的子串：最后一行从它在 `text` 中的位置一直取到末尾。
        let start = lines[SETTINGS_DESC_LINES - 1].as_ptr() as usize - text.as_ptr() as usize;
        lines.truncate(SETTINGS_DESC_LINES - 1);
        lines.push(&text[start..]);
    }
    lines
}

/// 返回一行的高度。
///
/// 格式化命令行在名称下方显示所用的命令，因此总是两行高。写说明的行按说明折成的行数加高
/// （见 [`description_lines`]）。主题一行是几排缩略图，高度按主题个数和组宽算。
///
/// `row` 给出该行的横向位置和宽度，`editing` 为该行是否正在输入，`described` 为所在的组是否写
/// 说明，`measure` 量说明文字的宽度。
pub(super) fn row_height(
    setting: Setting,
    (row, editing, described): (Rect, bool, bool),
    themes: &Themes,
    measure: &mut dyn FnMut(&str) -> f32,
) -> f32 {
    match setting.control() {
        SettingControl::ThemeList => {
            let count = themes.list(setting == Setting::DarkTheme).len();
            theme_grid_height(count, (row.w - SETTINGS_INSET * 2.0).max(0.0))
        }
        SettingControl::AppIcons => icon_grid_height(),
        SettingControl::Command
            if !matches!(setting, Setting::TerminalShell | Setting::HostShell)
                && !setting.is_text_field() =>
        {
            SETTINGS_ROW_TALL
        }
        SettingControl::Preview => 104.0,
        SettingControl::Product => SETTINGS_PRODUCT_H,
        _ => match setting.description().filter(|_| described) {
            Some(text) => {
                let room = description_room(row, control_rect(setting, row, editing));
                let lines = description_lines(setting, &text, room, measure).len();
                SETTINGS_ROW_TALL + lines.saturating_sub(1) as f32 * SETTINGS_DESC_LINE
            }
            None => SETTINGS_ROW,
        },
    }
}
