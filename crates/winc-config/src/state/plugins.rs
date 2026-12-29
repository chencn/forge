//! 插件权限批准记录与 Git 安装来源在状态文件中的读写。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::State;
use crate::json::Json;

/// 用户批准的插件版本与权限记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PluginApproval {
    pub version: String,
    pub declared: Vec<crate::plugin::Permission>,
    pub granted: Vec<crate::plugin::Permission>,
    /// 开发插件新声明、等待用户允许的权限，与用户撤销的权限分开记录。
    pub pending: Vec<crate::plugin::Permission>,
}

/// 插件批准记录的归属。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApprovalKey<'a> {
    /// 插件标识。
    pub id: &'a str,
    /// 开发插件所在的目录，已安装的插件为 `None`。开发插件按目录单独记录批准，与同一标识的
    /// 已安装插件互不影响。
    pub development: Option<&'a Path>,
}

impl<'a> From<&'a str> for ApprovalKey<'a> {
    fn from(id: &'a str) -> Self {
        Self {
            id,
            development: None,
        }
    }
}

impl<'a> From<&&'a str> for ApprovalKey<'a> {
    fn from(id: &&'a str) -> Self {
        Self::from(*id)
    }
}

impl<'a> From<&'a String> for ApprovalKey<'a> {
    fn from(id: &'a String) -> Self {
        Self::from(id.as_str())
    }
}

/// 全部批准记录：已安装的插件按标识保存，开发插件按目录保存并附带标识。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct PluginApprovals {
    installed: BTreeMap<String, PluginApproval>,
    development: BTreeMap<PathBuf, (String, PluginApproval)>,
}

impl PluginApprovals {
    fn get(&self, key: ApprovalKey<'_>) -> Option<&PluginApproval> {
        match key.development {
            None => self.installed.get(key.id),
            Some(folder) => (self.development.get(folder))
                .filter(|(id, _)| id == key.id)
                .map(|(_, approval)| approval),
        }
    }

    fn get_mut(&mut self, key: ApprovalKey<'_>) -> Option<&mut PluginApproval> {
        match key.development {
            None => self.installed.get_mut(key.id),
            Some(folder) => (self.development.get_mut(folder))
                .filter(|(id, _)| id == key.id)
                .map(|(_, approval)| approval),
        }
    }

    fn insert(&mut self, key: ApprovalKey<'_>, approval: PluginApproval) {
        match key.development {
            None => {
                self.installed.insert(key.id.to_owned(), approval);
            }
            Some(folder) => {
                let record = (key.id.to_owned(), approval);
                self.development.insert(folder.to_path_buf(), record);
            }
        }
    }

    /// 删除记录。开发插件按目录删除，不论记下的标识。
    fn remove(&mut self, key: ApprovalKey<'_>) {
        match key.development {
            None => self.installed.remove(key.id),
            Some(folder) => self
                .development
                .remove(folder)
                .map(|(_, approval)| approval),
        };
    }
}

/// 已安装的市场插件在最近一次成功读取索引时的状态。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum RegistryStatus {
    /// 正常提供安装和更新。
    #[default]
    Active,
    /// 已弃用，可选替代插件 ID。
    Deprecated(Option<String>),
    /// 已停止分发，但不影响本地使用。
    Unlisted,
    /// 当前安装的提交已被撤销。
    Blocked,
}

/// 市场安装时固定的 GitHub 数字身份，仓库更名不影响匹配。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RegistrySource {
    /// 所有者和仓库的数字 ID。旧记录仅能按原 URL 匹配。
    pub identity: Option<(u64, u64)>,
    /// 已安装提交的状态，断网时保留。
    pub status: RegistryStatus,
}

/// 从 Git 仓库安装的插件来源信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSource {
    /// 克隆插件所使用的 `https://` 地址。
    pub url: String,
    /// 已安装的插件内容对应的提交号：克隆时的 `HEAD`。之后的检查发现插件目录在远端更新的提交
    /// 中没有变化时，改为该提交。
    pub commit: String,
    /// 从市场安装时只允许更新到索引指定的提交。
    pub registry: Option<Box<RegistrySource>>,
    /// 插件在仓库中的相对目录，插件位于仓库根目录时为 `None`。
    pub path: Option<String>,
}

