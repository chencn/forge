//! 在后台检查项目根目录下存在哪些 `projectFiles` 路径，查找输入的候选默认值，并读取项目所在
//! 仓库远程地址中的主机。

use std::collections::HashMap;

use winc_backend::fs::Kind;
use winc_config::plugin::segment_matches;

use super::super::candidates::{self, Candidate, CandidateMatches};
use super::*;

/// 一次检查最多列出的目录数。
const MAX_LISTED_DIRECTORIES: usize = 256;

/// 在后台检查的项目根目录：存在的路径模式、候选路径的匹配、检查时列出过的目录及仓库远程地址
/// 中的主机。
#[derive(Debug)]
pub struct RootEntries {
    root: PathBuf,
    requested: Instant,
    next: Instant,
    matched: HashSet<String>,
    found: CandidateMatches,
    listed: HashSet<PathBuf>,
    /// 未要求读取时为 `None`。
    git_hosts: Option<Vec<String>>,
}

impl WindowInterface {
    pub(super) fn root_names(&self, root: Option<&Path>) -> Option<&HashSet<String>> {
        let entries = self.root.as_ref()?;
        (root == Some(entries.root.as_path())).then_some(&entries.matched)
    }

    /// 返回 `root` 所在仓库远程地址中的主机，尚未读取或读取的是其他目录时为 `None`。
    pub(super) fn root_git_hosts(&self, root: Option<&Path>) -> Option<&[String]> {
        let entries = self.root.as_ref()?;
        (root == Some(entries.root.as_path()))
            .then_some(entries.git_hosts.as_deref())
            .flatten()
    }

    /// 返回 `root` 下候选路径的匹配，尚未检查或检查的是其他目录时为 `None`。
    pub(in crate::app::plugins) fn candidate_matches(
        &self,
        root: &Path,
    ) -> Option<&CandidateMatches> {
        let entries = self.root.as_ref()?;
        (entries.root == root).then_some(&entries.found)
    }
}

/// 列出的一项：名称、完整路径及种类。种类不跟随符号链接。
type Listing = Vec<(String, PathBuf, Kind)>;

fn list(dir: &Path) -> Listing {
    let mut listing: Listing = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| {
            let path = entry.path();
            let name = winc_editor::file_name(&path).map_or_else(
                || entry.name.to_string_lossy().into_owned(),
                |name| name.into_owned(),
            );
            (name, path, entry.kind)
        })
        .collect();
    listing.sort_by(|(a, ..), (b, ..)| a.as_bytes().cmp(b.as_bytes()));
    listing
}

/// 一次检查中列出过的目录。每个目录至多列出一次，总数不超过 [`MAX_LISTED_DIRECTORIES`]。
#[derive(Default)]
pub(in crate::app::plugins) struct Listings(HashMap<PathBuf, Listing>);

impl Listings {
    /// 返回目录中按名称字节序排列的条目，目录数已达上限且该目录未列出过时返回 `None`。
    pub(in crate::app::plugins) fn get(&mut self, dir: &Path) -> Option<&Listing> {
        if !self.0.contains_key(dir) {
            if self.0.len() >= MAX_LISTED_DIRECTORIES {
                return None;
            }
            self.0.insert(dir.to_path_buf(), list(dir));
        }
        self.0.get(dir)
    }
}

/// 可以进入下一层的种类。符号链接按目录尝试列出。
fn enters(kind: Kind) -> bool {
    matches!(kind, Kind::Dir | Kind::Symlink)
}

/// 逐段匹配 `patterns`，再查找 `candidates`，两者共用列出目录的上限。
///
/// 返回存在的模式、候选路径的匹配及列出过的目录。
fn scan(
    root: &Path,
    patterns: &BTreeSet<String>,
    candidates: &BTreeSet<Candidate>,
) -> (HashSet<String>, CandidateMatches, HashSet<PathBuf>) {
    let mut listings = Listings::default();
    let mut matched = HashSet::new();
    for pattern in patterns {
        let segments: Vec<&str> = pattern.split('/').collect();
        let mut frontier = vec![root.to_path_buf()];
        for (index, segment) in segments.iter().enumerate() {
            let last = index + 1 == segments.len();
            let mut next = Vec::new();
            for dir in &frontier {
                let Some(listing) = listings.get(dir) else {
                    continue;
                };
                next.extend(
                    listing
                        .iter()
                        .filter(|(name, _, kind)| {
                            (last || enters(*kind)) && segment_matches(segment, name)
                        })
                        .map(|(_, path, _)| path.clone()),
                );
            }
            frontier = next;
            if frontier.is_empty() {
                break;
            }
        }
        if !frontier.is_empty() {
            matched.insert(pattern.clone());
        }
    }
    let found = candidates::find_all(root, candidates, &mut listings);
    (matched, found, listings.0.into_keys().collect())
}

