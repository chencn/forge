//! 排除的条目（`files.exclude`）：按用户配置和各目录的项目配置（`.winc/config.json`）为打开的
//! 各个目录登记规则（见 [`set_exclude`]），规则变化后重新列出文件树、文件表和搜索结果。
//!
//! 远端目录的项目配置在后台读取并留存，格式化设置同样取自这里（见 [`App::remote_project`]）。

use std::collections::HashMap;
use std::sync::{Arc, mpsc};

use winc_config::{ConfigProblem, project_config_path};
use winc_editor::{DEFAULT_EXCLUDE, rules_for, set_exclude};
use winc_i18n::t;

use super::*;
use crate::app::lsp::{ProjectLspUpdate, ProjectStamp};

/// 远端配置读取的通用票据与语言服务器缓存的票据相互独立。
struct Read {
    root: PathBuf,
    ticket: Arc<()>,
    lsp: Option<(Arc<()>, ProjectStamp)>,
    config: Option<(Option<Config>, Vec<ConfigProblem>)>,
}

/// 远端目录的项目配置，在后台经连接读取。
pub(crate) struct RemoteProjects {
    /// 各目录最近一次读到的项目配置。
    configs: HashMap<PathBuf, Config>,
    /// 各目录最近一次通用读取；切换 LSP 模块不影响这份记录。
    reading: HashMap<PathBuf, Arc<()>>,
    /// 读取结果的通道：发送端交给工作线程，接收端由界面线程轮询。
    results: (mpsc::Sender<Read>, mpsc::Receiver<Read>),
}

impl Default for RemoteProjects {
    fn default() -> Self {
        Self {
            configs: HashMap::new(),
            reading: HashMap::new(),
            results: mpsc::channel(),
        }
    }
}

impl App {
    /// 为目录 `root` 登记规则：用户配置的规则（没有时为默认的名单），加上 `root` 的项目配置中的
    /// 规则。无法理解的写法在角落提示；返回规则是否与之前不同。
    ///
    /// 本机的目录就地读取项目配置。远端的目录在后台读取整个项目配置并留存，先按上次读到的
    /// 规则登记，读到不同的内容时再次登记（见 [`Self::poll_remote_projects`]）。
    pub(in crate::app) fn register_exclude(&mut self, root: &Path) -> bool {
        if winc_backend::is_remote(root)
            && !(self.lsp_enabled() && self.take_early_remote_read(root))
        {
            self.read_remote_project(root);
        }
        self.apply_exclude(root)
    }

    /// 远端项目配置由排除规则和等待该目录的语言服务器共用。
    pub(in crate::app) fn read_remote_project(&mut self, root: &Path) {
        let (sender, root) = (self.remote_projects.results.0.clone(), root.to_path_buf());
        let ticket = Arc::new(());
        self.remote_projects
            .reading
            .insert(root.clone(), ticket.clone());
        let lsp = self.lsp_enabled().then(|| self.begin_lsp_project(&root));
        self.spawn_blocking_then(UserEvent::ProjectConfigRead, move || {
            let lsp = lsp.map(|ticket| (ticket, ProjectStamp::read(&root)));
            let config = Config::load_project(&root);
            let _ = sender.send(Read {
                root,
                ticket,
                lsp,
                config,
            });
        });
    }

    /// 返回最近一次读到的远端目录 `root` 的项目配置，还没有读到或没有项目配置时返回 `None`。
    pub(in crate::app) fn remote_project(&self, root: &Path) -> Option<&Config> {
        self.remote_projects.configs.get(root)
    }

    /// 按已知的项目配置为 `root` 登记规则，返回规则是否与之前不同。
    fn apply_exclude(&mut self, root: &Path) -> bool {
        let (project, color, project_ignored_repos) = if winc_backend::is_remote(root) {
            let config = self.remote_project(root);
            (
                config.and_then(|config| config.files_exclude.clone()),
                config.and_then(|config| config.window_color),
                config.map_or_else(Vec::new, |config| config.git_ignored_repositories.clone()),
            )
        } else {
            let started = self.lsp_enabled().then(std::time::SystemTime::now);
            let mut read = Config::load_project(root);
            let missing = read.is_none();
            let lsp = started.and_then(|_| {
                let (config, problems) = read.as_mut()?;
                let config = config.as_mut()?;
                ProjectLspUpdate::checked(
                    std::mem::take(&mut config.lsp_servers),
                    std::mem::take(&mut config.lsp_select),
                    problems,
                )
            });
            let config = self.project_read(root, read);
            if let Some(started) = started {
                if let Some(update) = lsp {
                    self.read_lsp_project(root.to_owned(), Some((started, update)));
                } else {
                    let ticket = self.begin_lsp_project(root);
                    self.accept_lsp_project(
                        root,
                        &ticket,
                        if missing {
                            ProjectStamp::Missing
                        } else {
                            ProjectStamp::Unknown
                        },
                        missing.then(Default::default),
                    );
                }
            }
            config.map_or((None, None, Vec::new()), |c| {
                (c.files_exclude, c.window_color, c.git_ignored_repositories)
            })
        };
        if self.set_ignored_repositories(root, &project_ignored_repos)
            && self.editor.root().is_some()
        {
            self.git_ignored_repositories_changed();
        }
        let previous = match color {
            Some(rgb) => self.status.colors.insert(root.to_owned(), rgb),
            None => self.status.colors.remove(root),
        };
        if previous != color {
            self.request_redraw();
        }
        let patterns = match (&self.config.files_exclude, project) {
            (None, None) => None,
            (user, project) => {
                let default = || DEFAULT_EXCLUDE.iter().map(|p| (*p).to_owned()).collect();
                let mut all: Vec<String> = user.clone().unwrap_or_else(default);
                all.extend(project.unwrap_or_default());
                Some(all)
            }
        };
        let (at, rules) = rules_for(root);
        let before = (at == root).then(|| rules.patterns()).flatten();
        let changed = before != patterns.as_deref();
        let invalid = set_exclude(root, patterns.as_deref());
        if !invalid.is_empty() {
            let patterns = invalid.join(", ");
            self.notify(
                NoticeKind::Warning,
                t!("workspace-exclude-invalid", patterns = patterns),
            );
        }
        changed
    }

