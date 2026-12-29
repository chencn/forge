//! 读取插件时读过的文件所在的目录。监视只登记这些目录，其中读过的文件有变化才重新读取：
//! 插件目录里的构建产物、依赖和版本库既不占监视，也不触发读取。

use std::collections::BTreeSet;
use std::path::Component;

use winc_config::files::canonicalize;
use winc_config::plugin::ButtonIcon;

use super::*;

const MANIFEST: &str = "plugin.json";
const LOCALES: &str = "locales";

/// 一个插件登记监视的目录数上限（个，取自调参）。清单引用的文件通常集中在几个目录中，超出
/// 的目录不监视，其中的文件改动后不会自动重新读取。
pub(super) const MAX_READ_DIRS: usize = 64;

/// 一个目录中读取的内容。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ReadNames {
    /// 列出其中各项：各项的出现、消失和改名改变结果，各项自身的改动不算。
    listed: bool,
    /// 读取其中的每一个文件。
    all: bool,
    /// 读取其中的介绍、说明和更新记录。
    docs: bool,
    /// 读取的文件的名称，已转为小写：文件名在部分系统上不区分大小写。
    files: BTreeSet<String>,
    /// 经过的下级目录的名称，同样为小写。只有它们的出现、消失和改名改变结果：目录中有
    /// 增减时，部分系统会报告目录本身有改动。
    dirs: BTreeSet<String>,
}

/// 读过的各目录及其中读取的内容，目录为解析符号链接后的绝对路径。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ReadDirs(BTreeMap<PathBuf, ReadNames>);

impl ReadDirs {
    /// 返回读取 `folder` 中的插件时读过的各目录，以及是否因超过 [`MAX_READ_DIRS`] 而不全。
    /// `plugin` 是读出的清单，读不出时为 `None`。
    pub(super) fn of(folder: &Path, plugin: Option<&Plugin>) -> (Self, bool) {
        let mut dirs = Self::default();
        // 目录尚不存在时没有可监视的：它出现时由上级目录得知。
        let Some(root) = canonicalize(folder).ok().filter(|root| fs::is_dir(root)) else {
            return (dirs, false);
        };
        let top = dirs.0.entry(root.clone()).or_default();
        top.docs = true;
        top.files.insert(MANIFEST.to_owned());
        top.dirs.insert(LOCALES.to_owned());
        if let Some(locales) = inside(&root, &root.join(LOCALES)) {
            dirs.0.entry(locales).or_default().all = true;
        }
        let mut partial = false;
        for file in plugin.into_iter().flat_map(referenced) {
            let mut dir = root.clone();
            let mut parts = file.components().peekable();
            while let Some(Component::Normal(name)) = parts.next() {
                if !dirs.0.contains_key(&dir) && dirs.0.len() == MAX_READ_DIRS {
                    partial = true;
                    break;
                }
                let names = dirs.0.entry(dir.clone()).or_default();
                let lower = name.to_string_lossy().to_lowercase();
                if parts.peek().is_none() {
                    names.files.insert(lower);
                    break;
                }
                names.dirs.insert(lower);
                // 下级目录尚不存在时到此为止：它出现时上级目录有变化，重新读取后再登记。
                match inside(&root, &dir.join(name)) {
                    Some(next) => dir = next,
                    None => break,
                }
            }
        }
        // 界面语言包可以是目录，其中的语言文件同样读取。
        let packs = (plugin.into_iter())
            .filter(|plugin| plugin.compatible)
            .flat_map(|plugin| &plugin.localizations);
        for pack in packs {
            let Some(dir) = inside(&root, &root.join(&pack.path)) else {
                continue;
            };
            if dirs.0.contains_key(&dir) || dirs.0.len() < MAX_READ_DIRS {
                dirs.0.entry(dir).or_default().all = true;
            } else {
                partial = true;
            }
        }
        (dirs, partial)
    }

    /// 读取插件目录 `folder` 本身：其中每一项的出现和消失都改变插件列表。
    pub(super) fn list(&mut self, folder: &Path) {
        if fs::is_dir(folder) {
            self.0.entry(folder.to_path_buf()).or_default().listed = true;
        }
    }

    /// 并入另一个插件读过的目录。
    pub(super) fn merge(&mut self, other: &Self) {
        for (dir, more) in &other.0 {
            let names = self.0.entry(dir.clone()).or_default();
            names.listed |= more.listed;
            names.all |= more.all;
            names.docs |= more.docs;
            names.files.extend(more.files.iter().cloned());
            names.dirs.extend(more.dirs.iter().cloned());
        }
    }

    /// 返回读过的各目录。
    pub(crate) fn dirs(&self) -> impl Iterator<Item = &Path> {
        self.0.keys().map(PathBuf::as_path)
    }

    /// `path` 的变化是否影响读取的结果：它是读过的目录中读取的一项。`structural` 为这次
    /// 变化是否为出现、消失或改名。
    pub(crate) fn concerns(&self, path: &Path, structural: bool) -> bool {
        let Some((names, name)) = path
            .parent()
            .and_then(|dir| Some((self.0.get(dir)?, path.file_name()?.to_str()?)))
        else {
            return false;
        };
        let lower = name.to_lowercase();
        names.all
            || (names.docs && docs::is_doc_name(name))
            || names.files.contains(&lower)
            || (structural && (names.listed || names.dirs.contains(&lower)))
    }
}

/// 返回 `path` 解析符号链接后的路径，它不是 `root` 之内的目录时为 `None`。
fn inside(root: &Path, path: &Path) -> Option<PathBuf> {
    let real = canonicalize(path).ok()?;
    (real.starts_with(root) && fs::is_dir(&real)).then_some(real)
}

/// 返回清单 `plugin` 引用、读取插件时读入的各文件相对于插件目录的路径。
fn referenced(plugin: &Plugin) -> impl Iterator<Item = &Path> {
    let grammars =
        (plugin.definitions.iter()).filter_map(|spec| spec.grammar.as_ref()?.as_ref().ok());
    fn file(icon: &Option<ButtonIcon>) -> Option<&PathBuf> {
        match icon {
            Some(ButtonIcon::File(path)) => Some(path),
            _ => None,
        }
    }
    let icons = (plugin
        .buttons
        .iter()
        .filter_map(|button| file(&button.icon)))
    .chain(plugin.pages.iter().filter_map(|page| file(&page.icon)));
    // 与当前版本不兼容的插件只读清单、译文和文档。
    (plugin.compatible.then_some(()).into_iter()).flat_map(move |()| {
        (plugin.themes.iter())
            .chain(grammars.clone())
            .chain(&plugin.grammar_fragments)
            .chain(plugin.snippets.iter().map(|file| &file.path))
            .chain(icons.clone())
            .chain(plugin.file_icons.iter().map(|entry| &entry.icon))
            .chain(plugin.localizations.iter().map(|pack| &pack.path))
            .map(PathBuf::as_path)
    })
}
