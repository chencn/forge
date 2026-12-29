//! 用户配置和项目配置：读入、校验、写回，以及配置文件的位置。
//!
//! 每一项设置的键名和读写规则由 `fields` 模块给出。

mod auto_pairs;
mod completion;
pub use completion::ConfigFile;
use completion::Hint;
mod display;
mod edit;
mod fields;
pub use edit::{Backup, CommandConflict, Saved, move_server_options, server_settings_span};
mod plugins;
mod proxy;
mod remote_host;
mod transfer;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::files::{config_dir, write_atomic, write_private};
use crate::json::{self, Json};
use crate::{
    ConfigProblem,
    problem::{self, Problems},
};
use fields::*;
use winc_i18n::{LocaleChoice, t};

pub use auto_pairs::{AutoPair, AutoPairs};
pub use display::{
    BackgroundFit, BracketGuides, CursorStyle, RenderWhitespace, SmoothCaret, SplitPosition,
    TextWidth,
};
pub use fields::add_settings_sections;
pub use plugins::plugins_dir;
pub use remote_host::{ForwardPort, RemoteHost};
pub use transfer::{Imported, export_config, import_config};

/// [`Config::format_commands`]、[`Config::fix_commands`] 中表示这种语言不用工具的值，配置文件中
/// 写作 `false`。
pub const NO_TOOL: &str = "";
/// `lsp.select` 中表示使用项目目录中找到的服务器的值。
pub const ENVIRONMENT_SELECT: &str = "environment";

