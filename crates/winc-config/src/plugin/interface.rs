//! 解析插件提供的菜单项和按钮。

use std::path::PathBuf;

use super::issue::{
    Expected, Issue, Reason, choice, optional_choice, optional_text, quoted, required,
    required_choice, text_field, unknown_keys,
};
use super::keys::{BUTTON_FIELDS, BUTTON_LOCATIONS, MENU_FIELDS, MENU_LOCATIONS, MENU_POSITIONS};
use super::scope::Scope;
use super::variables::has_input_reference;
use super::{Json, KeybindingTarget, When};

/// 插件菜单项的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuLocation {
    /// 文件树中的文件。
    File,
    /// 文件树中的目录或项目根目录。
    Folder,
    /// 文档标签。
    Tab,
    /// 编辑区。
    Editor,
    /// 有非空选区的编辑区。
    Selection,
    /// 项目菜单。
    Project,
    /// Git 日志、文件历史和提交视图中的提交。
    Commit,
    /// 提交视图中改动的文件，或提交的文件列表中的文件。
    Change,
    /// 分支菜单。
    Branch,
    /// 标签菜单。
    Tag,
    /// 储藏。
    Stash,
    /// 提交视图中的仓库。
    Repository,
}

impl MenuLocation {
    /// 插件菜单位置的数量。
    pub const COUNT: usize = Self::Repository as usize + 1;

    /// 清单中 `where` 的写法。
    pub fn name(self) -> &'static str {
        MENU_LOCATIONS[self as usize]
    }

    fn parse(text: &str) -> Option<Self> {
        if !MENU_LOCATIONS.contains(&text) {
            return None;
        }
        Some(match text {
            "file" => Self::File,
            "folder" => Self::Folder,
            "tab" => Self::Tab,
            "editor" => Self::Editor,
            "selection" => Self::Selection,
            "project" => Self::Project,
            "commit" => Self::Commit,
            "change" => Self::Change,
            "branch" => Self::Branch,
            "tag" => Self::Tag,
            "stash" => Self::Stash,
            "repository" => Self::Repository,
            _ => return None,
        })
    }
}

/// 插件菜单项相对于内置菜单项的位置。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum MenuPosition {
    /// 在内置菜单项之前。
    Start,
    /// 在内置菜单项之后。
    #[default]
    End,
}

/// 插件按钮的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonLocation {
    /// 标签栏右端。
    TabBar,
    /// 状态栏。
    StatusBar,
    /// 标签栏下方的插件工具栏。
    Toolbar,
    /// 侧栏文件视图的标题行，位于文件树工具按钮左侧。
    Sidebar,
}

impl ButtonLocation {
    /// 插件按钮栏的数量。
    pub const COUNT: usize = Self::Sidebar as usize + 1;
}

/// 插件菜单项及其显示条件。
#[derive(Debug, Clone)]
pub struct Menu {
    /// 执行目标。
    pub target: KeybindingTarget,
    /// 菜单位置。
    pub locations: Vec<MenuLocation>,
    /// 覆盖目标标题的文字。
    pub title: Option<String>,
    /// Winc 内置图标的名称。
    pub icon: Option<&'static str>,
    /// 相对于内置菜单项的位置。
    pub position: MenuPosition,
    /// 显示条件。
    pub when: When,
    /// 条目在清单中的序号，从 0 开始，用于在问题说明中指出条目。
    pub entry: usize,
}

/// 插件按钮的图标。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ButtonIcon {
    /// 相对于插件目录的 SVG 文件。
    File(PathBuf),
    /// Winc 内置图标的名称。
    Builtin(&'static str),
}

impl ButtonIcon {
    /// 按插件清单的规则校验内置图标名称或相对路径。
    pub fn from_json(value: &Json) -> Option<Self> {
        button_icon(value).ok()
    }
}

/// 插件按钮及其显示条件。
#[derive(Debug, Clone)]
pub struct Button {
    /// 执行目标。
    pub target: KeybindingTarget,
    /// 按钮位置。
    pub location: ButtonLocation,
    /// 按钮文字和悬停提示。
    pub title: String,
    /// 按钮的图标。
    pub icon: Option<ButtonIcon>,
    /// 显示条件。
    pub when: When,
    /// 条目在清单中的序号，从 0 开始，用于在问题说明中指出条目。
    pub entry: usize,
}

