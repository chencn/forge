//! VS Code 工作台颜色键与 `TextMate` 作用域到 Winc 主题颜色的对照表。

use super::{Color, Tokens};

/// 编辑区背景的键。其余颜色带透明度时叠在这一背景上。
pub(super) const BACKGROUND: &str = "editor.background";

/// Winc 主题中的一种颜色，对应主题文件 `colors` 中的一个键。
#[derive(Debug, Clone, Copy)]
pub(super) enum Slot {
    Frame,
    Popup,
    Text,
    TextMuted,
    TextDim,
    Accent,
    AccentFill,
    Selection,
    Error,
    Warning,
    /// `colors.gutter` 中的第几项。
    Gutter(usize),
    /// `colors.git` 中的第几项。
    Git(usize),
    /// `colors.ansi` 中的第几项。
    Ansi(usize),
    /// `colors.syntax` 中的第几项。
    Syntax(usize),
}

impl Slot {
    /// 返回 `tokens` 中这种颜色的位置。
    pub(super) fn color(self, tokens: &mut Tokens) -> &mut Color {
        match self {
            Self::Frame => &mut tokens.frame,
            Self::Popup => &mut tokens.popup,
            Self::Text => &mut tokens.text,
            Self::TextMuted => &mut tokens.text_muted,
            Self::TextDim => &mut tokens.text_dim,
            Self::Accent => &mut tokens.accent,
            Self::AccentFill => &mut tokens.accent_fill,
            Self::Selection => &mut tokens.selection,
            Self::Error => &mut tokens.error,
            Self::Warning => &mut tokens.warning,
            Self::Gutter(index) => &mut tokens.gutter[index],
            Self::Git(index) => &mut tokens.git[index],
            Self::Ansi(index) => &mut tokens.ansi[index],
            Self::Syntax(index) => &mut tokens.syntax[index],
        }
    }
}

/// 每种 Winc 颜色依次查找的工作台颜色键，取第一个有值的键。
///
/// Winc 的侧栏和面板与编辑区同色，标签栏、状态栏和活动栏属于窗口边框，光标和当前行由主题
/// 颜色推算。这些区域的键因此作为边框、强调色等颜色的后备。
pub(super) const WORKBENCH: &[(Slot, &[&str])] = &[
    (
        Slot::Frame,
        &[
            "titleBar.activeBackground",
            "editorGroupHeader.tabsBackground",
            "sideBar.background",
            "activityBar.background",
            "statusBar.background",
        ],
    ),
    (
        Slot::Popup,
        &[
            "quickInput.background",
            "editorWidget.background",
            "editorSuggestWidget.background",
            "menu.background",
        ],
    ),
    (Slot::Text, &["foreground", "editor.foreground"]),
    (
        Slot::TextMuted,
        &[
            "descriptionForeground",
            "tab.inactiveForeground",
            "panelTitle.inactiveForeground",
        ],
    ),
    (
        Slot::TextDim,
        &[
            "disabledForeground",
            "input.placeholderForeground",
            "tab.unfocusedInactiveForeground",
        ],
    ),
    (
        Slot::Accent,
        &[
            "textLink.foreground",
            "focusBorder",
            "panelTitle.activeBorder",
            "tab.activeBorderTop",
            "editorCursor.foreground",
        ],
    ),
    (
        Slot::AccentFill,
        &[
            "button.background",
            "badge.background",
            "activityBarBadge.background",
        ],
    ),
    (
        Slot::Selection,
        &["editor.selectionBackground", "selection.background"],
    ),
    (
        Slot::Error,
        &[
            "editorError.foreground",
            "errorForeground",
            "list.errorForeground",
        ],
    ),
    (
        Slot::Warning,
        &["editorWarning.foreground", "list.warningForeground"],
    ),
    (Slot::Gutter(0), &["editorLineNumber.foreground"]),
    (Slot::Gutter(1), &["editorLineNumber.activeForeground"]),
    (
        Slot::Git(0),
        &[
            "gitDecoration.modifiedResourceForeground",
            "editorGutter.modifiedBackground",
        ],
    ),
    (
        Slot::Git(1),
        &[
            "gitDecoration.addedResourceForeground",
            "editorGutter.addedBackground",
            "gitDecoration.untrackedResourceForeground",
        ],
    ),
    (
        Slot::Git(4),
        &[
            "gitDecoration.untrackedResourceForeground",
            "gitDecoration.addedResourceForeground",
            "editorGutter.addedBackground",
        ],
    ),
    (
        Slot::Git(2),
        &[
            "gitDecoration.deletedResourceForeground",
            "editorGutter.deletedBackground",
        ],
    ),
    (
        Slot::Git(3),
        &["gitDecoration.conflictingResourceForeground"],
    ),
    (Slot::Git(5), &["gitDecoration.ignoredResourceForeground"]),
    (Slot::Ansi(0), &["terminal.ansiBlack"]),
    (Slot::Ansi(1), &["terminal.ansiRed"]),
    (Slot::Ansi(2), &["terminal.ansiGreen"]),
    (Slot::Ansi(3), &["terminal.ansiYellow"]),
    (Slot::Ansi(4), &["terminal.ansiBlue"]),
    (Slot::Ansi(5), &["terminal.ansiMagenta"]),
    (Slot::Ansi(6), &["terminal.ansiCyan"]),
    (Slot::Ansi(7), &["terminal.ansiWhite"]),
    (Slot::Ansi(8), &["terminal.ansiBrightBlack"]),
    (Slot::Ansi(9), &["terminal.ansiBrightRed"]),
    (Slot::Ansi(10), &["terminal.ansiBrightGreen"]),
    (Slot::Ansi(11), &["terminal.ansiBrightYellow"]),
    (Slot::Ansi(12), &["terminal.ansiBrightBlue"]),
    (Slot::Ansi(13), &["terminal.ansiBrightMagenta"]),
    (Slot::Ansi(14), &["terminal.ansiBrightCyan"]),
    (Slot::Ansi(15), &["terminal.ansiBrightWhite"]),
    // 普通文字的语法色在作用域规则之后设置，编辑区前景色优先于没有作用域的全局规则。
    (Slot::Syntax(0), &["editor.foreground"]),
];