/// 用户配置。
///
/// 每一项都是可选的，`None`（集合类型为空）表示用户没写过，使用默认值。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Config {
    /// 编辑区等宽字体，可以是字体名（如 `Menlo`），也可以是字体文件路径。
    pub editor_font: Option<String>,
    /// 编辑区字号（点）。
    ///
    /// 可用范围见 [`Config::EDITOR_SIZE_RANGE`]。
    pub editor_size: Option<f32>,
    /// 编辑区行高与字号之比；未设置时为 20/13，即 13 号字配 20 像素的行高。
    ///
    /// 行高为字号乘该值后取整到整像素，随字号一同缩放。可用范围见 [`Config::LINE_HEIGHT_RANGE`]。
    pub editor_line_height: Option<f32>,
    /// 编辑区等宽文字的字重，默认为 400，与界面字重无关；终端未设置 `terminal.fontWeight` 时
    /// 同样使用该字重。
    ///
    /// 可用范围见 [`Config::FONT_WEIGHT_RANGE`]。
    pub editor_font_weight: Option<u16>,
    /// 字体支持时把 `->`、`===` 等相邻的符号画成连写的字形，默认为否。
    pub editor_font_ligatures: Option<bool>,
    /// 编辑区等宽文字启用的 OpenType 字体特性（如 `ss01, zero, -calt, cv01=2`）；
    /// 终端未设置 `terminal.fontFeatures` 时同样继承此设置。
    pub editor_font_features: Option<String>,
    /// 代码注释是否使用斜体，默认为是。
    pub editor_italic_comments: Option<bool>,
    /// 按住 Ctrl（macOS 为 ⌘）滚动滚轮时是否缩放编辑区、终端、Markdown 预览、PDF 和图片，
    /// 默认为是。关闭后按住修饰键滚动仍是滚动。
    pub wheel_zoom: Option<bool>,
    /// 发送 `.http` 请求后是否把响应显示在请求文件旁边的窗格里（没有分屏时向右拆分），默认为否，
    /// 响应在当前窗格的标签中显示。
    pub http_split_response: Option<bool>,
    /// 单击定义、实现、用法等位置浮窗中的一项时是否在旁边的窗格打开，默认为是。
    pub open_places_beside: Option<bool>,
    /// 前台窗格最多同时打开的标签数；超出时关闭最久没有使用的、没有未保存修改且未固定的标签。
    /// 0 或未设置为不限制。可用范围见 [`Config::MAX_TABS_RANGE`]。
    pub max_tabs: Option<usize>,
    /// 界面字体（文件树、标签、状态栏）。
    pub ui_font: Option<String>,
    /// 界面字号（点）。
    ///
    /// 可用范围见 [`Config::UI_SIZE_RANGE`]。
    pub ui_size: Option<f32>,
    /// 界面缩放（百分比）：整个窗口（界面、编辑区和终端）按此比例放大或缩小，叠加在系统的
    /// 显示缩放之上。
    ///
    /// 可用范围见 [`Config::ZOOM_RANGE`]。
    pub ui_zoom: Option<u16>,
    /// 界面文字的字重，默认为 400（各字体自身的字重）；范围见 [`Config::FONT_WEIGHT_RANGE`]。
    /// 编辑区和终端的字重分别由 `editor.fontWeight`、`terminal.fontWeight` 设置。
    pub ui_font_weight: Option<u16>,
    /// 窗口背景图片的路径；没写时没有背景图。
    pub ui_background_image: Option<String>,
    /// 背景图片在底色之上的不透明度（百分比），默认为 15；范围见
    /// [`Config::BACKGROUND_OPACITY_RANGE`]。
    pub ui_background_opacity: Option<f32>,
    /// 背景图片的显示方式，默认为填充。
    pub ui_background_fit: Option<BackgroundFit>,
    /// 是否用系统的标题栏（配置中的 `"titleBarStyle": "native"`）。
    ///
    /// 写成 `"custom"` 或没写时，窗口按钮在应用顶栏中绘制。只影响 macOS 以外的平台。
    pub ui_native_title_bar: Option<bool>,
    /// 是否播放界面的过渡动画（面板、弹出层、列表的变化）。
    ///
    /// 没写时跟随系统的「减弱动态效果」设置；系统没有该设置或未读取时为是。
    pub ui_animations: Option<bool>,
    /// 制表符的显示宽度（空格数）；文件用制表符缩进时，也是每级缩进的宽度。
    ///
    /// 空格缩进的宽度不取此值，按文件内容判断，判断不出时用语言的默认缩进。
    ///
    /// 可用范围见 [`Config::TAB_WIDTH_RANGE`]。
    pub tab_width: Option<usize>,
    /// 按 Tab 键缩进时是否使用空格替代制表符（`editor.insertSpaces`）；未设置时按语言默认值。
    pub insert_spaces: Option<bool>,
    /// 什么时候自动保存修改，默认不保存。
    pub auto_save: Option<AutoSave>,
    /// 热退出：退出时不逐个询问是否保存，未保存的内容在下次启动时恢复，默认为开。
    pub hot_exit: Option<bool>,
    /// 关闭标签时是否不询问保存、直接放弃未保存的修改，默认为否。不影响退出和关闭窗口。
    pub close_without_saving: Option<bool>,
    /// 关闭窗口或退出前是否先确认，默认为否。
    pub confirm_close: Option<bool>,
    /// macOS 上关闭最后一个窗口时是否退出应用，默认为否（应用留在程序坞中）；其他平台上关闭
    /// 最后一个窗口总是退出。
    pub quit_on_last_window_close: Option<bool>,
    /// 没有打开目录的窗口在关闭最后一个标签后是否随之关闭，默认为否（回到开始页）。打开了目录的
    /// 窗口不受影响。
    pub close_when_empty: Option<bool>,
    /// 启动时打开上次退出时打开的目录和标签，没有打开目录时恢复当时的文件标签，默认为开。
    ///
    /// 关闭后每次启动都显示开始页；命令行指定了目录或文件时仍然打开。
    pub restore_folder: Option<bool>,
    /// 启动或新建窗口且无可恢复的目录和标签时打开的页面，默认为开始页。
    pub startup_view: Option<StartupView>,
    /// 打开的目录是否记入最近列表，默认为是。
    ///
    /// 关闭后打开目录不再加入最近列表，已有的记录保留。上次的目录、现场和别名仍然记下，
    /// 启动时的恢复不受影响。
    pub record_recent_folders: Option<bool>,
    /// 打开的文件是否记入最近列表，默认为是。关闭后打开文件不再加入最近列表，已有的记录保留。
    pub record_recent_files: Option<bool>,
    /// 新建的未命名文件的语言（语言的标识，如 `markdown`）；未设置时为纯文本。
    pub default_language: Option<String>,
    /// 扩展名所用的语言（`editor.extensionLanguages`）：扩展名（小写，不带点）→ 语言的标识。
    /// 优先于内置规则对同一扩展名的识别。
    pub extension_languages: BTreeMap<String, String>,
    /// 向空的未命名纯文本文档粘贴时是否按内容识别语言，默认为是。
    pub detect_language_on_paste: Option<bool>,
    /// 是否可以拖动选中的文字来移动或复制（`editor.dragAndDrop`），默认为是。
    pub drag_and_drop: Option<bool>,
    /// 按字符组控制括号和引号的自动配对。
    pub auto_pairs: AutoPairs,
    /// 把目录拖进已打开目录的窗口时怎样处理，默认每次询问。
    pub drop_folder: Option<FolderDrop>,
    /// 「在文件中查找」打开在哪里；没写时按键位方案：`idea` 为对话框，否则为侧栏。
    pub find_in_files: Option<SearchStyle>,
    /// 已经打开了目录的窗口里再打开另一个目录时，`true` 在新窗口打开，`false` 在此窗口打开
    /// （替换当前目录）；没写时每次询问。
    ///
    /// 提示框上勾选「不再询问」后写入当时的选择，可在设置中修改或恢复为每次询问。
    pub open_folder_in_new_window: Option<bool>,
    /// 从窗口外（系统、命令行、「打开」面板）打开不在任何窗口目录中的文件时，是否不加入当前
    /// 窗口，改在没有打开目录的窗口或新窗口中打开，默认为否。在某个窗口目录中的文件总是在该窗口
    /// 打开。
    pub open_files_in_new_window: Option<bool>,
    /// 滚动时，把已滚出可视区域的函数、类、标题的开头行固定在编辑区顶部，默认为开。
    pub sticky_scroll: Option<bool>,
    /// 自动换行：按编辑区宽度把长行断开显示（不修改文件），默认为否。
    pub word_wrap: Option<bool>,
    /// CSV、TSV 按列对齐显示（不修改文件），默认为开；关闭时按原文排布，仍按列着色。
    pub align_columns: Option<bool>,
    /// 超长行显示全部内容，而不是只显示开头的一部分，默认为否。
    pub whole_lines: Option<bool>,
    /// 在编辑区右侧显示缩略图，默认为否。
    pub minimap: Option<bool>,
    /// 在行号栏标出未保存的修改（与已保存的版本比较），默认为否；文件在 Git 仓库的 `HEAD` 中
    /// 时以 Git 的改动标记为准。
    pub mark_unsaved_changes: Option<bool>,
    /// 鼠标滚轮每滚一格平滑地滑到位，而不是立即跳到，默认为是。
    pub smooth_scrolling: Option<bool>,
    /// 鼠标滚轮每格滚动距离的倍数，默认为 1。
    pub mouse_wheel_scroll_sensitivity: Option<f32>,
    /// 光标移动时滑到新位置的方式，默认为不播放动画。
    pub smooth_caret_movement: Option<SmoothCaret>,
    /// 编辑区和差异视图中光标的形状，默认为竖线；开启 Vim 模式时只用于插入模式。
    pub cursor_style: Option<CursorStyle>,
    /// 编辑区和输入框的光标是否闪烁，默认为是；终端光标由 `terminal_cursor_blinking` 决定。
    pub cursor_blinking: Option<bool>,
    /// 显示大纲（当前文件的函数、类型、标题），默认为是。
    pub outline: Option<bool>,
    /// 大纲的位置：侧栏文件树的下方（默认），或编辑区下方、右侧的辅助栏中的一个标签。配置中
    /// 写作 `editor.outlinePosition`，取值为 `sidebar`、`bottom` 或 `right`。
    pub outline_position: Option<OutlinePosition>,
    /// 何时显示空格和制表符，默认为选中时。
    pub render_whitespace: Option<RenderWhitespace>,
    /// 在行尾标出该行的换行符（LF、CRLF 或 CR），默认为否。
    pub render_line_endings: Option<bool>,
    /// 用标签标出不可见的控制字符（如 VT、FS、STX 等），默认为是。
    pub render_control_characters: Option<bool>,
    /// 在错误和警告所在行的行尾显示说明，并为该行铺一层浅色，默认为否。
    pub inline_diagnostics: Option<bool>,
    /// 悬停说明和诊断卡片优先放在所在行的上方，上方放不下时放在下方，默认为否。
    pub hover_above: Option<bool>,
    /// 指针停在图片路径上时预览本地或工作区中的图片，默认为否。
    pub preview_images_on_hover: Option<bool>,
    /// 在颜色字面量（`#rrggbb`、`rgb()`、`hsl()` 等）之前显示该颜色的色块，默认为是。
    pub color_decorators: Option<bool>,
    /// 显示长行参考线的列：每一项 N 在第 N 列之后（距行首 N 个字符宽处）画一条竖线；为空时不显示。
    ///
    /// 各项的可用范围见 [`Config::RULER_RANGE`]。
    pub editor_rulers: Vec<usize>,
    /// 括号对着色（彩虹括号）：按嵌套层级为配对的括号着色，未配对的括号以错误色标出；默认为是。
    pub bracket_pair_colorization: Option<bool>,
    /// 自定义按词移动与双击选词的分词符集合；未设置或为空时使用内置规则。
    pub word_separators: Option<String>,
    /// 编辑区缩进参考线：`true` 显示全部，`"active"` 只显示光标所在块，`false` 不显示；默认为全部。
    pub indent_guides: Option<BracketGuides>,
    /// 竖向括号对引导线：`false` 不显示，`"active"` 只显示光标所在的括号对，`true` 显示所有
    /// 括号对；默认为不显示。
    pub bracket_pair_guides: Option<BracketGuides>,
    /// 横向括号对引导线：取值同 [`Config::bracket_pair_guides`]，默认为 `"active"`。
    ///
    /// 只在竖向引导线显示时生效：竖向为 `false` 时不绘制任何括号对引导线。
    pub bracket_pair_guides_horizontal: Option<BracketGuides>,
    /// 是否用更深的激活色高亮光标所在的括号对，默认为是。
    pub highlight_active_bracket_pair: Option<bool>,
    /// 差异单栏显示：新旧内容上下排列，默认为否（左右并排）。
    pub diff_inline: Option<bool>,
    /// 并排的差异在每处改动较短的一侧留空，使未更改的行左右始终在同一排，默认为否（只在视口中线
    /// 附近对齐）；单栏显示时不起作用。
    pub diff_align_unchanged: Option<bool>,
    /// 差异中较长的未更改内容折叠为一行，默认为是；关闭后差异打开时就是全部展开的。
    pub diff_collapse_unchanged: Option<bool>,
    /// 差异按缩进启发式切分纯新增/纯删除，默认为是（与 `git diff --indent-heuristic` 一致）。
    pub diff_indent_heuristic: Option<bool>,
    /// 在行号栏显示行号，默认为是；关闭后折叠箭头、书签和改动标记仍然显示。
    pub line_numbers: Option<bool>,
    /// 显示窗口底部的状态栏，默认为是。
    pub status_bar: Option<bool>,
    /// 编辑器的标签按文件名加宽、显示完整的文件名，默认为是；关闭后标签有最大宽度，过长的文件名
    /// 截短。
    pub full_tab_names: Option<bool>,
    /// 在标签栏最左侧显示后退和前进按钮，默认为是。
    pub tab_bar_navigation: Option<bool>,
    /// 在编辑器标签页上显示关闭按钮，默认为是。
    pub tab_action_close_visibility: Option<bool>,
    /// 双击编辑器的标签时关闭该标签，不再用于保留预览标签，默认为否。
    pub close_tab_on_double_click: Option<bool>,
    /// 单击当前标签时开始重命名其文件，默认为是，关闭后仍可在标签菜单中选择「重命名…」。
    pub rename_on_tab_click: Option<bool>,
    /// 双击标签栏的空白处时新建未命名文件，默认为否；为否时与标题栏的其余空白处一样，按系统
    /// 设置缩放或最小化窗口。
    pub new_file_on_double_click: Option<bool>,
    /// 新窗口沿用上次关闭时的大小和位置，默认为是。
    pub restore_window: Option<bool>,
    /// 配色：`auto` 跟随系统，`dark` 或 `light` 强制指定。
    pub theme: Option<ThemeChoice>,
    /// 应用图标，默认为 [`AppIcon::Blue`]。
    pub app_icon: Option<AppIcon>,
    /// 浅色外观时用的主题（主题的名字，如 `paper`）；没写时用默认的。
    pub light_theme: Option<String>,
    /// 深色外观时用的主题（主题的名字，如 `ember`）；没写时用默认的。
    pub dark_theme: Option<String>,
    /// 界面语言：`auto` 跟随系统的首选语言，或语言标签（如 `en-US`）指定一种语言。
    pub language: Option<LocaleChoice>,
    /// Markdown 预览是否联网加载网址的图片（README 里的徽章、截图），默认为是。
    pub markdown_remote_images: Option<bool>,
    /// Markdown 预览正文的最大宽度，默认为 [`TextWidth::Standard`]。
    pub markdown_text_width: Option<TextWidth>,
    /// Markdown 预览中比正文宽的表格是否限制在正文宽度以内，默认为否：占用两侧留白。为是时
    /// 单元格在正文宽度内折行，仍放不下的列在表格内横向滚动。
    pub markdown_fit_tables: Option<bool>,
    /// 分栏时预览的位置。配置中写作 `markdown.splitPreviewPosition`，取值为 `right`、
    /// `left`、`bottom` 或 `top`，默认为右侧。
    pub split_preview_position: Option<SplitPosition>,
    /// Markdown 预览正文的字体，写法同 [`Config::editor_font`]；未设置时与界面字体相同。
    pub markdown_font: Option<String>,
    /// Markdown 预览正文的字号（点）；未设置时随编辑区字号按比例变化。
    ///
    /// 可用范围见 [`Config::EDITOR_SIZE_RANGE`]。
    pub markdown_size: Option<f32>,
    /// Markdown 预览是否显示行号，默认为是：可编辑的预览在左侧写原文行号，其余预览在代码块中
    /// 写从 1 起的行号。
    pub markdown_line_numbers: Option<bool>,
    /// Markdown 预览中段落、列表项里的单个换行是否按空格连接（严格换行），默认为否：保留原文的
    /// 换行。为是时行尾两个空格或反斜杠才换行。
    pub markdown_strict_breaks: Option<bool>,
    /// Markdown 预览中文件开头的 front matter 是否排成一键一行的两列表，默认为否：键作表头、值在
    /// 第二行。
    pub markdown_front_vertical: Option<bool>,
    /// Markdown 预览左侧是否显示标题目录（每个标题一条横线，鼠标停留时展开为标题列表），默认
    /// 为是。
    pub markdown_outline: Option<bool>,
    /// Markdown 预览是否为标题显示层级编号（1、1.1、1.1.1），默认为否：标题、标题目录和
    /// `[TOC]` 目录中显示，原文不变。
    pub markdown_number_headings: Option<bool>,
    /// Markdown 预览是否允许拖动块和列表项调整顺序，默认为否。
    pub markdown_drag: Option<bool>,
    /// Markdown 文件的源代码是否也使用写作快捷键（标题、列表、链接等），默认为是；可编辑的
    /// 预览总是使用。
    pub markdown_shortcuts: Option<bool>,
    /// 编辑 Markdown 时是否淡化光标所在段落以外的文字（专注模式），默认为否。
    pub markdown_focus: Option<bool>,
    /// 编辑 Markdown 时是否让光标所在的行停在编辑区中间（打字机模式），默认为否。
    pub markdown_typewriter: Option<bool>,
    /// 可编辑的预览中用鼠标选中文字后是否显示格式工具栏，默认为是。
    pub markdown_selection_toolbar: Option<bool>,
    /// 编译 LaTeX 的程序：完整路径或 `PATH` 里的程序名；未设置时自动查找。
    pub latex_path: Option<String>,
    /// 编辑 LaTeX 时是否淡化光标所在段落以外的文字（专注模式），默认为否。
    pub latex_focus: Option<bool>,
    /// 粘贴、拖入 Markdown 的图片的目录，相对文档所在的目录，`${filename}` 表示文档主名；未设置
    /// 时为文档所在的目录。
    pub markdown_image_folder: Option<String>,
    /// 粘贴图片的文件名（不含扩展名），`${filename}` 表示文档主名，`${date}` 表示粘贴时刻，
    /// 未设置时为 `image`。
    pub markdown_image_name: Option<String>,
    /// 是否定时检查更新（启动后 5 秒、之后每天一次），默认为是。
    ///
    /// 关闭后仍可从菜单「检查更新…」手动检查。
    pub update_auto_check: Option<bool>,
    /// 在文件树里拖动文件或目录时是否先确认，默认为是。
    ///
    /// 提示框上勾选「不再询问」后写成 `false`，可在设置中重新打开。
    pub confirm_drag_and_drop: Option<bool>,
    /// 文件树、Git 改动列表和历史提交的文件列表是否把连续的单子目录合并显示为一行；未设置时
    /// 合并。
    pub compact_folders: Option<bool>,
    /// 在文件树中单击文件时是否在预览标签中打开；未设置时为否。
    pub preview_on_click: Option<bool>,
    /// 切换、打开文件时是否在文件树中展开并选中该文件；未设置时为是。
    pub tree_auto_reveal: Option<bool>,
    /// 文件树的排序方式，默认为按名称排序。
    pub tree_sort_order: Option<TreeSortOrder>,
    /// 复制完整路径时用的分隔符，默认保持原样。
    pub copy_path_separator: Option<PathSeparator>,
    /// 复制相对路径时用的分隔符，默认保持原样。
    pub copy_relative_path_separator: Option<PathSeparator>,
    /// 鼠标停在文件树的文件上时是否显示它的大小和修改时间；未设置时不显示。
    pub tree_show_details: Option<bool>,
    /// 滚动文件树时是否将上级目录固定在顶部，默认为是。
    pub tree_sticky_scroll: Option<bool>,
    /// 是否显示文件树的缩进参考线，默认为是。
    pub tree_show_indent_guides: Option<bool>,
    /// 侧栏中放不下的名称在悬停时是否展开；关闭时改用提示框。未设置时展开。
    pub ui_expand_long_names: Option<bool>,
    /// 「在外部终端中打开」使用的终端程序；未设置时使用系统默认的终端程序。
    pub external_terminal: Option<String>,
    /// 是否开启 Vim 模式，默认为否。
    pub vim_enabled: Option<bool>,
    /// Vim 模式下无名寄存器与系统剪贴板的同步方式；未设置时只有 `"+`、`"*` 使用系统剪贴板。
    pub vim_clipboard: Option<VimClipboard>,
    /// Vim 模式下 `/`、`?` 是否使用查找条，默认为否（使用 Vim 的查找输入条）。
    pub vim_find_bar: Option<bool>,
    /// Vim 模式下查找是否忽略大小写，默认为否。
    pub vim_ignore_case: Option<bool>,
    /// Vim 模式下忽略大小写时，模式中有大写字母是否改为区分大小写，默认为否。
    pub vim_smart_case: Option<bool>,
    /// Vim 模式下光标与窗口上下边缘之间保留的行数，默认为 0。
    ///
    /// 可用范围见 [`Config::VIM_SCROLL_OFF_RANGE`]。
    pub vim_scroll_off: Option<usize>,
    /// Vim 模式下按键归属的改写：按键的名字（小写，如 `ctrl+f`）与是否交给 Vim 层处理。
    ///
    /// 按名字排序；没有列出的按键按默认的规则决定归属。
    pub vim_handle_keys: Vec<(String, bool)>,
    /// Vim 模式下是否显示相对行号，默认为否。
    pub vim_relative_number: Option<bool>,
    /// Vim 模式下复制之后高亮被复制范围的毫秒数，默认为 150，0 表示不高亮。
    ///
    /// 可用范围见 [`Config::VIM_YANK_HIGHLIGHT_RANGE`]。
    pub vim_yank_highlight: Option<u32>,
    /// Vim 模式下映射等待后续按键的毫秒数，默认为 1000。
    ///
    /// 可用范围见 [`Config::VIM_TIMEOUT_LEN_RANGE`]。
    pub vim_timeout_len: Option<u32>,
    /// Vim 模式下映射中 `<Leader>` 代表的按键（按键记法），默认为反斜杠。
    pub vim_leader: Option<String>,
    /// Vim 模式下的映射，按配置文件中的顺序。
    pub vim_keys: Vec<VimMapping>,
    /// 是否启用终端模块（编辑区下方的终端面板），默认为否。
    pub terminal_enabled: Option<bool>,
    /// 终端的等宽字体，写法同 [`Config::editor_font`]；未设置时与编辑区相同。
    pub terminal_font: Option<String>,
    /// 终端的字号（点）；未设置时用编辑区的默认字号，不随编辑区字号变化。
    ///
    /// 可用范围同 [`Config::EDITOR_SIZE_RANGE`]。
    pub terminal_size: Option<f32>,
    /// 终端行高与字号之比；未设置时为 20/13，即 13 号字配 20 像素的行高。
    ///
    /// 行高为字号乘该值后取整到整像素。可用范围同 [`Config::LINE_HEIGHT_RANGE`]。
    pub terminal_line_height: Option<f32>,
    /// 终端文字的字重；未设置时跟随编辑区字重（[`Config::editor_font_weight`]）。
    ///
    /// 可用范围见 [`Config::FONT_WEIGHT_RANGE`]。
    pub terminal_font_weight: Option<u16>,
    /// 终端文字启用的 OpenType 字体特性（写法同 [`Config::editor_font_features`]）；
    /// 未设置时跟随编辑区字体特性。
    pub terminal_font_features: Option<String>,
    /// 程序未指定时使用的终端光标形状，默认为方块。
    pub terminal_cursor_style: Option<CursorStyle>,
    /// 终端的外观配色（`auto` 跟随主题、`light` 浅色、`dark` 深色），默认跟随主题。
    pub terminal_theme: Option<ThemeChoice>,
    /// 程序未指定时终端光标是否闪烁，默认为是。
    pub terminal_cursor_blinking: Option<bool>,
    /// 终端回滚缓冲的行数。
    ///
    /// 可用范围见 [`Config::SCROLLBACK_RANGE`]，默认 10000 行。
    pub terminal_scrollback: Option<u32>,
    /// 终端中视为 Meta（按键前加 `ESC`）的 ⌥ 键，默认为左侧；只在 macOS 上生效。
    pub option_as_meta: Option<OptionAsMeta>,
    /// 终端的对比度保护：字与底色的对比度低于设定值时把字调亮或调暗，0 表示关闭。
    ///
    /// 可用范围见 [`Config::CONTRAST_RANGE`]，默认 3。
    pub terminal_minimum_contrast: Option<f32>,
    /// 终端运行的程序和参数，以空白分隔（如 `wsl.exe -d Ubuntu`）。未设置时运行系统默认的 shell；
    /// 打开的目录位于 WSL 发行版中时进入对应的发行版。
    pub terminal_shell: Option<String>,
    /// 列在本机 shell 菜单中的自定义 shell：名称和启动命令，命令写法同 `terminal_shell`。
    pub terminal_shells: BTreeMap<String, String>,
    /// 没有打开目录时新终端的启动目录：绝对路径，或以 `~` 开头、相对于用户主目录的路径。未设置、
    /// 写法不符或目录不存在时从用户主目录启动。打开了目录时新终端从该目录启动。
    pub terminal_start_folder: Option<String>,
    /// 终端是否自动注入 shell 集成（命令块与项目内 Python 环境），默认为是。
    pub terminal_shell_integration: Option<bool>,
    /// 命令失败时是否在输出指向的代码行上标出报错，默认为否。
    pub terminal_mark_errors: Option<bool>,
    /// 关闭还有程序在运行的终端标签前是否先确认，默认为是。
    pub terminal_confirm_close: Option<bool>,
    /// 重新打开目录时，是否恢复上次的终端标签和工作目录，默认为是；关闭时从当前项目目录启动新终端。
    pub terminal_restore_session: Option<bool>,
    /// 重新打开目录时，终端是否先显示上次最近的输出，默认为是。输出保存在状态文件旁。
    pub terminal_restore_output: Option<bool>,
    /// 用户自己没设提示符时，终端里换成应用提示符（目录、Git 分支、上一条命令的成败），ls 带
    /// 颜色，zsh 的补全用菜单；默认为是。
    pub terminal_prompt: Option<bool>,
    /// 内置终端中的 `git` 是否在本应用中编辑提交信息等文件（设置 `GIT_EDITOR`），默认为否。
    pub terminal_git_editor: Option<bool>,
    /// 终端里选中文字（拖选、双击、三击）松开时自动复制，默认为否。
    pub terminal_copy_on_select: Option<bool>,
    /// 在终端里右键单击的作用，默认为弹出菜单。
    pub terminal_right_click: Option<TerminalRightClick>,
    /// 终端里把粗体的前 8 种颜色画成对应的亮色，供依赖粗体表示亮色的程序使用，默认为否。
    pub terminal_bold_is_bright: Option<bool>,
    /// 默认终端面板是否放在编辑区右边（配置里的 `"position": "right"`）；否则（`"bottom"` 或
    /// 没写）放在下面。新终端和终端按钮使用默认面板，另一侧面板中的终端位置不变。
    pub terminal_right: Option<bool>,
    /// 是否在面板右侧使用竖向列表管理终端，默认为否。
    pub terminal_vertical_tabs: Option<bool>,
    /// 暂停终端内容增强的快捷键，保留终端管理和复制、粘贴；默认关闭。
    pub terminal_application_priority: Option<bool>,
    /// 是否启用远程模块（经 `ssh` 打开其他主机上的目录），默认为否。
    pub remote_enabled: Option<bool>,
    /// 是否允许把远程连接的 SSH 登录密码保存在系统的凭据存储中，默认为否；关闭时清除已保存的。
    pub remote_remember_passwords: Option<bool>,
    /// 远端目录挂载在本机的位置（SSHFS、Samba 映射的盘符等）：键是远端目录的显示写法
    /// `目标:/路径`（如 `devbox:/home/me`），值是本机上对应的目录（如 `Z:\`）。
    ///
    /// 远端的文件在这些目录之内时，「在文件管理器中显示」「用默认应用打开」改为对本机上
    /// 对应的位置执行；默认没有。键已规范：路径中没有空段、`.` 和 `..`。
    pub remote_local_folders: BTreeMap<String, String>,
    /// 远端的仓库没有设置提交者的姓名或邮箱时，是否用本机 Git 配置中的补上，默认为否。
    pub remote_git_identity: Option<bool>,
    /// 所有远端主机默认的安装目录（如 `~/.local/share/forge-server`），放服务程序和其下 `shell`
    /// 中的 shell 集成脚本，单台主机在 `remote.hosts` 中的 `serverDir` 优先；未设置时使用
    /// `~/.forge-server`。
    pub remote_server_dir: Option<String>,
    /// 所有远端主机默认的环境变量，与单台主机在 `remote.hosts` 中的 `env` 合并，同名时以
    /// 单台主机的为准。
    pub remote_env: BTreeMap<String, String>,
    /// 各台远端主机的设置，键是连接时输入的主机写法，见 [`RemoteHost`]。
    pub remote_hosts: BTreeMap<String, RemoteHost>,
    /// 键位方案：`idea`、`vscode` 或 `eclipse`；没写时用 `idea`。
    pub keymap: Option<String>,
    /// 改过的快捷键：命令名 → 按键写法的数组，空数组表示不设快捷键。
    pub shortcuts: BTreeMap<String, Vec<String>>,
    /// 是否启用 Git 模块（文件状态、分支、变更视图），默认为否。
    pub git_enabled: Option<bool>,
    /// 发布、推送或同步分支前是否先确认目标远程仓库，默认为是。
    ///
    /// 提示框上勾选「不再询问」后写成 `false`，可在设置中重新打开。
    pub git_confirm_push: Option<bool>,
    /// 是否允许把通过验证的 HTTP(S) 密码保存在系统的凭据存储中，默认为是；关闭时清除已保存的。
    pub git_remember_credentials: Option<bool>,
    /// 是否信任所有仓库的配置，默认为否：仓库配置中有会让 `git` 运行命令的设置或钩子时，
    /// 先询问用户是否信任。
    pub git_trust_all_repositories: Option<bool>,
    /// 联网的命令（`git`、检查更新、网络图片）是否跟随系统的代理设置，默认为是；环境里已有代理
    /// 变量或 `git` 自己配置了代理时以它们为准。
    pub system_proxy: Option<bool>,
    /// 联网命令使用的自定义代理地址。无效地址只保留供修改，不用于联网。
    pub network_proxy: Option<String>,
    /// 用户自己的 `git` 命令是否使用代理设置，默认为是，关闭时这些命令不设代理。
    pub network_proxy_git: Option<bool>,
    /// 提交信息的 AI 请求是否使用代理设置，默认为是。
    pub network_proxy_ai: Option<bool>,
    /// 是否在光标所在行的末尾淡淡地显示最后修改这一行的作者、时间和提交说明，默认为是。
    pub git_inline_blame: Option<bool>,
    /// 鼠标悬停在行尾追溯信息上弹出提交详情卡片的延迟（毫秒），默认见
    /// [`Config::GIT_INLINE_BLAME_HOVER_DELAY`]，可用范围见
    /// [`Config::GIT_INLINE_BLAME_HOVER_DELAY_RANGE`]。
    pub git_inline_blame_hover_delay: Option<u64>,
    /// 是否在提交视图的更改下方列出最近的提交和提交图，默认为否。
    pub git_commit_history: Option<bool>,
    /// 是否在提交视图中显示各文件和各组的增删行数，默认为是。
    pub git_line_counts: Option<bool>,
    /// 是否定时在后台获取远程仓库的更新，默认为否：获取会连接远程，需要认证的远程可能每次都
    /// 要求操作。
    pub git_auto_fetch: Option<bool>,
    /// 打开 Git 日志时是否默认显示全部分支并自动定位到当前分支 HEAD，默认为是。
    pub git_log_all_branches: Option<bool>,
    /// 自建平台的域名（小写）→ 平台（`github`、`gitlab`、`bitbucket`、`gitea`），决定提交、分支的
    /// 网页链接怎么写；没写的域名按名字判断。
    pub git_forges: BTreeMap<String, String>,
    /// 提交视图的更改列表是否按目录树显示。未设置时，Git 模块打开则按目录树显示，
    /// 关闭时由状态文件中的设置决定。
    pub git_commit_tree: Option<bool>,
    /// 提交视图是否使用暂存区视图（按暂存区分组，提交暂存区的内容）。未设置时随 Git 模块
    /// 开关：打开 Git 模块默认使用暂存区视图，关闭时用勾选决定提交的内容。
    pub git_staging_area: Option<bool>,
    /// 暂存区视图中没有暂存任何内容时，提交前是否询问暂存全部更改，默认为是。
    pub git_confirm_commit_all: Option<bool>,
    /// 点击提交视图中的文件时，是否在「未提交的更改」标签中连续显示所有更改并定位到该文件，默认
    /// 为否，打开这个文件的差异。
    pub git_combined_diff: Option<bool>,
    /// 在打开的目录下查找仓库的层数，默认见 [`Config::REPOSITORY_SCAN_DEPTH`]，可用范围见
    /// [`Config::REPOSITORY_SCAN_DEPTH_RANGE`]。
    pub repository_scan_depth: Option<usize>,
    /// 忽略的 Git 仓库路径（`git.ignoredRepositories`），支持绝对路径和 `.gitignore` 写法的相对模式；
    /// 项目配置中的规则追加在用户配置之后。
    pub git_ignored_repositories: Vec<String>,
    /// 新建工作树的存放目录，按仓库分开：`<目录>/<仓库名>/<分支名>`。
    ///
    /// 开头的 `~/` 指仓库所在系统（本机或 WSL 发行版）中用户的主目录，相对路径相对于主工作树。
    /// 未设置，或者该目录与仓库不在同一系统中时，存放在仓库旁边的 `<仓库名>.worktrees` 中。
    pub git_worktree_root: Option<String>,
    /// `git` 程序：完整路径，或在 `PATH` 里查找的程序名；未设置时在 `PATH` 里找 `git`。只用于
    /// 本机的仓库。
    pub git_path: Option<String>,
    /// 点击工作树时在哪个窗口打开它，默认每次询问。
    pub git_open_worktree: Option<WorktreeOpen>,
    /// 拉取、同步时怎样并入上游的提交，默认按 Git 的配置。
    pub git_pull: Option<PullMode>,
    /// 日志和文件历史显示在哪里，默认在窗口底部的 Git 面板中。
    pub git_log_placement: Option<LogPlacement>,
    /// 新建工作树时复制过去的被忽略的文件（gitignore 写法的 glob，如 `.env*`），默认不复制。
    pub git_worktree_copy: Vec<String>,
    /// 是否在提交视图中用模型生成提交信息，默认为否；模型在 `ai` 一节中设置。
    pub git_generate_commit_message: Option<bool>,
    /// 调用模型的接口协议，默认 [`AiProtocol::ChatCompletions`]。
    pub ai_protocol: Option<AiProtocol>,
    /// 接口地址，包含版本路径（如 `/v1`）；未设置时使用协议的官方地址。
    pub ai_base_url: Option<String>,
    /// 模型名；未设置时不调用模型。
    pub ai_model: Option<String>,
    /// 随请求发送的推理强度，可用的值由模型决定；未设置时不发送。
    pub ai_reasoning_effort: Option<String>,
    /// 写在配置文件中的接口密钥。设置页把密钥保存在系统凭据存储中，那里没有时才使用本项；不需要
    /// 认证的接口（如本地部署的模型）两处都不设置。
    pub ai_api_key: Option<String>,
    /// 等待模型响应的最长时间（秒），默认 [`Config::AI_TIMEOUT`]，可用范围见
    /// [`Config::AI_TIMEOUT_RANGE`]。
    pub ai_timeout: Option<u64>,
    /// 是否验证模型服务的证书，默认验证。
    pub ai_verify_certificate: Option<bool>,
    /// 请求模型服务时附加的请求头（名称 → 值），名称相同（不分大小写）时代替内置的请求头。
    pub ai_headers: BTreeMap<String, String>,
    /// 文件树、快速打开、全局搜索和目录监视排除的条目（`files.exclude`），按 `.gitignore`
    /// 的写法；为 `None` 时使用默认的名单（`winc_search::DEFAULT_EXCLUDE`）。项目配置中的规则
    /// 追加在用户配置之后。
    pub files_exclude: Option<Vec<String>>,
    /// 保存时是否删除行尾空白（`files.trimTrailingWhitespace`），默认为否；Markdown 文件不删，
    /// `.editorconfig` 写了的以它为准。
    pub files_trim_trailing_whitespace: Option<bool>,
    /// 保存时是否在文件末尾补一个换行（`files.insertFinalNewline`），默认为否；`.editorconfig`
    /// 写了的以它为准。
    pub files_insert_final_newline: Option<bool>,
    /// 保存时先格式化，默认为否。
    pub format_on_save: Option<bool>,
    /// 保存时不格式化的语言（语言的 id）；手动格式化（`⇧⌥F`）仍然生效。
    pub format_on_save_exclude: Vec<String>,
    /// 各语言的格式化命令，键是语言的 id。
    ///
    /// 没写的语言自动选择工具，值为 [`NO_TOOL`] 的语言不格式化。
    pub format_commands: BTreeMap<String, String>,
    /// 保存时先修复（在格式化之前），默认为否。
    pub fix_on_save: Option<bool>,
    /// 保存时由语言服务器整理导入（在修复之后、格式化之前），默认为否。
    pub organize_imports_on_save: Option<bool>,
    /// 各语言的修复命令，键是语言的 id。
    ///
    /// 没写的语言自动选择工具，值为 [`NO_TOOL`] 的语言不修复。
    pub fix_commands: BTreeMap<String, String>,
    /// 是否启用语言服务器。没有写明时，有插件或设置提供服务器即启用。
    pub lsp_enabled: Option<bool>,
    /// 是否启用插件模块，默认为否。
    pub plugins_enabled: Option<bool>,
    /// 是否启用调试。没有写明时，有插件或设置提供调试适配器即启用。调试在终端中运行程序，须同时启用
    /// 终端模块。
    pub debug_enabled: Option<bool>,
    /// 各调试适配器在本机的命令，键是调试配置中 `type` 的值。
    pub debug_adapters: BTreeMap<String, String>,
    /// 插件是否启用，按插件标识保存。项目中的值只在当前项目生效。
    pub plugins_active: BTreeMap<String, bool>,
    /// 插件设置的用户值，按插件和设置标识保存。
    pub plugins_settings: BTreeMap<String, BTreeMap<String, Json>>,
    /// 开发插件的本机目录。
    pub plugins_dev: Vec<PathBuf>,
    /// 是否定期检查从 Git 安装的插件有无更新，默认为是。
    pub plugins_check_updates: Option<bool>,
    /// 是否为所有项目直接启动找到的语言服务器，不再询问，默认为否；为否时只直接启动用户为该
    /// 项目启用过的服务器。
    pub lsp_auto_start: Option<bool>,
    /// 是否显示语言服务器的内联提示（类型、参数名等），默认为是。
    pub lsp_inlay_hints: Option<bool>,
    /// 是否在状态栏显示问题面板的开关，默认为否。
    pub lsp_problems: Option<bool>,
    /// 语言服务器初始化握手的最长等待秒数，默认 15 秒，范围见
    /// [`Config::LSP_INITIALIZE_TIMEOUT_RANGE`]。
    pub lsp_initialize_timeout: Option<u64>,
    /// 按语言标识指定的语言服务器命令，同时运行的多个服务器按顺序排列。列表为空的语言不启动
    /// 服务器，配置文件中写作 `false`。
    ///
    /// 第一项为主服务器：只能取一个结果的请求先交给它。
    pub lsp_commands: BTreeMap<String, Vec<crate::LspCommand>>,
    /// 项目按语言选用的服务器程序名（只在项目配置中读取）。
    pub lsp_select: BTreeMap<String, String>,
    /// 各语言服务器的设置，键是服务器的程序名（不含扩展名，如 `rust-analyzer`）。
    pub lsp_servers: BTreeMap<String, LspServer>,
    /// 窗口的标识色（`window.color`，只在项目配置中读取），用 `0xRRGGBB` 保存。
    pub window_color: Option<u32>,
}

