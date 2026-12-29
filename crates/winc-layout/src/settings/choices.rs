//! 设置中各组选项的名称，以及主题缩略图的顺序。

use super::*;

/// 返回「背景显示方式」中选项 `choice` 的名字。
pub fn background_fit_label(choice: winc_config::BackgroundFit) -> &'static str {
    use winc_config::BackgroundFit::{Fill, Fit, Stretch, Tile};
    match choice {
        Fill => t!("settings-background-fit-fill"),
        Fit => t!("settings-background-fit-fit"),
        Stretch => t!("settings-background-fit-stretch"),
        Tile => t!("settings-background-fit-tile"),
    }
}

/// 返回「Markdown 预览正文宽度」中选项 `choice` 的名字。
pub fn text_width_label(choice: winc_config::TextWidth) -> &'static str {
    use winc_config::TextWidth::{Full, Standard, Wide};
    match choice {
        Standard => t!("settings-text-width-standard"),
        Wide => t!("settings-text-width-wide"),
        Full => t!("settings-text-width-full"),
    }
}

/// 返回「分栏预览位置」中选项 `position` 对应的名称。
pub fn split_preview_position_label(position: winc_config::SplitPosition) -> &'static str {
    use winc_config::SplitPosition::{Bottom, Left, Right, Top};
    match position {
        Right => t!("settings-split-preview-position-right"),
        Left => t!("settings-split-preview-position-left"),
        Bottom => t!("settings-split-preview-position-bottom"),
        Top => t!("settings-split-preview-position-top"),
    }
}

/// 返回「应用图标」设置中款式 `icon` 的名字。
pub fn app_icon_label(icon: winc_config::AppIcon) -> &'static str {
    use winc_config::AppIcon::{Black, Blue, WhiteBlack, WhiteBlue};
    match icon {
        Blue => t!("settings-app-icon-blue"),
        Black => t!("settings-app-icon-black"),
        WhiteBlack => t!("settings-app-icon-white-black"),
        WhiteBlue => t!("settings-app-icon-white-blue"),
    }
}

/// 返回「大纲位置」设置中选项 `position` 的名字。
pub fn outline_position_label(position: winc_config::OutlinePosition) -> &'static str {
    use winc_config::OutlinePosition::{Bottom, Right, Sidebar};
    match position {
        Sidebar => t!("settings-outline-position-sidebar"),
        Bottom => t!("settings-outline-position-bottom"),
        Right => t!("settings-outline-position-right"),
    }
}

/// 返回把大纲移到 `position` 的菜单项的名字。
pub fn outline_move_label(position: winc_config::OutlinePosition) -> &'static str {
    use winc_config::OutlinePosition::{Bottom, Right, Sidebar};
    match position {
        Sidebar => t!("workspace-outline-move-sidebar"),
        Bottom => t!("workspace-aux-move-bottom"),
        Right => t!("workspace-aux-move-right"),
    }
}

/// 返回「光标样式」设置中选项 `choice` 的名字。
pub fn cursor_style_label(choice: winc_config::CursorStyle) -> &'static str {
    use winc_config::CursorStyle::{Block, Line, Underline};
    match choice {
        Line => t!("settings-cursor-style-line"),
        Block => t!("settings-cursor-style-block"),
        Underline => t!("settings-cursor-style-underline"),
    }
}

/// 返回终端「右键单击」设置中选项 `choice` 的名字。
pub fn right_click_label(choice: winc_config::TerminalRightClick) -> &'static str {
    use winc_config::TerminalRightClick::{CopyOrPaste, Menu};
    match choice {
        Menu => t!("settings-terminal-right-click-menu"),
        CopyOrPaste => t!("settings-terminal-right-click-copy-or-paste"),
    }
}

/// 返回终端「终端外观」设置中选项 `choice` 的名字（跟随主题 / 浅色 / 深色）。
pub fn terminal_theme_label(choice: winc_config::ThemeChoice) -> &'static str {
    match choice {
        winc_config::ThemeChoice::Auto => t!("settings-terminal-theme-follow"),
        winc_config::ThemeChoice::Light => t!("settings-theme-light"),
        winc_config::ThemeChoice::Dark => t!("settings-theme-dark"),
    }
}

/// 返回「光标移动」设置中选项 `choice` 的名字。
pub fn smooth_caret_label(choice: winc_config::SmoothCaret) -> &'static str {
    use winc_config::SmoothCaret::{Gliding, Off, Snappy};
    match choice {
        Off => t!("settings-smooth-caret-off"),
        Snappy => t!("settings-smooth-caret-snappy"),
        Gliding => t!("settings-smooth-caret-gliding"),
    }
}

/// 返回「自动保存」设置中选项 `choice` 的名字。
pub fn auto_save_label(choice: winc_config::AutoSave) -> &'static str {
    use winc_config::AutoSave::{AfterDelay, Off, OnFocusChange};

    match choice {
        Off => t!("settings-auto-save-off"),
        OnFocusChange => t!("settings-auto-save-focus"),
        AfterDelay => t!("settings-auto-save-delay"),
    }
}

