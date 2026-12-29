//! 配置中按键条目的命令名的解析：内置命令，或插件提供的命令、片段、对话框、页面和动作。
//!
//! 插件目标的写法与插件快捷键的 `command` 相同：`<插件标识>.<命令标识>`、
//! `snippet:<插件标识>.<片段名称>`、`dialog:<插件标识>.<对话框标识>`、
//! `page:<插件标识>.<页面标识>`、`main:<插件标识>.<动作标识>` 和
//! `picker:<插件标识>.<来源标识>`。插件标识含有点号，不会与首字母小写的驼峰形式的内置命令标识相同。

use winc_config::plugin::{valid_id, valid_local_id};

use super::*;

/// 插件目标的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginTargetKind {
    /// 插件命令。
    Command,
    /// 片段文件中的命名片段。
    Snippet,
    /// 插件声明的对话框。
    Dialog,
    /// 代码插件声明的页面。
    Page,
    /// 代码插件主进程的动作。
    Main,
    /// 插件声明的快速打开来源。
    Picker,
}

/// 命令名指向的插件目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginTarget<'a> {
    /// 目标的种类。
    pub kind: PluginTargetKind,
    /// 去掉 `snippet:`、`dialog:`、`page:`、`main:`、`picker:` 前缀之后的 `<插件标识>.<名称>`。
    body: &'a str,
}

impl PluginTarget<'_> {
    /// 目标是否属于标识为 `plugin` 的插件：`body` 以 `plugin` 加点号开头，其后的名称有效。
    pub fn owned_by(&self, plugin: &str) -> bool {
        (self.body.strip_prefix(plugin))
            .and_then(|rest| rest.strip_prefix('.'))
            .is_some_and(|name| self.kind.valid_name(name))
    }
}

impl PluginTargetKind {
    /// 名称是否符合该种类的规则：片段名称不能为空，命令和对话框标识只含小写字母、数字、`-`
    /// 与 `_`。
    fn valid_name(self, name: &str) -> bool {
        match self {
            PluginTargetKind::Snippet => !name.is_empty(),
            PluginTargetKind::Command
            | PluginTargetKind::Dialog
            | PluginTargetKind::Page
            | PluginTargetKind::Main
            | PluginTargetKind::Picker => valid_local_id(name),
        }
    }
}

/// `keyboard.shortcuts` 中一个命令名的含义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target<'a> {
    /// 内置命令。
    Action(Action),
    /// 插件提供的目标，是否存在要等插件读入后才能判断。
    Plugin(PluginTarget<'a>),
    /// 不含点号、也不是内置命令标识的名称。
    Unknown,
    /// 带有插件目标的前缀或点号，但写法不符合规则。
    Malformed,
}

/// 解析 `keyboard.shortcuts` 中的命令名 `id`。
pub fn parse_target(id: &str) -> Target<'_> {
    let (kind, body) = if let Some(body) = id.strip_prefix("snippet:") {
        (PluginTargetKind::Snippet, body)
    } else if let Some(body) = id.strip_prefix("dialog:") {
        (PluginTargetKind::Dialog, body)
    } else if let Some(body) = id.strip_prefix("page:") {
        (PluginTargetKind::Page, body)
    } else if let Some(body) = id.strip_prefix("main:") {
        (PluginTargetKind::Main, body)
    } else if let Some(body) = id.strip_prefix("picker:") {
        (PluginTargetKind::Picker, body)
    } else if let Some(action) = Action::from_id(id) {
        return Target::Action(action);
    } else if id.contains('.') {
        (PluginTargetKind::Command, id)
    } else {
        return Target::Unknown;
    };
    let valid = (body.match_indices('.'))
        .any(|(at, _)| valid_id(&body[..at]) && kind.valid_name(&body[at + 1..]));
    if valid {
        Target::Plugin(PluginTarget { kind, body })
    } else {
        Target::Malformed
    }
}