/// 一个语言服务器的设置（`lsp.servers` 中的一项）。内容按服务器自己的文档书写，原样交给服务器。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LspServer {
    /// 服务器查询的设置（`workspace/configuration`），按服务器文档中的完整结构书写，例如
    /// `{"rust-analyzer": {"check": {"command": "clippy"}}}`。修改后通知运行中的服务器。
    pub settings: Option<Json>,
    /// 初始化请求中的 `initializationOptions`。修改后重新启动服务器。
    pub initialization_options: Option<Json>,
    /// 启动服务器时加上的环境变量。修改后重新启动服务器。
    pub env: BTreeMap<String, String>,
}

/// 终端里哪一边的 ⌥ 当 Meta 用；另一边仍然输入 `å`、`∑` 这类字符。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionAsMeta {
    /// 左边的 ⌥。
    Left,
    /// 右边的 ⌥。
    Right,
    /// 两边都是。
    Both,
    /// 两边都不当 Meta 用。
    None,
}

impl OptionAsMeta {
    /// 全部选项，顺序与设置中菜单的顺序一致。
    pub const ALL: [OptionAsMeta; 4] = [
        OptionAsMeta::Left,
        OptionAsMeta::Right,
        OptionAsMeta::Both,
        OptionAsMeta::None,
    ];