impl App {
    pub(in crate::app) fn plugin_tracks_root(&self) -> bool {
        self.contributions()
            .is_some_and(|all| all.interface.tracks_root())
    }

    /// 是否有显示条件使用 `gitHosts`，仓库配置改变时需要重新读取远程地址。
    pub(in crate::app) fn plugin_tracks_git_hosts(&self) -> bool {
        self.contributions()
            .is_some_and(|all| all.interface.git_hosts)
    }

    /// 变化涉及上次检查列出过的目录或其中的一项时重新检查。
    pub(in crate::app) fn plugin_root_changed(&mut self, rescan: bool, paths: &[PathBuf]) {
        if !self.plugin_tracks_root() {
            return;
        }
        let Some(root) = self.editor.root() else {
            return;
        };
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let ui = &mut plugins.interface;
        let listed = ui.root.as_ref().map(|entries| &entries.listed);
        let touches = |path: &PathBuf| {
            path == root
                || path.parent() == Some(root)
                || listed.is_some_and(|listed| {
                    listed.contains(path) || path.parent().is_some_and(|dir| listed.contains(dir))
                })
        };
        if rescan || paths.iter().any(touches) {
            if self.link.proxy.is_some()
                && ui
                    .root_requested
                    .as_ref()
                    .is_some_and(|(dir, _)| dir == root)
            {
                ui.root_pending = true;
            } else {
                self.load_plugin_root();
            }
        }
    }

    /// 上一次检查已完成且间隔已过时处理暂存的变化。
    pub(in crate::app) fn plugin_root_tick(&mut self, now: Instant) -> Option<Instant> {
        let ui = &self.plugins.as_ref()?.interface;
        if !ui.root_pending {
            return None;
        }
        let (_, requested) = ui.root_requested.as_ref()?;
        let entries = ui.root.as_ref().filter(|e| e.requested == *requested)?;
        if now < entries.next {
            return Some(entries.next);
        }
        self.load_plugin_root();
        None
    }

    pub(in crate::app) fn load_plugin_root(&mut self) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let ui = &mut plugins.interface;
        ui.root_pending = false;
        let patterns = plugins.active.interface.project_files.clone();
        let candidates = plugins.active.interface.candidates.clone();
        let git_hosts = plugins.active.interface.git_hosts;
        let root = self
            .editor
            .root()
            .filter(|_| plugins.active.interface.tracks_root());
        if ui
            .root
            .as_ref()
            .is_some_and(|entries| Some(entries.root.as_path()) != root)
        {
            ui.root = None;
        }
        let Some(root) = root else {
            ui.root_requested = None;
            return;
        };
        let requested = Instant::now();
        ui.root_requested = Some((root.to_path_buf(), requested));
        ui.root_patterns.clone_from(&patterns);
        ui.root_candidates.clone_from(&candidates);
        ui.root_git_hosts = git_hosts;
        let root = root.to_path_buf();
        let load = move || {
            let start = Instant::now();
            let (matched, found, listed) = scan(&root, &patterns, &candidates);
            let git_hosts = git_hosts.then(|| winc_editor::git::remote_hosts(&root));
            let rest = winc_editor::rest_after(start.elapsed()).unwrap_or_default();
            RootEntries {
                root,
                requested,
                next: Instant::now() + rest,
                matched,
                found,
                listed,
                git_hosts,
            }
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let _ = proxy.send_event(UserEvent::PluginRootEntries(Box::new(load())));
            });
        } else {
            self.receive_plugin_root(load());
        }
    }

    pub(in crate::app) fn receive_plugin_root(&mut self, entries: RootEntries) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let ui = &mut plugins.interface;
        if ui.root_requested.as_ref().is_some_and(|(root, requested)| {
            *root == entries.root && *requested == entries.requested
        }) && self.editor.root() == Some(entries.root.as_path())
        {
            ui.root = Some(entries);
            ui.invalidate_buttons();
            self.request_redraw();
        }
    }
}
