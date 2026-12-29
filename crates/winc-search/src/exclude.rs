//! 文件树、快速打开、全局搜索和目录监视排除的条目（`files.exclude`）。
//!
//! 规则按 `.gitignore` 的写法：不含 `/` 的写法匹配任意一层的同名项，`!` 开头的写法重新收录。
//! 各根目录的规则由打开它的窗口登记（[`set_exclude`]），遍历、列目录和监视时按路径所在的根目录
//! 取用（[`rules_for`]）；没有登记的路径使用 [`DEFAULT_EXCLUDE`]。远端的搜索把规则随条件传给
//! 远端的服务进程，由它在远端登记。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use ignore::gitignore::{Gitignore, GitignoreBuilder};

/// 默认排除的条目：版本库的元数据、IDE 的工程目录、系统和工具生成的缓存。
pub const DEFAULT_EXCLUDE: &[&str] = &[
    ".git",
    ".svn",
    ".hg",
    ".idea",
    ".DS_Store",
    "__pycache__",
    ".mypy_cache",
    ".pytest_cache",
];

/// 一个根目录的规则：写法和编译好的匹配器。默认为 [`DEFAULT_EXCLUDE`]。
#[derive(Clone, Default)]
pub struct Rules {
    /// 登记时的写法；用默认规则时为 `None`。
    patterns: Option<Arc<[String]>>,
    /// 按写法编译的匹配器；用默认规则时为 `None`，按名字比较。
    matcher: Option<Arc<Gitignore>>,
}

impl Rules {
    /// 按根目录 `root` 编译一组 `.gitignore` 写法的模式，返回规则与无法理解的写法。
    pub fn compile(root: &Path, patterns: &[String]) -> (Self, Vec<String>) {
        let mut builder = GitignoreBuilder::new(root);
        let mut invalid = Vec::new();
        for pattern in patterns.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
            if builder.add_line(None, pattern).is_err() {
                invalid.push(pattern.to_owned());
            }
        }
        // 写法逐条加入时已检查过，编译只会因为同样的原因失败：失败时排除的条目为空。
        let matcher = builder.build().unwrap_or_else(|_| Gitignore::empty());
        let rules = Self {
            patterns: Some(patterns.into()),
            matcher: Some(Arc::new(matcher)),
        };
        (rules, invalid)
    }

    /// 是否不列出 `path`（`dir` 为真时是目录）；`path` 是绝对路径，或相对于登记的根目录。
    pub fn excludes(&self, path: &Path, dir: bool) -> bool {
        match &self.matcher {
            Some(matcher) => matcher.matched(path, dir).is_ignore(),
            None => path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| DEFAULT_EXCLUDE.contains(&name)),
        }
    }

    /// 是否不列出目录 `parent` 中名为 `name` 的子项（`dir` 为真时是目录）。
    ///
    /// 默认规则只比较名字，不拼接路径：列目录时逐项调用。
    pub fn excludes_child(&self, parent: &Path, name: &str, dir: bool) -> bool {
        match &self.matcher {
            Some(matcher) => matcher.matched(parent.join(name), dir).is_ignore(),
            None => DEFAULT_EXCLUDE.contains(&name),
        }
    }

    /// 是否不列出 `path` 或它的某一级上级目录（位于根目录之下的部分）；`dir` 指明 `path` 本身
    /// 是否为目录。
    pub fn excludes_path(&self, root: &Path, path: &Path, dir: bool) -> bool {
        let Ok(relative) = path.strip_prefix(root) else {
            return self.excludes(path, dir);
        };
        let parts: Vec<_> = relative.components().collect();
        if parts.is_empty() {
            return self.excludes(path, dir);
        }
        let mut at = root.to_path_buf();
        parts.iter().enumerate().any(|(i, part)| {
            at.push(part);
            self.excludes(&at, dir || i + 1 < parts.len())
        })
    }

    /// 是否不列出 `path` 或它的某一级上级目录（位于根目录之下的部分）。
    pub fn excludes_any(&self, root: &Path, path: &Path) -> bool {
        self.excludes_path(root, path, false)
    }

    /// 登记时的写法；用默认规则时为 `None`。
    pub fn patterns(&self) -> Option<&[String]> {
        self.patterns.as_deref()
    }
}

/// 各根目录登记的规则，按路径排序；查找时取包含路径的最深一个。
static REGISTERED: LazyLock<RwLock<BTreeMap<PathBuf, Rules>>> = LazyLock::new(Default::default);

/// 为根目录 `root` 登记规则 `patterns`；为 `None` 时恢复默认规则。返回无法理解的写法。
///
/// 规则对之后的遍历、列目录和监视生效，已经列出的内容由调用方刷新。
pub fn set_exclude(root: &Path, patterns: Option<&[String]>) -> Vec<String> {
    let mut registered = REGISTERED.write().unwrap_or_else(PoisonError::into_inner);
    let Some(patterns) = patterns else {
        registered.remove(root);
        return Vec::new();
    };
    let (rules, invalid) = Rules::compile(root, patterns);
    registered.insert(root.to_path_buf(), rules);
    invalid
}

/// 返回 `path` 所在的根目录及其规则：包含 `path` 的最深的已登记根目录；都不包含时为（`path`，
/// 默认规则）。
pub fn rules_for(path: &Path) -> (PathBuf, Rules) {
    let registered = REGISTERED.read().unwrap_or_else(PoisonError::into_inner);
    let found = (registered.iter().rev()).find(|(root, _)| path.starts_with(root));
    match found {
        Some((root, rules)) => (root.clone(), rules.clone()),
        None => (path.to_path_buf(), Rules::default()),
    }
}

/// 是否不列出 `path`（`dir` 为真时是目录），按它所在的根目录的规则（见 [`rules_for`]）。
pub fn excluded(path: &Path, dir: bool) -> bool {
    rules_for(path).1.excludes(path, dir)
}

#[cfg(test)]
mod tests;