impl PluginSource {
    /// 两条安装记录是否共享权限和机密设置。
    pub fn same_origin(&self, other: &Self) -> bool {
        match (&self.registry, &other.registry) {
            (Some(a), Some(b)) if a.identity.is_some() && b.identity.is_some() => {
                a.identity == b.identity
            }
            (None, None) | (Some(_), Some(_)) => self.same_repository(&other.url),
            _ => false,
        }
    }

    /// 来自市场时，返回最近一次成功核验的状态。
    pub fn registry_status(&self) -> Option<&RegistryStatus> {
        self.registry.as_ref().map(|record| &record.status)
    }

    /// 返回用于比较仓库是否相同的地址：去掉末尾的 `/` 与 `.git`，主机名转为小写。GitHub 的所有者
    /// 和仓库名不区分大小写，主机为 `github.com` 时路径同样转为小写。
    pub fn repository(&self) -> String {
        normalize_git_url(&self.url)
    }

    /// 来源是否为仓库地址 `url`，比较方式同 [`PluginSource::repository`]。
    pub fn same_repository(&self, url: &str) -> bool {
        self.repository() == normalize_git_url(url)
    }
}

/// 判断 `path` 能否作为插件在仓库中的子目录名：单段目录名或 plugins 下的一级目录。
fn valid_source_path(path: &str) -> bool {
    let name = path.strip_prefix("plugins/").unwrap_or(path);
    !name.starts_with('.') && !name.contains('/') && crate::plugin::relative_path(path).is_some()
}

fn valid_commit(commit: &str) -> bool {
    (4..=64).contains(&commit.len()) && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

fn normalize_git_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    let trimmed = trimmed
        .len()
        .checked_sub(4)
        .filter(|&start| {
            trimmed
                .get(start..)
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".git"))
        })
        .and_then(|start| trimmed.get(..start))
        .map_or(trimmed, |prefix| prefix.trim_end_matches('/'));
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return trimmed.to_owned();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let authority = authority.to_ascii_lowercase();
    if authority == "github.com" {
        return format!("https://{authority}{}", tail.to_ascii_lowercase());
    }
    format!("https://{authority}{tail}")
}

/// 读出一条批准记录的版本与权限，格式无效时返回 `None`。
fn read_approval(item: &Json) -> Option<PluginApproval> {
    let version = item.get("version")?.as_str()?.to_owned();
    let read = |value: &Json| {
        value
            .as_array()?
            .iter()
            .map(crate::plugin::Permission::from_json)
            .collect::<Option<Vec<_>>>()
    };
    let declared = read(item.get("permissions")?)?;
    let mut granted = match item.get("granted") {
        Some(value) => read(value)?,
        None => declared.clone(),
    };
    granted.retain(|permission| declared.contains(permission));
    let mut pending = match item.get("pending") {
        Some(value) => read(value)?,
        None => Vec::new(),
    };
    pending.retain(|permission| declared.contains(permission) && !granted.contains(permission));
    Some(PluginApproval {
        version,
        declared,
        granted,
        pending,
    })
}

/// 从状态文件的根对象读出 `approvedPlugins` 与 `developmentPlugins`。
pub(super) fn read_approved_plugins(root: &BTreeMap<String, Json>) -> PluginApprovals {
    let object = |key: &str| {
        root.get(key)
            .and_then(Json::as_object)
            .into_iter()
            .flatten()
    };
    let installed = object("approvedPlugins")
        .filter(|(id, _)| crate::plugin::valid_id(id))
        .filter_map(|(id, item)| Some((id.clone(), read_approval(item)?)))
        .collect();
    let development = object("developmentPlugins")
        .filter_map(|(folder, item)| {
            let id = item
                .get("id")?
                .as_str()
                .filter(|id| crate::plugin::valid_id(id))?;
            let record = (id.to_owned(), read_approval(item)?);
            Some((PathBuf::from(folder), record))
        })
        .collect();
    PluginApprovals {
        installed,
        development,
    }
}

/// 从状态文件的根对象读出 `pluginSources` 中各插件目录的树对象号，只保留 `sources` 中位于
/// 仓库子目录的插件。
pub(super) fn read_plugin_trees(
    root: &BTreeMap<String, Json>,
    sources: &BTreeMap<String, PluginSource>,
) -> BTreeMap<String, String> {
    root.get("pluginSources")
        .and_then(Json::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(id, item)| {
            sources.get(id)?.path.as_ref()?;
            let tree = item
                .get("tree")?
                .as_str()
                .filter(|tree| valid_commit(tree))?;
            Some((id.clone(), tree.to_owned()))
        })
        .collect()
}