    /// 为打开的各个目录重新登记规则，返回是否因规则变化而重新列出了文件和搜索结果。
    pub(in crate::app) fn refresh_exclude(&mut self) -> bool {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return false;
        };
        let mut changed = self.register_exclude(&root);
        for folder in self.extra_folders() {
            changed |= self.register_exclude(&folder);
        }
        if changed {
            self.relist_excluded();
        }
        changed
    }

    /// 收取后台读到的远端项目配置并留存，排除规则变化时重新登记并列出。
    pub(in crate::app) fn poll_remote_projects(&mut self) {
        let mut changed = false;
        while let Ok(Read {
            root,
            ticket,
            lsp,
            config,
        }) = self.remote_projects.results.1.try_recv()
        {
            let reading = &mut self.remote_projects.reading;
            if !reading
                .get(&root)
                .is_some_and(|current| Arc::ptr_eq(current, &ticket))
            {
                continue;
            }
            reading.remove(&root);
            if let Some((ticket, stamp)) = lsp
                && self.lsp_enabled()
            {
                let lsp = match &config {
                    Some((config, problems)) => config.as_ref().and_then(|config| {
                        ProjectLspUpdate::checked(
                            config.lsp_servers.clone(),
                            config.lsp_select.clone(),
                            problems,
                        )
                    }),
                    None => Some(Default::default()),
                };
                self.accept_lsp_project(&root, &ticket, stamp, lsp);
            }
            let config = self.project_read(&root, config);
            let known = &mut self.remote_projects.configs;
            if known.get(&root) == config.as_ref() {
                continue;
            }
            match config {
                Some(config) => known.insert(root.clone(), config),
                None => known.remove(&root),
            };
            changed |= self.apply_exclude(&root);
        }
        if changed {
            self.relist_excluded();
        }
    }

    /// 排除规则变化后重新列出文件树、快速打开的文件表和搜索结果。
    fn relist_excluded(&mut self) {
        self.rescan_tree(|_| {});
        self.picker_invalidate();
        if !self.panels.global.query.text().is_empty() {
            self.global_changed(true);
        }
        if !self.search_dialog.query.text().is_empty() {
            self.search_dialog_changed(true);
        }
    }

    /// 保存了文档 `id` 之后：它是某个打开的目录的项目配置时重新登记规则。
    pub(in crate::app) fn exclude_file_saved(&mut self, id: DocumentId) {
        let Some(path) = self.editor.document(id).and_then(|doc| doc.path.clone()) else {
            return;
        };
        self.project_config_changed(&path);
    }

    /// 文件 `path` 是某个打开的目录的项目配置时重新登记规则，返回是否已重新列出文件和搜索结果。
    pub(in crate::app) fn project_config_changed(&mut self, path: &Path) -> bool {
        let roots = self.editor.root().map(Path::to_path_buf).into_iter();
        let mut roots = roots.chain(self.extra_folders());
        if let Some(root) = roots.find(|root| project_config_path(root) == path) {
            if !self.lsp_enabled() {
                return self.refresh_exclude();
            } else if winc_backend::is_remote(&root) {
                self.take_early_remote_read(&root);
                self.read_remote_project(&root);
            } else if self.apply_exclude(&root) {
                self.relist_excluded();
                return true;
            }
        }
        false
    }

    /// 读取本机项目配置并报告问题。
    pub(in crate::app) fn local_project(&mut self, root: &Path) -> Option<Config> {
        self.project_read(root, Config::load_project(root))
    }

    fn project_read(
        &mut self,
        root: &Path,
        read: Option<(Option<Config>, Vec<ConfigProblem>)>,
    ) -> Option<Config> {
        let (config, problems) = read.unzip();
        if !winc_backend::is_remote(root)
            || self.link.proxy.is_none()
            || self
                .editor
                .workspace
                .as_ref()
                .is_some_and(|ws| ws.folders().any(|p| p == root))
        {
            self.project_problems(root, problems.as_deref().unwrap_or_default());
        }
        config.flatten()
    }
}

#[cfg(test)]
#[test]
fn remote_project_excludes_survive_lsp_toggling_during_a_read() {
    let host = winc_backend::Target::new("fixture@lsp-reload.invalid").unwrap();
    let root = winc_backend::virtual_path(&host, b"/project");
    let mut app = App::for_test(winc_editor::Editor::default(), Config::default());
    app.config.lsp_enabled = Some(true);
    let lsp = app.begin_lsp_project(&root);
    let ticket = Arc::new(());
    app.remote_projects
        .reading
        .insert(root.clone(), ticket.clone());
    app.config.lsp_enabled = Some(false);
    app.lsp_module_changed();
    app.config.lsp_enabled = Some(true);
    app.lsp_module_changed();
    let config = Config {
        files_exclude: Some(vec!["private-fixture/**".into()]),
        ..Config::default()
    };
    app.remote_projects
        .results
        .0
        .send(Read {
            root: root.clone(),
            ticket,
            lsp: Some((lsp, ProjectStamp::Unknown)),
            config: Some((Some(config.clone()), Vec::new())),
        })
        .unwrap();
    app.poll_remote_projects();
    assert_eq!(app.remote_project(&root), Some(&config));
}