    /// 返回该变体在配置文件里的写法。
    pub fn name(self) -> &'static str {
        match self {
            OptionAsMeta::Left => "left",
            OptionAsMeta::Right => "right",
            OptionAsMeta::Both => "both",
            OptionAsMeta::None => "none",
        }
    }
}

/// 在终端里右键单击的作用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerminalRightClick {
    /// 弹出终端的菜单。
    #[default]
    Menu,
    /// 有所选内容时复制并取消选择，否则粘贴；按住 ⌥（Alt）时仍弹出菜单。
    CopyOrPaste,
}

impl TerminalRightClick {
    /// 全部选项，顺序与设置中菜单的顺序一致。
    pub const ALL: [TerminalRightClick; 2] =
        [TerminalRightClick::Menu, TerminalRightClick::CopyOrPaste];
}

/// Vim 模式下无名寄存器与系统剪贴板的同步方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VimClipboard {
    /// 只有 `"+`、`"*` 使用系统剪贴板。
    #[default]
    Register,
    /// 复制时同时写入系统剪贴板。
    Yank,
    /// 无名寄存器与系统剪贴板同步。
    Always,
}

impl VimClipboard {
    /// 全部取值，按设置菜单中的顺序排列。
    pub const ALL: [Self; 3] = [Self::Register, Self::Yank, Self::Always];
}