/// 返回「在文件中查找」设置中选项 `choice` 的名字。
pub fn search_style_label(choice: winc_config::SearchStyle) -> &'static str {
    match choice {
        winc_config::SearchStyle::Sidebar => t!("settings-find-in-files-sidebar"),
        winc_config::SearchStyle::Dialog => t!("settings-find-in-files-dialog"),
    }
}

/// 「打开目录」设置菜单中的选项顺序：每次询问、新窗口、当前窗口。
pub const OPEN_FOLDER_CHOICES: [Option<bool>; 3] = [None, Some(true), Some(false)];

/// 返回「打开目录」设置中选项 `choice` 的名字。
pub fn open_folder_label(choice: Option<bool>) -> &'static str {
    match choice {
        None => t!("settings-git-open-worktree-ask"),
        Some(true) => t!("settings-git-open-worktree-new"),
        Some(false) => t!("settings-git-open-worktree-current"),
    }
}

/// 返回「拖入目录」设置中选项 `choice` 的名字。
pub fn drop_folder_label(choice: winc_config::FolderDrop) -> &'static str {
    use winc_config::FolderDrop::{Add, Ask, Open};

    match choice {
        Ask => t!("settings-git-open-worktree-ask"),
        Add => t!("settings-drop-folder-add"),
        Open => t!("settings-drop-folder-open"),
    }
}

/// 返回文件树「排序方式」设置中选项 `choice` 的名字。
pub fn tree_sort_order_label(choice: winc_config::TreeSortOrder) -> &'static str {
    use winc_config::TreeSortOrder::{Modified, Name, Type};

    match choice {
        Name => t!("settings-tree-sort-order-name"),
        Modified => t!("settings-tree-sort-order-modified"),
        Type => t!("settings-tree-sort-order-type"),
    }
}

/// 返回打开工作树的方式 `choice` 在设置中显示的名称。
pub fn open_worktree_label(choice: winc_config::WorktreeOpen) -> &'static str {
    use winc_config::WorktreeOpen::{Ask, CurrentWindow, NewWindow};
    match choice {
        Ask => t!("settings-git-open-worktree-ask"),
        NewWindow => t!("settings-git-open-worktree-new"),
        CurrentWindow => t!("settings-git-open-worktree-current"),
    }
}

/// 返回日志位置 `choice` 在设置中显示的名称。
pub fn log_placement_label(choice: winc_config::LogPlacement) -> &'static str {
    match choice {
        winc_config::LogPlacement::Panel => t!("settings-git-log-placement-panel"),
        winc_config::LogPlacement::Editor => t!("settings-git-log-placement-editor"),
    }
}

/// 返回启动页面 `choice` 在设置中显示的名称。
pub fn startup_view_label(choice: winc_config::StartupView) -> &'static str {
    use winc_config::StartupView::{NewFile, StartPage, Terminal};
    match choice {
        StartPage => t!("settings-startup-view-start-page"),
        NewFile => t!("settings-startup-view-new-file"),
        Terminal => t!("settings-startup-view-terminal"),
    }
}

/// 返回复制路径的分隔符 `choice` 在设置中显示的名称。
pub fn path_separator_label(choice: winc_config::PathSeparator) -> &'static str {
    use winc_config::PathSeparator::{Auto, Backslash, Slash};
    match choice {
        Auto => t!("settings-path-separator-auto"),
        Slash => t!("settings-path-separator-slash"),
        Backslash => t!("settings-path-separator-backslash"),
    }
}

/// 返回拉取方式 `choice` 在设置中显示的名称。
pub fn pull_mode_label(choice: winc_config::PullMode) -> &'static str {
    use winc_config::PullMode::{Config, Merge, Rebase};
    match choice {
        Config => t!("settings-git-pull-config"),
        Merge => t!("settings-git-pull-merge"),
        Rebase => t!("settings-git-pull-rebase"),
    }
}

/// 返回「Vim 剪贴板」设置中选项 `choice` 的名字。
pub fn vim_clipboard_label(choice: winc_config::VimClipboard) -> &'static str {
    use winc_config::VimClipboard::{Always, Register, Yank};
    match choice {
        Register => t!("settings-vim-clipboard-register"),
        Yank => t!("settings-vim-clipboard-yank"),
        Always => t!("settings-vim-clipboard-always"),
    }
}

/// 返回「空白符」设置中选项 `choice` 的名字。
pub fn whitespace_label(choice: winc_config::RenderWhitespace) -> &'static str {
    use winc_config::RenderWhitespace::{All, Boundary, Leading, None, Selection, Trailing};
    match choice {
        None => t!("settings-render-whitespace-none"),
        Boundary => t!("settings-render-whitespace-boundary"),
        Selection => t!("settings-render-whitespace-selection"),
        Leading => t!("settings-render-whitespace-leading"),
        Trailing => t!("settings-render-whitespace-trailing"),
        All => t!("settings-render-whitespace-all"),
    }
}