/// 每个语法色依次尝试的代表作用域，即语法文件通常为这类记号给出的作用域。
///
/// 第一个有规则匹配的代表作用域决定颜色。匹配的规则中选择器最具体（段数最多）的一条生效，
/// 同样具体时后出现的规则生效，与 VS Code 为记号选色的方式相同。
pub(super) const SCOPES: [(usize, &[&str]); super::SYNTAX_COUNT - 1] = [
    (1, &["keyword.control", "storage.type", "storage.modifier"]),
    (
        2,
        &[
            "entity.name.type",
            "entity.name.class",
            "support.type",
            "support.class",
        ],
    ),
    (3, &["string.quoted.double"]),
    (4, &["constant.numeric.integer"]),
    (5, &["comment.line.double-slash", "comment.block"]),
    (6, &["entity.name.function", "support.function"]),
    (
        7,
        &[
            "meta.decorator",
            "storage.type.annotation",
            "entity.name.function.decorator",
            "meta.annotation",
        ],
    ),
    (
        8,
        &[
            "variable.other.property",
            "variable.other.object.property",
            "support.type.property-name",
            "meta.object-literal.key",
        ],
    ),
    // 变量展开的起止符取 Make 语法中 `$(` 的作用域，没有匹配时沿用所在的展开字符串。
    (
        9,
        &[
            "punctuation.definition.variable.makefile",
            "string.interpolated.makefile",
        ],
    ),
    (
        10,
        &["variable.other.readwrite", "variable.other", "variable"],
    ),
    (11, &["variable.parameter", "meta.parameter"]),
    (
        12,
        &[
            "variable.other.constant",
            "variable.other.enummember",
            "constant.other",
        ],
    ),
    (
        13,
        &[
            "entity.name.namespace",
            "entity.name.type.namespace",
            "entity.name.package",
            "entity.name.module",
        ],
    ),
    (
        14,
        &[
            "support.constant",
            "support.function.builtin",
            "support.type.builtin",
            "variable.language",
        ],
    ),
    (15, &["keyword.operator"]),
    (16, &["entity.name.tag"]),
    (17, &["entity.other.attribute-name"]),
    (18, &["constant.character.escape"]),
    (19, &["entity.name.function.preprocessor"]),
];

/// 选择器 `selector` 匹配作用域 `scope` 时返回选择器的段数，否则返回 `None`。
///
/// 选择器与作用域相同，或是作用域在某个点号之前的部分时匹配。含空格的选择器（后代选择器和
/// 排除选择器）依赖记号所在的上下文，不匹配任何代表作用域。
pub(super) fn specificity(selector: &str, scope: &str) -> Option<usize> {
    if selector.is_empty() || selector.contains(char::is_whitespace) {
        return None;
    }
    let rest = scope.strip_prefix(selector)?;
    (rest.is_empty() || rest.starts_with('.')).then(|| selector.split('.').count())
}