/// 什么时候自动保存有修改的文档。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutoSave {
    /// 不自动保存。
    #[default]
    Off,
    /// 切换标签、编辑区失去焦点（例如切到终端）或窗口失去焦点时保存。
    OnFocusChange,
    /// 停止输入一段时间后保存，切换焦点时也保存。
    AfterDelay,
}

impl AutoSave {
    /// 全部取值，按设置菜单中的顺序排列。
    pub const ALL: [Self; 3] = [Self::Off, Self::OnFocusChange, Self::AfterDelay];
}

/// 「在文件中查找」打开在哪里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchStyle {
    /// 侧栏的搜索面板。
    Sidebar,
    /// 浮在窗口中的对话框。
    Dialog,
}

impl SearchStyle {
    /// 全部取值，按设置菜单中的顺序排列。
    pub const ALL: [Self; 2] = [Self::Sidebar, Self::Dialog];
}

/// 把目录拖进已打开目录的窗口时怎样处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FolderDrop {
    /// 每次询问。
    #[default]
    Ask,
    /// 加为窗口的附加目录。
    Add,
    /// 不添加，按落点处理：落在编辑区时打开该目录，落在文件树上时复制进目标目录。
    Open,
}

impl FolderDrop {
    /// 全部取值，按设置菜单中的顺序排列。
    pub const ALL: [Self; 3] = [Self::Ask, Self::Add, Self::Open];
}

/// 大纲的位置（`editor.outlinePosition`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutlinePosition {
    /// 侧栏文件树的下方。
    #[default]
    Sidebar,
    /// 编辑区下方的辅助栏中的一个标签。
    Bottom,
    /// 编辑区右侧的辅助栏中的一个标签。早先的版本中这个取值是编辑区右侧单独的一栏，现在由
    /// 右侧的辅助栏代替。
    Right,
}

impl OutlinePosition {
    /// 全部取值，按设置菜单中的顺序排列。
    pub const ALL: [Self; 3] = [Self::Sidebar, Self::Bottom, Self::Right];

    /// 配置中的写法。
    pub fn key(self) -> &'static str {
        match self {
            Self::Sidebar => "sidebar",
            Self::Bottom => "bottom",
            Self::Right => "right",
        }
    }
}

/// 文件树的排序方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TreeSortOrder {
    /// 目录在前，同类按名称自然排序。
    #[default]
    Name,
    /// 目录在前，同类按修改时间倒序（最近修改的在前），时间相同时按名称自然排序。
    Modified,
    /// 目录在前（按名称自然排序），随后文件按扩展名自然排序（不区分大小写，无扩展名的空扩展名
    /// 组在前），同组按名称自然排序。
    Type,
}