/// 从状态文件的根对象读出 `pluginSources`。
pub(super) fn read_plugin_sources(root: &BTreeMap<String, Json>) -> BTreeMap<String, PluginSource> {
    root.get("pluginSources")
        .and_then(Json::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(id, item)| {
            if !crate::plugin::valid_id(id) {
                return None;
            }
            let url = item
                .get("url")?
                .as_str()
                .filter(|url| crate::plugin::valid_git_url(url))?;
            let commit = item
                .get("commit")?
                .as_str()
                .filter(|commit| valid_commit(commit))?;
            // 子目录名无效时视为没有记录，更新时按标识在仓库中查找。
            let path = item
                .get("path")
                .and_then(Json::as_str)
                .filter(|path| valid_source_path(path))
                .map(str::to_owned);
            Some((
                id.clone(),
                PluginSource {
                    registry: (item.get("registry").and_then(Json::as_bool) == Some(true)).then(
                        || {
                            let number = |name| {
                                item.get(name)?
                                    .as_str()?
                                    .parse::<u64>()
                                    .ok()
                                    .filter(|n| *n > 0)
                            };
                            let status = match item.get("status").and_then(Json::as_str) {
                                Some("blocked") => RegistryStatus::Blocked,
                                Some("unlisted") => RegistryStatus::Unlisted,
                                Some("deprecated") => RegistryStatus::Deprecated(
                                    item.get("replacement")
                                        .and_then(Json::as_str)
                                        .filter(|s| crate::plugin::valid_id(s))
                                        .map(str::to_owned),
                                ),
                                _ => RegistryStatus::Active,
                            };
                            Box::new(RegistrySource {
                                identity: number("ownerId").zip(number("repositoryId")),
                                status,
                            })
                        },
                    ),
                    url: url.to_owned(),
                    commit: commit.to_owned(),
                    path,
                },
            ))
        })
        .collect()
}

/// 返回一条批准记录在状态文件中的字段，`id` 为开发插件记下的标识。
fn approval_fields(approval: &PluginApproval, id: Option<&str>) -> Json {
    let permissions = |list: &[crate::plugin::Permission]| {
        Json::Array(
            list.iter()
                .map(crate::plugin::Permission::to_json)
                .collect(),
        )
    };
    let mut item = Vec::new();
    if let Some(id) = id {
        item.push(("id", Json::String(id.to_owned())));
    }
    item.extend([
        ("version", Json::String(approval.version.clone())),
        ("permissions", permissions(&approval.declared)),
        ("granted", permissions(&approval.granted)),
    ]);
    if !approval.pending.is_empty() {
        item.push(("pending", permissions(&approval.pending)));
    }
    Json::object(item)
}

/// 返回 `approvedPlugins` 与 `developmentPlugins` 在状态文件中的 JSON 表示，没有记录的一项省略。
pub(super) fn approved_plugins_json(approved: &PluginApprovals) -> Vec<(&'static str, Json)> {
    let mut fields = Vec::new();
    if !approved.installed.is_empty() {
        let plugins = (approved.installed.iter())
            .map(|(id, approval)| (id.as_str(), approval_fields(approval, None)));
        fields.push(("approvedPlugins", Json::object(plugins)));
    }
    if !approved.development.is_empty() {
        let folders = (approved.development.iter()).map(|(folder, (id, approval))| {
            let folder = folder.to_string_lossy().into_owned();
            (folder, approval_fields(approval, Some(id)))
        });
        fields.push(("developmentPlugins", Json::object(folders)));
    }
    fields
}

/// 返回 `pluginSources` 在状态文件中的 JSON 表示。
pub(super) fn plugin_sources_json(
    sources: &BTreeMap<String, PluginSource>,
    trees: &BTreeMap<String, String>,
) -> Option<Json> {
    if sources.is_empty() {
        return None;
    }
    let items = sources.iter().map(|(id, source)| {
        let mut item = vec![
            ("url", Json::String(source.url.clone())),
            ("commit", Json::String(source.commit.clone())),
        ];
        if let Some(registry) = &source.registry {
            item.push(("registry", Json::Bool(true)));
            if let Some((owner, repo)) = registry.identity {
                item.push(("ownerId", Json::String(owner.to_string())));
                item.push(("repositoryId", Json::String(repo.to_string())));
            }
            match &registry.status {
                RegistryStatus::Active => {}
                RegistryStatus::Deprecated(replacement) => {
                    item.push(("status", Json::String("deprecated".into())));
                    if let Some(id) = replacement {
                        item.push(("replacement", Json::String(id.clone())));
                    }
                }
                RegistryStatus::Unlisted => item.push(("status", Json::String("unlisted".into()))),
                RegistryStatus::Blocked => item.push(("status", Json::String("blocked".into()))),
            }
        }
        if let Some(path) = &source.path {
            item.push(("path", Json::String(path.clone())));
        }
        if let Some(tree) = trees.get(id) {
            item.push(("tree", Json::String(tree.clone())));
        }
        (id.as_str(), Json::object(item))
    });
    Some(Json::object(items))
}