/// 返回括号对引导线设置中选项 `choice` 的名字。
pub fn bracket_guides_label(choice: winc_config::BracketGuides) -> &'static str {
    use winc_config::BracketGuides::{Active, All, Off};
    match choice {
        Off => t!("settings-bracket-guides-off"),
        Active => t!("settings-bracket-guides-active"),
        All => t!("settings-bracket-guides-all"),
    }
}

/// 返回「Meta 键」设置中选项 `choice` 的名字。
pub fn option_as_meta_label(choice: winc_config::OptionAsMeta) -> &'static str {
    use winc_config::OptionAsMeta::{Both, Left, None, Right};
    match choice {
        Left => t!("settings-terminal-option-as-meta-left"),
        Right => t!("settings-terminal-option-as-meta-right"),
        Both => t!("settings-terminal-option-as-meta-both"),
        None => t!("settings-terminal-option-as-meta-none"),
    }
}

/// 「跟随系统」使用当前界面语言，各语言的名称以该语言自身书写，不随界面语言变化；
/// 插件提供的外部语言先以其标签显示，调用方有自称时改用自称。
pub fn locale_label(choice: &winc_i18n::LocaleChoice) -> std::borrow::Cow<'static, str> {
    match choice {
        winc_i18n::LocaleChoice::Auto => std::borrow::Cow::Borrowed(t!("settings-language-auto")),
        winc_i18n::LocaleChoice::Fixed(locale) => std::borrow::Cow::Borrowed(locale.native_name()),
        winc_i18n::LocaleChoice::Custom(tag) => std::borrow::Cow::Owned(tag.clone()),
    }
}

/// 返回一段界面文字的函数；文字随当前界面语言变化，常量表中以此代替字符串。
pub type Label = fn() -> &'static str;

/// 主题缩略图及返回其名称的函数，顺序为从左到右。
pub const THEME_CHOICES: [(ThemeChoice, Label); 3] = [
    (ThemeChoice::Auto, || t!("settings-theme-auto")),
    (ThemeChoice::Light, || t!("settings-theme-light")),
    (ThemeChoice::Dark, || t!("settings-theme-dark")),
];

/// 返回 `Ctrl` 与小写字母 `c` 的组合的显示文字：macOS 上写作 `⌃V`，其他系统上写作 `Ctrl+V`；
/// `c` 不是小写字母时为空字符串。
pub fn ctrl_label(c: char) -> &'static str {
    const KEYS: [&str; 26] = [
        "Ctrl+A", "Ctrl+B", "Ctrl+C", "Ctrl+D", "Ctrl+E", "Ctrl+F", "Ctrl+G", "Ctrl+H", "Ctrl+I",
        "Ctrl+J", "Ctrl+K", "Ctrl+L", "Ctrl+M", "Ctrl+N", "Ctrl+O", "Ctrl+P", "Ctrl+Q", "Ctrl+R",
        "Ctrl+S", "Ctrl+T", "Ctrl+U", "Ctrl+V", "Ctrl+W", "Ctrl+X", "Ctrl+Y", "Ctrl+Z",
    ];
    const MAC: [&str; 26] = [
        "⌃A", "⌃B", "⌃C", "⌃D", "⌃E", "⌃F", "⌃G", "⌃H", "⌃I", "⌃J", "⌃K", "⌃L", "⌃M", "⌃N", "⌃O",
        "⌃P", "⌃Q", "⌃R", "⌃S", "⌃T", "⌃U", "⌃V", "⌃W", "⌃X", "⌃Y", "⌃Z",
    ];
    let table = if cfg!(target_os = "macos") {
        &MAC
    } else {
        &KEYS
    };
    let index = (c as usize).wrapping_sub('a' as usize);
    table.get(index).copied().unwrap_or("")
}

/// 返回「快捷键冲突」一行的值：交给 Vim（`vim` 为真）或编辑器。
pub fn vim_key_owner_label(vim: bool) -> &'static str {
    match vim {
        true => t!("settings-vim-key-vim"),
        false => t!("settings-vim-key-editor"),
    }
}

/// 返回自动配对字符组的名称。
pub(super) fn auto_pair_label(pair: winc_config::AutoPair) -> &'static str {
    use winc_config::AutoPair::*;
    match pair {
        Brackets => t!("settings-auto-pair-brackets"),
        Quotes => t!("settings-auto-pair-quotes"),
        Cjk => t!("settings-auto-pair-cjk"),
    }
}

/// 返回自动配对字符组的说明。
pub(super) fn auto_pair_desc(pair: winc_config::AutoPair) -> &'static str {
    use winc_config::AutoPair::*;
    match pair {
        Brackets => t!("settings-auto-pair-brackets-desc"),
        Quotes => t!("settings-auto-pair-quotes-desc"),
        Cjk => t!("settings-auto-pair-cjk-desc"),
    }
}