impl TreeSortOrder {
    /// 全部取值，按设置菜单中的顺序排列。
    pub const ALL: [Self; 3] = [Self::Name, Self::Modified, Self::Type];
}

/// 复制路径时用的分隔符。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PathSeparator {
    /// 保持路径原有的分隔符：本机的路径和 Windows 主机上的绝对路径用系统的写法，其他远端和 WSL
    /// 路径用 `/`。
    #[default]
    Auto,
    /// 全部写成 `/`。
    Slash,
    /// 全部写成 `\`。
    Backslash,
}

impl PathSeparator {
    /// 全部取值，按设置菜单中的顺序排列。
    pub const ALL: [Self; 3] = [Self::Auto, Self::Slash, Self::Backslash];

    /// 把 `path` 里的分隔符换成这种写法；自动时原样返回。
    pub fn apply(self, path: &str) -> String {
        match self {
            Self::Auto => path.to_owned(),
            Self::Slash => path.replace('\\', "/"),
            Self::Backslash => path.replace('/', "\\"),
        }
    }
}

/// 启动或新建窗口且无可恢复的内容时打开的页面。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StartupView {
    /// 开始页。
    #[default]
    StartPage,
    /// 一个未命名文件。
    NewFile,
    /// 编辑区中的一个终端。
    Terminal,
}

impl StartupView {
    /// 全部取值，按设置菜单中的顺序排列。
    pub const ALL: [Self; 3] = [Self::StartPage, Self::NewFile, Self::Terminal];
}

/// 拉取当前分支时怎样并入上游的提交。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PullMode {
    /// 按 Git 的配置（`branch.<分支>.rebase`、`pull.rebase`），都没有配置时合并。
    #[default]
    Config,
    /// 合并（`git pull --no-rebase`）。
    Merge,
    /// 把本地提交变基到上游之上（`git pull --rebase`）。
    Rebase,
}

impl PullMode {
    /// 全部取值，按设置菜单中的顺序排列。
    pub const ALL: [Self; 3] = [Self::Config, Self::Merge, Self::Rebase];

    /// 是否变基；按 Git 配置时为 `None`。
    pub fn rebase(self) -> Option<bool> {
        match self {
            Self::Config => None,
            Self::Merge => Some(false),
            Self::Rebase => Some(true),
        }
    }
}

/// 调用模型的接口协议：请求的路径、认证的请求头、请求和响应的写法都随协议而定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiProtocol {
    /// `POST /chat/completions`，`Authorization: Bearer` 认证。
    #[default]
    ChatCompletions,
    /// `POST /responses`，`Authorization: Bearer` 认证。
    Responses,
    /// `POST /messages`，`x-api-key` 认证。
    Messages,
    /// `POST /interactions`，`x-goog-api-key` 认证。
    Interactions,
}

impl AiProtocol {
    /// 全部取值，按设置菜单中的顺序排列。
    pub const ALL: [Self; 4] = [
        Self::ChatCompletions,
        Self::Responses,
        Self::Messages,
        Self::Interactions,
    ];

    /// 返回配置文件中的写法。
    pub fn key(self) -> &'static str {
        match self {
            Self::ChatCompletions => "chatCompletions",
            Self::Responses => "responses",
            Self::Messages => "messages",
            Self::Interactions => "interactions",
        }
    }

    /// 返回协议的名称，用于设置中的显示。
    pub fn name(self) -> &'static str {
        match self {
            Self::ChatCompletions => "Chat Completions",
            Self::Responses => "Responses",
            Self::Messages => "Messages",
            Self::Interactions => "Interactions",
        }
    }

    /// 返回未设置接口地址时使用的官方地址。
    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::ChatCompletions | Self::Responses => "https://api.openai.com/v1",
            Self::Messages => "https://api.anthropic.com/v1",
            Self::Interactions => "https://generativelanguage.googleapis.com/v1beta",
        }
    }
}

/// 日志和文件历史显示在哪里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogPlacement {
    /// 窗口底部、侧栏和编辑区下方的 Git 面板。
    #[default]
    Panel,
    /// 编辑区的标签。
    Editor,
}

impl LogPlacement {
    /// 全部取值，按设置菜单中的顺序排列。
    pub const ALL: [Self; 2] = [Self::Panel, Self::Editor];
}

/// 点击工作树时在哪个窗口打开它。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorktreeOpen {
    /// 每次询问。
    #[default]
    Ask,
    /// 在新窗口中打开，当前窗口不变。
    NewWindow,
    /// 在当前窗口中打开，替换当前打开的目录。
    CurrentWindow,
}

impl WorktreeOpen {
    /// 全部取值，按设置菜单中的顺序排列。
    pub const ALL: [Self; 3] = [Self::Ask, Self::NewWindow, Self::CurrentWindow];
}

/// Vim 模式下映射生效的模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimMapMode {
    /// 普通模式。
    Normal,
    /// 可视模式。
    Visual,
    /// 插入模式。
    Insert,
    /// 已输入操作符、等待动作时。
    Operator,
}

impl VimMapMode {
    /// 各模式及其在配置文件中的写法。
    pub const NAMES: [(Self, &'static str); 4] = [
        (Self::Normal, "normal"),
        (Self::Visual, "visual"),
        (Self::Insert, "insert"),
        (Self::Operator, "operator"),
    ];
}

/// Vim 模式下的一条映射。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VimMapping {
    /// 生效的模式。
    pub mode: VimMapMode,
    /// 左侧的按键，按键记法。
    pub keys: String,
    /// 右侧：按键记法，或命令的英文名。
    pub to: String,
}

/// 应用图标的款式（`appIcon`）：Forge 分区 F 的四套配色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppIcon {
    /// 蓝色底，白色字形。默认图标。
    #[default]
    Blue,
    /// 黑色底，白色字形。
    Black,
    /// 白色底，黑色字形。
    WhiteBlack,
    /// 白色底，蓝色字形。
    WhiteBlue,
}

impl AppIcon {
    /// 全部取值，按设置页中的顺序排列。
    pub const ALL: [Self; 4] = [Self::Blue, Self::Black, Self::WhiteBlack, Self::WhiteBlue];

    /// 配置中的写法。
    pub fn key(self) -> &'static str {
        match self {
            Self::Blue => "blue",
            Self::Black => "black",
            Self::WhiteBlack => "white-black",
            Self::WhiteBlue => "white-blue",
        }
    }

    /// 配置中写法为 `key` 的款式。
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|icon| icon.key() == key)
    }
}

/// 配色方案的选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeChoice {
    /// 跟随系统的浅色或深色外观。
    Auto,
    /// 强制使用深色配色。
    Dark,
    /// 强制使用浅色配色。
    Light,
}

impl ThemeChoice {
    /// 全部选项（跟随 / 浅色 / 深色）。
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::Auto, ThemeChoice::Light, ThemeChoice::Dark];
}