impl State {
    /// 从另一份运行状态同步插件批准、来源、按项目的设置与默认视图记录（用于窗口间立即生效）。
    pub fn adopt_plugin_approvals(&mut self, other: &State) {
        self.approved_plugins = other.approved_plugins.clone();
        self.plugin_sources = other.plugin_sources.clone();
        self.plugin_trees = other.plugin_trees.clone();
        self.file_page_defaults = other.file_page_defaults.clone();
        self.preview_defaults = other.preview_defaults.clone();
        self.file_pages_off = other.file_pages_off.clone();
        self.language_plugins = other.language_plugins.clone();
        self.plugin_settings = other.plugin_settings.clone();
    }

    /// 返回此版本和权限声明已获批准的权限子集。
    pub fn plugin_grants<'k>(
        &self,
        key: impl Into<ApprovalKey<'k>>,
        version: &str,
        permissions: &[crate::plugin::Permission],
    ) -> Option<&[crate::plugin::Permission]> {
        let approval = self.approved_plugins.get(key.into())?;
        (approval.version == version && approval.declared == permissions)
            .then_some(approval.granted.as_slice())
    }

    /// 保存插件的权限声明。初次批准时授予所有声明的权限。再次批准（例如版本变化之后）时，之前
    /// 声明过但已撤销的权限仍声明的，保持撤销。
    pub fn approve_plugin<'k>(
        &mut self,
        key: impl Into<ApprovalKey<'k>>,
        version: &str,
        permissions: &[crate::plugin::Permission],
    ) {
        let key = key.into();
        let revoked = |permission: &crate::plugin::Permission| {
            self.approved_plugins.get(key).is_some_and(|old| {
                old.declared.contains(permission) && !old.granted.contains(permission)
            })
        };
        let granted = (permissions.iter())
            .filter(|permission| !revoked(permission))
            .cloned()
            .collect();
        self.approved_plugins.insert(
            key,
            PluginApproval {
                version: version.to_owned(),
                declared: permissions.to_vec(),
                granted,
                pending: Vec::new(),
            },
        );
    }

    /// 把 `key` 已有的批准改记为版本 `version` 和权限声明 `permissions`，用于开发中的插件。
    ///
    /// 仍声明的已授予权限保持授予，不再声明的权限移除，新声明的权限不授予而记为等待允许。
    /// 返回全部等待允许的权限，没有批准记录时返回 `None`。
    pub fn carry_plugin_approval<'k>(
        &mut self,
        key: impl Into<ApprovalKey<'k>>,
        version: &str,
        permissions: &[crate::plugin::Permission],
    ) -> Option<Vec<crate::plugin::Permission>> {
        let approval = self.approved_plugins.get_mut(key.into())?;
        let added: Vec<_> = (permissions.iter())
            .filter(|permission| !approval.declared.contains(permission))
            .cloned()
            .collect();
        approval
            .granted
            .retain(|permission| permissions.contains(permission));
        approval
            .pending
            .retain(|permission| permissions.contains(permission));
        approval.pending.extend(added);
        approval.version = version.to_owned();
        approval.declared = permissions.to_vec();
        Some(approval.pending.clone())
    }

    /// 返回此版本和权限声明中等待用户允许的权限。
    pub fn plugin_pending<'k>(
        &self,
        key: impl Into<ApprovalKey<'k>>,
        version: &str,
        permissions: &[crate::plugin::Permission],
    ) -> Option<&[crate::plugin::Permission]> {
        let approval = self.approved_plugins.get(key.into())?;
        (approval.version == version && approval.declared == permissions)
            .then_some(approval.pending.as_slice())
    }

    /// 调整已批准的插件的一项权限，该权限不再等待允许。
    pub fn set_plugin_grant<'k>(
        &mut self,
        key: impl Into<ApprovalKey<'k>>,
        version: &str,
        permissions: &[crate::plugin::Permission],
        permission: &crate::plugin::Permission,
        grant: bool,
    ) {
        let key = key.into();
        if self.plugin_grants(key, version, permissions).is_none()
            || !permissions.contains(permission)
        {
            return;
        }
        let Some(approval) = self.approved_plugins.get_mut(key) else {
            return;
        };
        approval.granted.retain(|entry| entry != permission);
        approval.pending.retain(|entry| entry != permission);
        if grant {
            approval.granted.push(permission.clone());
        }
    }

    /// 删除已移除插件的批准记录。
    pub fn forget_plugin_approval<'k>(&mut self, key: impl Into<ApprovalKey<'k>>) {
        self.approved_plugins.remove(key.into());
    }

    /// 返回从 Git 安装的插件来源信息。
    pub fn plugin_source(&self, id: &str) -> Option<&PluginSource> {
        self.plugin_sources.get(id)
    }

    /// 判断已记录的 Git 来源中是否包含仓库地址 `url`。
    pub fn has_plugin_source_url(&self, url: &str) -> bool {
        (self.plugin_sources.values()).any(|source| source.same_repository(url))
    }

    /// 记录插件的 Git 安装来源、提交号与插件在仓库中的子目录名，原有的树对象号一并删除。
    pub fn set_plugin_source(&mut self, id: &str, url: &str, commit: &str, path: Option<&str>) {
        self.record_plugin_source(
            id,
            PluginSource {
                url: url.to_owned(),
                commit: commit.to_owned(),
                path: path.map(str::to_owned),
                registry: None,
            },
        );
    }

    /// 保存已安装的来源，保留市场固定版本与手动 Git 安装的区别。
    pub fn record_plugin_source(&mut self, id: &str, mut source: PluginSource) {
        if !crate::plugin::valid_id(id) || source.url.is_empty() || !valid_commit(&source.commit) {
            return;
        }
        source.path = source.path.filter(|path| valid_source_path(path));
        self.plugin_trees.remove(id);
        self.plugin_sources.insert(id.to_owned(), source);
    }

    /// 删除插件的 Git 安装来源记录。
    pub fn forget_plugin_source(&mut self, id: &str) {
        self.plugin_sources.remove(id);
        self.plugin_trees.remove(id);
    }

    /// 返回位于仓库子目录的插件目录在已记录提交中的 Git 树对象号，没有记下时返回 `None`。
    pub fn plugin_source_tree(&self, id: &str) -> Option<&str> {
        self.plugin_trees.get(id).map(String::as_str)
    }

    /// 记下插件目录在已记录提交中的 Git 树对象号。插件没有来源记录或位于仓库根目录时不记录。
    pub fn set_plugin_source_tree(&mut self, id: &str, tree: &str) {
        let in_folder = self
            .plugin_sources
            .get(id)
            .is_some_and(|source| source.path.is_some());
        if in_folder && valid_commit(tree) {
            self.plugin_trees.insert(id.to_owned(), tree.to_owned());
        }
    }

    /// 插件目录在远端的新提交 `to` 中没有变化：已记录的提交号仍为 `from` 时改为 `to`。
    pub fn advance_plugin_source(&mut self, id: &str, from: &str, to: &str) {
        if let Some(source) = self.plugin_sources.get_mut(id)
            && source.registry.is_none()
            && source.commit == from
            && valid_commit(to)
        {
            to.clone_into(&mut source.commit);
        }
    }

    /// 比较插件批准、项目启用决定、来源、更新检查记录、按项目的设置与关掉的文件页面。
    pub fn plugin_approvals_changed(&self, other: &Self) -> bool {
        self.approved_plugins != other.approved_plugins
            || !project_plugin_choices(self).eq(project_plugin_choices(other))
            || self.file_pages_off != other.file_pages_off
            || self.plugin_sources != other.plugin_sources
            || self.plugin_trees != other.plugin_trees
            || self.plugin_updates != other.plugin_updates
            || self.language_plugins != other.language_plugins
            || self.plugin_settings != other.plugin_settings
    }
}

// 项目插件决定沿用 `.winc/plugins/<id>` 命令槽，普通命令的批准不影响插件贡献。
fn project_plugin_choices(state: &State) -> impl Iterator<Item = &(PathBuf, String)> {
    state.approved_commands.iter().filter(|(path, _)| {
        path.parent()
            .is_some_and(|dir| dir.ends_with(".winc/plugins"))
    })
}
