//! 在目录、克隆的仓库或压缩包中查找插件。
//!
//! 可以选择单个插件目录、仓库根目录或 `plugins/` 目录。仓库中的插件位于
//! `plugins/<目录>/`，压缩包额外允许一层仓库包装目录。查找不递归进入其他目录，
//! 以点号开头的目录和符号链接不参与查找。

use std::collections::BTreeSet;

use winc_config::plugin::relative_path;
use winc_preview::zip::Archive;

use super::install::{invalid, path_problem};
use super::*;

/// 一个来源中插件数量的上限。
const MAX_PLUGINS: usize = 64;

const MANIFEST: &str = "plugin.json";

/// 来源中的一个插件及其准备结果。
#[derive(Debug, Clone)]
pub(super) struct Candidate {
    /// 插件所在的目录名，位于来源根目录时为来源的文件名。清单无效时用作标题。
    pub(super) folder: String,
    /// 准备好的安装，或无法安装的原因。
    pub(super) plugin: Result<InstallPlugin, String>,
}

/// 一个来源中找到的多个插件，等待用户选择要安装的插件。
#[derive(Debug, Clone)]
pub struct PluginChoice {
    /// 来源的说明：仓库地址或所选的目录、压缩包。
    pub(super) source: String,
    /// 各插件，按目录名排序。
    pub(super) items: Vec<Candidate>,
}

/// 准备一个来源的结果。
#[derive(Debug)]
pub enum PluginFound {
    /// 来源中只有一个插件，按原有的安装步骤继续。
    One(Box<InstallPlugin>),
    /// 来源中有多个插件，等待用户选择。
    Several(Box<PluginChoice>),
}

/// 子目录名可以作为插件目录：合规的单段路径，且不以点号开头。
pub(super) fn plugin_dir_name(name: &str) -> bool {
    !name.starts_with('.') && !name.contains('/') && relative_path(name).is_some()
}

/// 压缩包条目 `name` 是否为访达等工具附带的元数据：顶层的 `__MACOSX` 目录及其中的条目，以及
/// 名称以 `._` 开头的资源分叉文件。这些条目不属于插件，查找和解压时忽略。
pub(super) fn zip_metadata(name: &str) -> bool {
    let top = name.split('/').next();
    top == Some("__MACOSX") || name.split('/').any(|part| part.starts_with("._"))
}

fn has_manifest(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(MANIFEST)).is_ok_and(|metadata| metadata.is_file())
}

pub(super) fn within_limit<T>(found: Vec<T>) -> Result<Vec<T>, String> {
    if found.len() > MAX_PLUGINS {
        return Err(t!("settings-plugin-source-too-many", max = MAX_PLUGINS));
    }
    Ok(found)
}

/// 返回 `dir` 中的插件目录。自身有 `plugin.json` 时只返回自身，有普通的 `plugins/`
/// 目录时从其中查找，否则把 `dir` 作为插件集合目录，只查看直接子目录。
///
/// # Errors
///
/// 目录无法读取或插件超过数量上限时返回原因。
pub(crate) fn plugin_folders(dir: &Path) -> Result<Vec<PathBuf>, String> {
    if has_manifest(dir) {
        return Ok(vec![dir.to_path_buf()]);
    }
    let plugins = dir.join("plugins");
    if fs::symlink_metadata(&plugins).is_ok_and(|metadata| metadata.is_dir()) {
        plugin_subfolders(&plugins)
    } else {
        plugin_subfolders(dir)
    }
}

/// 返回 `dir` 第一层子目录中的插件目录，按目录名排序。
///
/// # Errors
///
/// 目录无法读取或插件超过数量上限时返回原因。
fn plugin_subfolders(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).map_err(path_problem(dir))? {
        let entry = entry.map_err(path_problem(dir))?;
        if !entry.kind.is_dir() || !entry.name.to_str().is_some_and(plugin_dir_name) {
            continue;
        }
        let path = entry.path();
        if has_manifest(&path) {
            found.push(path);
        }
    }
    found.sort();
    within_limit(found)
}