impl Config {
    /// 编辑区字号的合法范围（点）。
    ///
    /// 超出范围的值在读入时忽略并报告；上下限取自调参。
    pub const EDITOR_SIZE_RANGE: std::ops::RangeInclusive<f32> = 8.0..=32.0;
    /// 编辑区行高与字号之比的合法范围。
    ///
    /// 下限 1.2：汉字字形接近占满字身，1 倍时上下两行的汉字相接（macOS 上 12 号字实测），1.2 倍时
    /// 留出约 0.2 个字号的间隙。上限 2 即双倍行距，取自调参：一屏的行数已降到默认的约 77%。
    /// 超出范围的值在读入时忽略并报告。
    pub const LINE_HEIGHT_RANGE: std::ops::RangeInclusive<f32> = 1.2..=2.0;
    /// 鼠标滚轮每格滚动距离倍数的合法范围。
    pub const WHEEL_SPEED_RANGE: std::ops::RangeInclusive<f32> = 0.25..=5.0;
    /// 界面字号的合法范围（点）。
    ///
    /// 超出范围的值在读入时忽略并报告；上下限取自调参。
    pub const UI_SIZE_RANGE: std::ops::RangeInclusive<f32> = 8.0..=24.0;
    /// 界面缩放的合法范围（百分比）。
    ///
    /// 下限时 13 点的界面文字约为 9 点，仍可辨认；上限时 4K 屏幕在系统缩放为 100% 的情况下，
    /// 界面与 1080p 屏幕上的原始大小相同。超出范围的值在读入时忽略并报告，小数取整。
    pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 70.0..=200.0;
    /// 字重的合法范围；超出的值在读入时忽略并报告，小数取整。
    pub const FONT_WEIGHT_RANGE: std::ops::RangeInclusive<f32> = 100.0..=900.0;
    /// 默认的字重。
    pub const FONT_WEIGHT: u16 = 400;
    /// 长行参考线所在列的可用范围（列）；超出的项在读入时忽略并报告。
    ///
    /// 下限 1；上限取自调参，比常见的行宽约定（80、100、120 列）大一个数量级，用于排除写错的值。
    pub const RULER_RANGE: std::ops::RangeInclusive<usize> = 1..=1000;
    /// 背景图片不透明度的合法范围（百分比）：0 时不显示图片，100 时图片完全遮住底色。
    ///
    /// 超出范围的值在读入时忽略并报告。
    pub const BACKGROUND_OPACITY_RANGE: std::ops::RangeInclusive<f32> = 0.0..=100.0;
    /// 背景图片不透明度的默认值（百分比）。
    pub const BACKGROUND_OPACITY: f32 = 15.0;
    /// 制表符长度的合法范围（空格数）。
    ///
    /// 超出范围的值在读入时忽略并报告；上下限取自调参。
    pub const TAB_WIDTH_RANGE: std::ops::RangeInclusive<f32> = 1.0..=16.0;
    /// 标签数量上限的合法范围（个）；0 为不限制。
    ///
    /// 超出范围的值在读入时忽略并报告；上限取自调参，足够多又不会让标签栏无法使用。
    pub const MAX_TABS_RANGE: std::ops::RangeInclusive<f32> = 0.0..=99.0;
    /// Vim 模式下光标与窗口上下边缘之间保留行数的可用范围（行）。
    ///
    /// 超出范围的值在读入时忽略并报告；上限取自调参，超过窗口高度一半的值效果相同。
    pub const VIM_SCROLL_OFF_RANGE: std::ops::RangeInclusive<f32> = 0.0..=999.0;
    /// Vim 模式下复制之后高亮时间的可用范围（毫秒）。
    ///
    /// 超出范围的值在读入时忽略并报告；上限取自调参，更长的高亮妨碍阅读。
    pub const VIM_YANK_HIGHLIGHT_RANGE: std::ops::RangeInclusive<f32> = 0.0..=5_000.0;
    /// Vim 模式下映射等待后续按键的时间的可用范围（毫秒）。
    ///
    /// 超出范围的值在读入时忽略并报告；上限取自调参，更长的等待与不超时无异。
    pub const VIM_TIMEOUT_LEN_RANGE: std::ops::RangeInclusive<f32> = 0.0..=60_000.0;
    /// 等待模型响应的默认最长时间（秒）。
    ///
    /// 取自调参：提交信息的回答很短，响应时间通常远短于 30 秒；推理较慢的模型可在设置中调大。
    pub const AI_TIMEOUT: u64 = 30;
    /// 等待模型响应的最长时间的合法范围（秒）。
    ///
    /// 超出范围的值在读入时忽略并报告；上限取自调参，更长的等待与服务失去响应无异。
    pub const AI_TIMEOUT_RANGE: std::ops::RangeInclusive<f32> = 10.0..=600.0;
    /// 行尾 Git Blame 悬浮卡片显示延迟的默认值（毫秒）。
    pub const GIT_INLINE_BLAME_HOVER_DELAY: u64 = 900;
    /// 行尾 Git Blame 悬浮卡片显示延迟的合法范围（毫秒）。
    pub const GIT_INLINE_BLAME_HOVER_DELAY_RANGE: std::ops::RangeInclusive<f32> = 0.0..=5000.0;
    /// 语言服务器初始化握手的默认最长等待时间（秒）。
    pub const LSP_INITIALIZE_TIMEOUT: u64 = 15;
    /// 语言服务器初始化超时秒数的合法范围（5 到 600 秒）。
    pub const LSP_INITIALIZE_TIMEOUT_RANGE: std::ops::RangeInclusive<f32> = 5.0..=600.0;
    /// 查找仓库的默认层数：覆盖「目录 / 分组 / 项目」这样的常见结构；扫描在后台进行，有目录项总数
    /// 的上限，较深的层数不会拖慢界面。
    pub const REPOSITORY_SCAN_DEPTH: usize = 3;
    /// 查找仓库层数的合法范围。
    ///
    /// 超出范围的值在读入时忽略并报告。
    pub const REPOSITORY_SCAN_DEPTH_RANGE: std::ops::RangeInclusive<f32> = 1.0..=8.0;
    /// 终端回滚缓冲行数的合法范围。
    ///
    /// 超出范围的值在读入时忽略并报告；上限 1000000 行取自调参，限制回滚缓冲占用的内存。
    pub const SCROLLBACK_RANGE: std::ops::RangeInclusive<f32> = 0.0..=1_000_000.0;
    /// 终端最低对比度的合法范围（WCAG 对比度，1 和 0 都表示不保护）。
    ///
    /// 上限 21 是 WCAG 对比度的最大值，即黑底白字之比。
    pub const CONTRAST_RANGE: std::ops::RangeInclusive<f32> = 0.0..=21.0;

    /// 提交视图是否使用暂存区布局（`git.stagingArea`）。
    ///
    /// 配置中没有写时随 Git 模块开关：Git 模块打开时默认使用暂存区布局，关闭时默认不用。
    pub fn git_staging_area_on(&self) -> bool {
        self.git_staging_area
            .unwrap_or_else(|| self.git_enabled.unwrap_or(false))
    }

    /// 暂存区为空时，提交全部更改前是否确认（`git.confirmCommitAll`）。
    ///
    /// 配置中没有写时默认为是。
    pub fn git_confirm_commit_all_on(&self) -> bool {
        self.git_confirm_commit_all != Some(false)
    }

    /// 提交视图的更改列表是否按目录树显示（`git.commitTree`）。
    ///
    /// 配置中没有写时：Git 模块打开则默认按目录树显示；关闭时返回 `legacy`。
    pub fn git_commit_tree_on(&self, legacy: bool) -> bool {
        self.git_commit_tree
            .unwrap_or_else(|| self.git_enabled.unwrap_or(false) || legacy)
    }

    /// 读取用户级配置，返回配置和读取过程中发现的问题（可能有多条）。
    ///
    /// 配置文件不存在或无法确定配置路径时返回默认值；内容无法理解的部分同样退回默认值，
    /// 原因写入问题列表，由调用方提示用户。
    pub fn load() -> (Config, Vec<ConfigProblem>) {
        config_path().map_or_else(Default::default, |path| Self::load_from(&path))
    }

    /// 读取指定文件中的配置，文件不存在时返回默认值。
    pub fn load_from(path: &Path) -> (Config, Vec<ConfigProblem>) {
        let (config, problems, _) = Self::load_with_source(path);
        (config, problems)
    }

