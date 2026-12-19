//! 文件与文件夹输入的候选默认值。
//!
//! 候选路径与 `projectFiles` 一同在后台检查，结果随根目录的检查结果缓存。打开对话框或按记住的值
//! 运行命令时只读取缓存，结果尚未就绪时按没有匹配处理。

use std::collections::{BTreeSet, HashMap};

use winc_backend::fs::Kind;
use winc_config::Json;
use winc_config::plugin::{self, Input, InputType, segment_matches};

use super::interface::Listings;
use super::*;

/// 一个候选路径及其要求的种类与扩展名。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::app) struct Candidate {
    pattern: String,
    folder: bool,
    extensions: Vec<String>,
}

/// 每个有匹配的候选路径对应的第一个匹配，相对于项目目录，以 `/` 分隔。
pub(in crate::app) type CandidateMatches = HashMap<Candidate, String>;

/// 符号链接所指对象的种类，无法读取时为 `None`。
type LinkKinds = HashMap<PathBuf, Option<Kind>>;

impl Candidate {
    fn of(spec: &Input, pattern: &str) -> Self {
        let folder = spec.kind == InputType::Folder;
        Self {
            pattern: pattern.to_owned(),
            folder,
            extensions: if folder {
                Vec::new()
            } else {
                spec.extensions.clone()
            },
        }
    }

    /// 最后一段的条目是否满足要求。符号链接按所指对象的种类判断。
    fn accepts(&self, name: &str, path: &Path, kind: Kind, links: &mut LinkKinds) -> bool {
        let kind = match kind {
            Kind::Symlink => *links
                .entry(path.to_path_buf())
                .or_insert_with(|| fs::metadata(path).ok().map(|metadata| metadata.kind)),
            other => Some(other),
        };
        if self.folder {
            kind == Some(Kind::Dir)
        } else {
            kind == Some(Kind::File) && plugin::matches_extension(&self.extensions, name)
        }
    }
}

/// 把输入声明的候选路径加入需要检查的集合。
pub(super) fn add_candidates(out: &mut BTreeSet<Candidate>, inputs: &[Input]) {
    for spec in inputs {
        out.extend(
            spec.default_candidates()
                .map(|pattern| Candidate::of(spec, pattern)),
        );
    }
}

/// 在 `root` 下查找每个候选路径的第一个匹配。
///
/// 同一段有多项匹配时按名称的字节序逐个尝试，中间各段须为目录或符号链接。列出的目录计入
/// `listings` 的上限，超出上限的目录按空目录处理。
pub(super) fn find_all(
    root: &Path,
    candidates: &BTreeSet<Candidate>,
    listings: &mut Listings,
) -> CandidateMatches {
    let mut links = LinkKinds::new();
    candidates
        .iter()
        .filter_map(|candidate| {
            let segments: Vec<&str> = candidate.pattern.split('/').collect();
            let found = walk(candidate, root, &segments, "", listings, &mut links)?;
            Some((candidate.clone(), found))
        })
        .collect()
}

fn walk(
    candidate: &Candidate,
    dir: &Path,
    segments: &[&str],
    prefix: &str,
    listings: &mut Listings,
    links: &mut LinkKinds,
) -> Option<String> {
    let (segment, rest) = segments.split_first()?;
    let matched: Vec<(String, PathBuf, Kind)> = listings
        .get(dir)?
        .iter()
        .filter(|(name, _, _)| segment_matches(segment, name))
        .cloned()
        .collect();
    for (name, path, kind) in matched {
        let relative = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if rest.is_empty() {
            if candidate.accepts(&name, &path, kind, links) {
                return Some(relative);
            }
        } else if matches!(kind, Kind::Dir | Kind::Symlink)
            && let Some(found) = walk(candidate, &path, rest, &relative, listings, links)
        {
            return Some(found);
        }
    }
    None
}

/// 按声明顺序返回第一个有匹配的候选路径，没有匹配或检查结果不可用时返回 `None`。
pub(super) fn resolve(spec: &Input, found: Option<&CandidateMatches>) -> Option<Json> {
    let found = found?;
    spec.default_candidates()
        .find_map(|pattern| found.get(&Candidate::of(spec, pattern)))
        .map(|path| Json::String(path.clone()))
}

impl App {
    /// 返回项目目录 `root` 下候选路径的检查结果，结果尚未就绪或属于其他目录时为 `None`。
    pub(in crate::app) fn plugin_candidate_matches(
        &self,
        root: &Path,
    ) -> Option<&CandidateMatches> {
        self.plugins.as_ref()?.interface.candidate_matches(root)
    }
}