/// 返回压缩包中各插件的目录前缀（以 `/` 结尾，位于根目录时为空串），按路径排序。
///
/// 查找顺序与 [`plugin_folders`] 相同。没有找到且包中只有一个顶层目录时，在这个仓库
/// 包装目录之下同样查找。
///
/// # Errors
///
/// 插件超过数量上限时返回原因。
pub(super) fn zip_plugins(zip: &Archive<'_>) -> Result<Vec<String>, String> {
    let mut found = zip_plugins_at(zip, "");
    if found.is_empty()
        && let Some(top) = single_top(zip)
    {
        found = zip_plugins_at(zip, &top);
    }
    within_limit(found)
}

/// 在压缩包的 `base` 目录下应用与本机目录相同的查找顺序。
fn zip_plugins_at(zip: &Archive<'_>, base: &str) -> Vec<String> {
    let manifest = format!("{base}{MANIFEST}");
    if zip.names().any(|name| name == manifest) {
        return vec![base.to_owned()];
    }
    let plugins = format!("{base}plugins/");
    if zip.names().any(|name| name.starts_with(&plugins)) {
        nested_plugins(zip, &plugins)
    } else {
        nested_plugins(zip, base)
    }
}

/// 返回 `base` 之下第一层目录中含有 `plugin.json` 的目录前缀。
fn nested_plugins(zip: &Archive<'_>, base: &str) -> Vec<String> {
    let mut found: Vec<String> = zip
        .names()
        .filter_map(|name| {
            let (folder, file) = name.strip_prefix(base)?.split_once('/')?;
            (file == MANIFEST && plugin_dir_name(folder)).then(|| format!("{base}{folder}/"))
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// 包中除 [`zip_metadata`] 之外的条目都位于同一个顶层目录时返回该目录的前缀。
fn single_top(zip: &Archive<'_>) -> Option<String> {
    let mut names = zip.names().filter(|name| !zip_metadata(name));
    let (top, _) = names.next()?.split_once('/')?;
    let prefix = format!("{top}/");
    (relative_path(top).is_some() && names.all(|name| name.starts_with(&prefix))).then_some(prefix)
}

/// 按来源中插件的数量返回结果：只有一个插件时返回它的准备结果，有多个时返回待选择的列表。
///
/// # Errors
///
/// 没有插件、唯一的插件无法安装，或两个插件使用同一个标识时返回原因。
pub(super) fn found(source: String, mut items: Vec<Candidate>) -> Result<PluginFound, String> {
    if items.len() <= 1 {
        let item = items.pop().ok_or_else(invalid)?;
        return item.plugin.map(|plugin| PluginFound::One(Box::new(plugin)));
    }
    let mut ids = BTreeSet::new();
    for plugin in items.iter().filter_map(|item| item.plugin.as_ref().ok()) {
        if !ids.insert(plugin.id.as_str()) {
            return Err(t!(
                "settings-plugin-source-duplicate",
                id = plugin.id.as_str()
            ));
        }
    }
    Ok(PluginFound::Several(Box::new(PluginChoice {
        source,
        items,
    })))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn repository_discovery_does_not_follow_plugin_directory_links() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let outside = temp.path().join("outside");
        fs::create_dir_all(source.join("plugins")).unwrap();
        fs::create_dir_all(outside.join("plugin")).unwrap();
        fs::write(outside.join("plugin/plugin.json"), b"{}").unwrap();
        std::os::unix::fs::symlink(outside.join("plugin"), source.join("plugins/linked")).unwrap();
        assert!(plugin_folders(&source).unwrap().is_empty());
        fs::remove_all(source.join("plugins")).unwrap();
        std::os::unix::fs::symlink(&outside, source.join("plugins")).unwrap();
        assert!(plugin_folders(&source).unwrap().is_empty());
    }
}