    /// 启动时保留原文供快捷键检查定位，避免重复读取。
    pub fn load_with_source(path: &Path) -> (Config, Vec<ConfigProblem>, String) {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let (config, problems) = Self::parse_at(path, &text, false);
                (config.unwrap_or_default(), problems, text)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
            Err(e) => (
                Config::default(),
                vec![ConfigProblem::file(
                    path,
                    t!("config-read-failed", error = e.to_string()),
                )],
                String::new(),
            ),
        }
    }

    /// 重新读取用户配置，读取失败或顶层不是对象时保留现有设置。
    pub fn reload_from(path: &Path) -> Option<(Config, Vec<ConfigProblem>)> {
        let text = std::fs::read_to_string(path).ok()?;
        let (config, problems) = Self::parse_at(path, &text, false);
        Some((config?, problems))
    }

    /// 解析未指定来源的用户配置。
    pub fn parse(text: &str) -> (Config, Vec<String>) {
        let (config, problems) = Self::parse_at(Path::new("config.json"), text, false);
        (
            config.unwrap_or_default(),
            problems.iter().map(ToString::to_string).collect(),
        )
    }

    /// 按用户或项目配置解析文件，无效时返回空值以保留当前设置。
    pub fn parse_at(
        path: &Path,
        text: &str,
        project: bool,
    ) -> (Option<Config>, Vec<ConfigProblem>) {
        let root = match problem::root(path, text) {
            Ok(root) => root,
            Err(problems) => return (None, problems),
        };
        let mut config = Config::default();
        let mut pending = problem::Pending::default();
        let mut problems = pending.root();
        let sections = if project { PROJECT_SECTIONS } else { SECTIONS };
        let top = if project { &[][..] } else { TOP_LEVEL };
        for &(name, fields) in sections {
            if let Some(section) = root.get(name) {
                read_section(&mut config, name, fields, section, &mut problems.key(name));
            }
        }
        for field in top {
            if let Some(value) = root.get(field.key) {
                (field.read)(&mut config, value, field.key, &mut problems.key(field.key));
            }
        }
        if let Json::Object(object) = &root {
            for key in object.keys() {
                if sections.iter().any(|(name, _)| name == key) || find(top, key).is_some() {
                    continue;
                }
                let allowed = sections
                    .iter()
                    .map(|s| s.0)
                    .chain(top.iter().map(|f| f.key));
                let message = if project && user_only(key) {
                    t!("config-project-user-only", key = key.as_str())
                } else if project {
                    t!("config-project-unsupported-key", key = key.as_str())
                } else {
                    t!("config-unknown-key", key = key.as_str())
                };
                problems.key(key).unknown(key, allowed, message);
            }
        }
        (Some(config), pending.finish(path, text))
    }

    /// 序列化为缩进 2 个空格的 JSON，只写出有值的项。
    ///
    /// 各节和各项按固定顺序写出，按严格 JSON 编码，不写注释。
    pub fn to_json(&self) -> String {
        self.render(None, None)
    }

    /// 名为 `name` 的设置（节名加键名如 `editor.size`，或顶层的键如 `theme`）是否写了值；
    /// 没有这项设置时为否。
    pub fn is_set(&self, name: &str) -> bool {
        fields::named(name).is_some_and(|field| (field.write)(self).is_some())
    }

    /// 去掉名为 `name` 的设置的值，使它回到默认；其余各项不变。
    pub fn unset(&mut self, name: &str) {
        let Some(Json::Object(mut root)) = Json::parse(&self.to_json()) else {
            return;
        };
        match name.split_once('.') {
            Some((section, key)) => {
                if let Some(Json::Object(values)) = root.get_mut(section) {
                    values.remove(key);
                }
            }
            None => {
                root.remove(name);
            }
        }
        *self = Config::parse(&Json::Object(root).compact()).0;
    }

    /// 序列化为缩进 2 个空格的 JSON：各节和各项按 [`SECTIONS`]、[`TOP_LEVEL`] 的顺序写出，只写出
    /// 有值的项。
    ///
    /// `original` 是磁盘上原有配置的顶层对象和上次读入或写出该文件时的 `base`。给出时：
    ///
    /// - 相对 `base` 修改过的项写 `self` 中的值，`self` 中没有值的项不写出。
    /// - 没有修改的项和节按原文件写出，包括读入时报告并忽略的值（例如超出范围的值）。
    /// - 不认识的键原样保留：节内的键写在该节已知的项之后，顶层的键写在最后。
    fn render(
        &self,
        original: Option<(&BTreeMap<String, Json>, &Config)>,
        mut servers: Option<BTreeMap<String, Json>>,
    ) -> String {
        /// 顶层的一项：按固定顺序写出的一节，或单个值。
        enum Entry<'a> {
            Section(&'a str, Vec<(&'a str, Json)>),
            Value(Json),
        }

        let changed = |field: &Field| {
            original.is_none_or(|(_, base)| (field.write)(self) != (field.write)(base))
        };
        // 一项要写出的值：修改过的项取 `self` 中的值，没有修改的项取原文件同一对象（`old`）中的值。
        let value = |field: &Field, old: Option<&BTreeMap<String, Json>>| {
            if changed(field) {
                (field.write)(self)
            } else {
                old?.get(field.key).cloned()
            }
        };
        let root = original.map(|(root, _)| root);
        let mut entries = Vec::new();
        for &(name, fields) in SECTIONS {
            let old = root.and_then(|root| root.get(name));
            if let Some(old) = old.filter(|old| old.as_object().is_none())
                && !fields.iter().any(changed)
            {
                // 原文件中这一节不是对象（读入时已报告并忽略），节内的项也没有修改：原样保留。
                entries.push((name, Entry::Value(old.clone())));
                continue;
            }
            let old = old.and_then(Json::as_object);
            // 没有修改、新位置上也没有的项按从旧位置读入的值写出。
            let moved = |field: &Field| {
                let old = moved_from(root?, name, field.key)?;
                if changed(field) {
                    return None;
                }
                let mut disk = Config::default();
                (field.read)(
                    &mut disk,
                    old,
                    field.key,
                    &mut problem::Pending::default().root(),
                );
                Some((field.write)(&disk).unwrap_or_else(|| old.clone()))
            };
            let mut items: Vec<(&str, Json)> = fields
                .iter()
                .filter_map(|field| {
                    let current = if name == "lsp"
                        && field.key == "servers"
                        && let Some(servers) = servers.take()
                    {
                        (!servers.is_empty()).then_some(Json::Object(servers))
                    } else if name == "plugins" && changed(field) {
                        original.map_or_else(
                            || (field.write)(self),
                            |(_, base)| {
                                plugins::merge(
                                    field,
                                    self,
                                    base,
                                    old.and_then(|old| old.get(field.key)),
                                )
                            },
                        )
                    } else {
                        value(field, old)
                    };
                    Some((field.key, current.or_else(|| moved(field))?))
                })
                .collect();
            if let Some(old) = old {
                let unknown = old
                    .iter()
                    .filter(|(key, _)| find(fields, key).is_none() && !is_moved(name, key));
                items.extend(unknown.map(|(key, value)| (key.as_str(), value.clone())));
            }
            if !items.is_empty() {
                entries.push((name, Entry::Section(name, items)));
            }
        }
        for field in TOP_LEVEL {
            if let Some(value) = value(field, root) {
                entries.push((field.key, Entry::Value(value)));
            }
        }
        if let Some(original) = root {
            let unknown = original.iter().filter(|(key, _)| !is_known(key));
            entries.extend(unknown.map(|(key, value)| (key.as_str(), Entry::Value(value.clone()))));
        }

        let mut out = String::new();
        json::write_object(&mut out, 0, entries, |out, entry, indent| match entry {
            Entry::Section(section, items) => {
                let pairs = items.iter().map(|(key, value)| (*key, (*key, value)));
                json::write_object(out, indent, pairs, |out, (key, v), indent| {
                    edit::write_field(out, section, key, v, indent)
                });
            }
            Entry::Value(value) => value.write_into(out, indent),
        });
        out.push('\n');
        out
    }

    /// 读取 `root` 下的 `.winc/config.json`，采用格式化、文件及语言服务器的项目设置。
    /// 插件设置由 [`Config::load_project_plugins`] 读取。
    ///
    /// 文件不存在时返回 `None`；文件存在但无法读取或解析时仅返回问题，不提供配置。
    /// `root` 在远端主机上时经连接读取，须在后台线程调用。
    pub fn load_project(root: &Path) -> Option<(Option<Config>, Vec<ConfigProblem>)> {
        let path = project_config_path(root);
        match winc_backend::fs::read_to_string(&path) {
            Ok(text) => {
                let (mut config, problems) = Self::parse_at(&path, &text, true);
                if let Some(config) = &mut config {
                    config.plugins_active.clear();
                }
                Some((config, problems))
            }
            Err(e) if winc_backend::fs::is_absent(&e) => None,
            Err(e) => {
                let message = t!("config-project-read-failed", error = e.to_string());
                Some((None, vec![ConfigProblem::file(&path, message)]))
            }
        }
    }

    /// 读取项目配置中的插件开关。远端项目经文件后端读取。
    pub fn load_project_plugins(root: &Path) -> (BTreeMap<String, bool>, Vec<ConfigProblem>) {
        let path = project_config_path(root);
        let text = match winc_backend::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if winc_backend::fs::is_absent(&error) => return Default::default(),
            Err(error) => {
                let message = t!("config-project-read-failed", error = error.to_string());
                return (BTreeMap::new(), vec![ConfigProblem::file(&path, message)]);
            }
        };
        let (config, problems) = Self::parse_at(&path, &text, true);
        (config.unwrap_or_default().plugins_active, problems)
    }

    /// 是否写有凭据或可能含凭据的进程环境与服务器选项。
    fn has_credentials(&self) -> bool {
        let command_env = |commands: &BTreeMap<String, Vec<crate::LspCommand>>| {
            commands
                .values()
                .flatten()
                .any(|command| !command.env.is_empty())
        };
        self.ai_api_key.is_some()
            || !self.ai_headers.is_empty()
            || self.network_proxy.is_some()
            || !self.remote_env.is_empty()
            || command_env(&self.lsp_commands)
            || self.lsp_servers.values().any(|server| {
                !server.env.is_empty()
                    || server.settings.is_some()
                    || server.initialization_options.is_some()
            })
            || self
                .remote_hosts
                .values()
                .any(|host| !host.env.is_empty() || command_env(&host.lsp_commands))
    }

    /// 把相对 `base`（上次读入或写出该文件时的配置）修改过的项写入指定文件，目录不存在时先创建。
    ///
    /// 单独修改服务器命令时优先编辑对应的条目，保留注释。需要整份写出且原文件无法解析
    /// 或含有注释时，先原样另存为同目录下的 `config.json.bak`。
    /// Unix 上的备份使用私有权限；最终配置可能含凭据时也采用私有权限。
    ///
    /// # Errors
    ///
    /// 原文件无法读取、命令编辑与磁盘上的修改冲突、备份失败、目录创建失败或写入失败时返回错误。
    /// 命令编辑的冲突可由 [`CommandConflict::of`] 取出。
    pub fn save_to(&self, path: &Path, base: &Config) -> std::io::Result<Saved> {
        let old = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        let root = if old.trim_ascii().is_empty() {
            Some((Json::Object(BTreeMap::new()), false))
        } else {
            std::str::from_utf8(&old).ok().and_then(Json::parse_jsonc)
        };
        let original = root.as_ref().and_then(|(root, _)| root.as_object());
        let comments = root.as_ref().is_some_and(|&(_, comments)| comments);

        let (edited, servers) =
            if let Some((root, source)) = original.zip(std::str::from_utf8(&old).ok()) {
                let source = if source.trim().is_empty() {
                    "{}\n"
                } else {
                    source
                };
                let edited = edit::prepare_command_save(self, base, root, source)
                    .map_err(|e| edit::CommandConflict::wrap(&e, source))?;
                let servers = if edited.is_none() {
                    edit::merge_lsp_server_settings(self, base, root)?
                } else {
                    None
                };
                (edited, servers)
            } else {
                (None, None)
            };
        let mut backup = None;
        if edited.is_none() && (original.is_none() || comments) {
            let path = path.with_extension("json.bak");
            write_private(&path, old)?;
            backup = Some(Backup { path, comments });
        }
        let text =
            edited.unwrap_or_else(|| self.render(original.map(|root| (root, base)), servers));
        let config = Config::parse(&text).0;
        if config.has_credentials() {
            write_private(path, text)?;
        } else {
            write_atomic(path, &text)?;
        }
        Ok(Saved { config, backup })
    }
}

/// 返回用户级配置文件的路径；无法确定用户目录时返回 `None`。
///
/// - macOS：`~/Library/Application Support/app.forge.desktop/config.json`
/// - Linux：`$XDG_CONFIG_HOME/app.forge.desktop/config.json`，未设置时为 `~/.config/app.forge.desktop/config.json`
/// - Windows：`%APPDATA%\app.forge.desktop\config.json`，未设置时使用 `HOME` 环境变量指向的目录；便携版放在
///   便携数据目录中（见 [`crate::files::portable_dir`]）
///
/// 不读取系统级配置（如 `/etc/app.forge.desktop/config.json`）：只支持用户级配置。
pub fn config_path() -> Option<PathBuf> {
    let dir = config_dir()?;
    Some(dir.join("config.json"))
}

/// 返回用户主题目录的路径，无法确定用户配置目录时返回 `None`。
///
/// 主题存放在 [`config_path`] 对应目录下的 `themes` 子目录中，便携版使用便携数据目录。
pub fn themes_dir() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("themes"))
}

/// 返回项目配置文件的路径：`root`（打开的目录）下的 `.winc/config.json`。
pub fn project_config_path(root: &Path) -> PathBuf {
    root.join(".winc").join("config.json")
}

#[cfg(test)]
mod tests;