impl Menu {
    pub(super) fn parse(
        item: &Json,
        scope: &Scope<'_>,
        notes: &mut Vec<Issue>,
    ) -> Result<Self, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        notes.extend(unknown_keys(item, MENU_FIELDS));
        let target = KeybindingTarget::parse_command(item)?;
        let values = required(item, "where")?
            .as_array()
            .ok_or_else(|| Issue::from(Reason::Type(Expected::Strings)).at("where"))?;
        if values.is_empty() {
            return Err(Issue::from(Reason::Empty).at("where"));
        }
        let mut locations = Vec::new();
        for (index, value) in values.iter().enumerate() {
            let at = |issue: Issue| issue.index(index).at("where");
            let name = choice(value, MENU_LOCATIONS).map_err(at)?;
            let location = MenuLocation::parse(name)
                .ok_or_else(|| at(Reason::NotOneOf(value.compact(), MENU_LOCATIONS).into()))?;
            if locations.contains(&location) {
                return Err(at(Reason::Duplicate(quoted(name)).into()));
            }
            if matches!(target, KeybindingTarget::NamedSnippet(_))
                && !matches!(location, MenuLocation::Editor | MenuLocation::Selection)
            {
                return Err(at(Reason::SnippetLocation(name.to_owned()).into()));
            }
            locations.push(location);
        }
        let title = optional_text(item, "title")?;
        if title.as_deref().is_some_and(has_input_reference) {
            return Err(Issue::from(Reason::InputReference).at("title"));
        }
        let icon = match item.get("icon") {
            Some(value) => Some(
                super::icons::builtin(value)
                    .unwrap_or_else(|| Err(Reason::MenuIcon.into()))
                    .map_err(|issue| issue.at("icon"))?,
            ),
            None => None,
        };
        let position = match optional_choice(item, "position", MENU_POSITIONS)? {
            Some("start") => MenuPosition::Start,
            _ => MenuPosition::End,
        };
        let when = When::parse(item, notes)?;
        when.check_settings(scope.settings)
            .map_err(|issue| issue.at("when"))?;
        Ok(Self {
            target,
            locations,
            title,
            icon,
            position,
            when,
            entry: 0,
        })
    }
}

/// 读取按钮或页面的图标：`winc:<name>` 形式的内置图标，或插件目录中的 SVG 文件。
pub(super) fn button_icon(value: &Json) -> Result<ButtonIcon, Issue> {
    if let Some(builtin) = super::icons::builtin(value) {
        return builtin.map(ButtonIcon::Builtin);
    }
    svg_path(value).map(ButtonIcon::File)
}

/// 读取插件目录中的 SVG 文件路径。
pub(super) fn svg_path(value: &Json) -> Result<PathBuf, Issue> {
    let path = super::plugin_path(value)?;
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    {
        return Err(Reason::NotSvg.into());
    }
    Ok(path)
}

impl Button {
    pub(super) fn parse(
        item: &Json,
        scope: &Scope<'_>,
        notes: &mut Vec<Issue>,
    ) -> Result<Self, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        notes.extend(unknown_keys(item, BUTTON_FIELDS));
        let title = text_field(item, "title")?;
        if has_input_reference(&title) {
            return Err(Issue::from(Reason::InputReference).at("title"));
        }
        let target = KeybindingTarget::parse_command(item)?;
        let location = match required_choice(item, "where", BUTTON_LOCATIONS)? {
            "tabBar" => ButtonLocation::TabBar,
            "statusBar" => ButtonLocation::StatusBar,
            "sidebar" => ButtonLocation::Sidebar,
            _ => ButtonLocation::Toolbar,
        };
        let icon = (item.get("icon").map(button_icon).transpose()).map_err(|i| i.at("icon"))?;
        let when = When::parse(item, notes)?;
        when.check_settings(scope.settings)
            .map_err(|issue| issue.at("when"))?;
        Ok(Self {
            target,
            location,
            title,
            icon,
            when,
            entry: 0,
        })
    }
}
