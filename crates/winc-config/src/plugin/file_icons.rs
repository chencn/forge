//! 清单中的文件图标：把扩展名和完整文件名对应到插件目录中的 SVG 文件。

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::interface::svg_path;
use super::issue::{Expected, Issue, Reason, required, strings, unknown_keys};
use super::keys::FILE_ICON_FIELDS;
use super::{Json, check_extensions, check_file_names};

/// 一个条目中 `extensions` 与 `fileNames` 各自最多的项数。
pub const MAX_FILE_ICON_NAMES: usize = 128;

/// 一个文件图标条目：一个 SVG 文件，及其应用到的扩展名和完整文件名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileIcon {
    /// 相对于插件目录的 SVG 文件。
    pub icon: PathBuf,
    /// 小写的无点号扩展名，可含多段。
    pub extensions: Vec<String>,
    /// 完整文件名，区分大小写。
    pub file_names: Vec<String>,
}

/// 同一份清单中已被条目占用的扩展名（小写）与完整文件名。
#[derive(Debug, Default)]
pub(super) struct Taken {
    extensions: BTreeSet<String>,
    file_names: BTreeSet<String>,
}

impl FileIcon {
    pub(super) fn parse(
        item: &Json,
        taken: &mut Taken,
        notes: &mut Vec<Issue>,
    ) -> Result<Self, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        notes.extend(unknown_keys(item, FILE_ICON_FIELDS));
        let icon = svg_path(required(item, "icon")?).map_err(|issue| issue.at("icon"))?;
        let mut extensions = strings(item, "extensions")?;
        check_extensions(&extensions).map_err(|issue| issue.at("extensions"))?;
        let file_names = strings(item, "fileNames")?;
        check_file_names(&file_names).map_err(|issue| issue.at("fileNames"))?;
        for (list, key) in [
            (extensions.len(), "extensions"),
            (file_names.len(), "fileNames"),
        ] {
            if list > MAX_FILE_ICON_NAMES {
                return Err(Issue::from(Reason::TooMany(MAX_FILE_ICON_NAMES)).at(key));
            }
        }
        if extensions.is_empty() && file_names.is_empty() {
            return Err(Reason::NeedsAny(&["extensions", "fileNames"]).into());
        }
        extensions
            .iter_mut()
            .for_each(|ext| ext.make_ascii_lowercase());
        let mut own = Taken::default();
        for (index, ext) in extensions.iter().enumerate() {
            if taken.extensions.contains(ext) || !own.extensions.insert(ext.clone()) {
                let issue = Issue::from(Reason::Duplicate(ext.clone()));
                return Err(issue.index(index).at("extensions"));
            }
        }
        for (index, name) in file_names.iter().enumerate() {
            if taken.file_names.contains(name) || !own.file_names.insert(name.clone()) {
                let issue = Issue::from(Reason::Duplicate(name.clone()));
                return Err(issue.index(index).at("fileNames"));
            }
        }
        taken.extensions.extend(own.extensions);
        taken.file_names.extend(own.file_names);
        Ok(Self {
            icon,
            extensions,
            file_names,
        })
    }
}
