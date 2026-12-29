//! 打开与保存配置文件时的行内诊断和问题提示。

use super::*;
use winc_config::ConfigProblem;
use winc_editor::Encoding;
use winc_lsp::{Diagnostic, Position, Range, Severity};

const SOURCE: u64 = u64::MAX - 1;

use winc_config::ConfigFile as Kind;

/// 交给后台检查的配置文档快照。
pub(in crate::app) struct Snapshot {
    kind: Kind,
    path: PathBuf,
    revision: u64,
    rope: ropey::Rope,
}

/// 绑定到文档路径和版本的检查结果。
#[derive(Debug)]
pub struct Checked {
    path: PathBuf,
    revision: u64,
    user: Option<Config>,
    problems: Vec<ConfigProblem>,
}

impl Snapshot {
    /// 解析快照并定位问题。
    pub(in crate::app) fn check(self) -> Box<Checked> {
        let text = self.rope.to_string();
        let path = self.path;
        let (user, problems) = match self.kind {
            Kind::User => parse_user(&path, &text),
            Kind::Project => (None, Config::parse_at(&path, &text, true).1),
            Kind::Run => (None, winc_config::parse_run_configs(&path, &text).2),
        };
        Box::new(Checked {
            path,
            revision: self.revision,
            user,
            problems,
        })
    }
}

/// 解析用户配置 `path` 的内容 `text`，返回配置和包括快捷键在内的问题。
fn parse_user(path: &Path, text: &str) -> (Option<Config>, Vec<ConfigProblem>) {
    let (config, mut problems) = Config::parse_at(path, text, false);
    if let Some(config) = &config
        && !config.shortcuts.is_empty()
    {
        let (_, errors) = winc_keymap::Custom::from_config(&config.shortcuts);
        winc_keymap::locate_shortcuts(path, text, &mut problems, errors);
    }
    (config, problems)
}

/// 后台重新读取用户配置文件的结果。
#[derive(Debug)]
pub struct Reread {
    /// 提交读取时配置文件的内容。
    base: Config,
    /// 读到的配置，无法解析时为 `None`。
    user: Option<Config>,
    problems: Vec<ConfigProblem>,
}

pub(in crate::app) fn user_config_encoding_error(encoding: Encoding) -> Option<&'static str> {
    (!matches!(encoding, Encoding::Utf8 | Encoding::Utf8Bom))
        .then(|| t!("workspace-save-config-utf8"))
}

impl App {
    /// 统一配置保存、诊断和管理员重试对用户配置路径的判断。
    pub(in crate::app) fn is_user_config(&self, path: &Path) -> bool {
        self.store
            .config_path
            .as_deref()
            .is_some_and(|config| config == path || self.editor.document_path(config) == path)
    }

    /// 用户配置的编码必须和启动时的读取方式一致。
    pub(in crate::app) fn check_user_config_encoding(&mut self, encoding: Encoding) -> bool {
        let Some(message) = user_config_encoding_error(encoding) else {
            return true;
        };
        self.notify(NoticeKind::Error, message);
        false
    }

    /// 仅为支持检查的配置文件保留快照。
    pub(in crate::app) fn config_snapshot(&self, id: DocumentId) -> Option<Snapshot> {
        let doc = self.editor.document(id)?;
        let path = doc.path.as_ref()?;
        let kind = self.config_document_kind(path)?;
        Some(Snapshot {
            kind,
            path: path.clone(),
            revision: doc.revision,
            rope: doc.text().rope()?.clone(),
        })
    }

    /// 直接操作配置文档时，也接受用户配置的符号链接目标。
    pub(in crate::app) fn config_document_kind(&self, path: &Path) -> Option<Kind> {
        if self.is_user_config(path) {
            Some(Kind::User)
        } else {
            self.config_kind(path)
        }
    }

    pub(in crate::app) fn config_kind(&self, path: &Path) -> Option<Kind> {
        Some(if self.store.config_path.as_deref() == Some(path) {
            Kind::User
        } else if path.ends_with(".winc/config.json") {
            Kind::Project
        } else if path.ends_with(".winc/run.json") {
            Kind::Run
        } else {
            return None;
        })
    }

    /// 在后台检查刚打开或恢复的配置文件。
    pub(in crate::app) fn config_opened(&mut self, id: DocumentId) {
        let Some(snapshot) = self.config_snapshot(id) else {
            return;
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn(move || {
                let _ = proxy.send_event(UserEvent::ConfigChecked(id, snapshot.check()));
            });
        } else {
            self.config_checked(id, snapshot.check(), false);
        }
    }

    /// 仅更新同一版本的诊断，保存成功后应用用户配置。
    pub(in crate::app) fn config_checked(
        &mut self,
        id: DocumentId,
        checked: Box<Checked>,
        saved: bool,
    ) {
        let Checked {
            path,
            revision,
            user,
            problems,
        } = *checked;
        let Some(doc) = self
            .editor
            .document_mut(id)
            .filter(|d| d.path.as_ref() == Some(&path))
        else {
            return;
        };
        let current = doc.revision == revision;
        let loaded = current && !doc.is_dirty();
        if current {
            let languages = self.store.languages.as_deref();
            let items: Vec<_> = (problems.iter().filter(|p| stands(p, languages)))
                .map(diagnostic)
                .collect();
            doc.set_plugin_diagnostics(SOURCE, &items);
            self.set_config_fixes(id, revision, &problems);
            self.plugin_diagnostics_changed();
        }
        let saved_user = saved && self.is_user_config(&path);
        if saved_user || (loaded && self.store.problems.iter().any(|p| p.path == path)) {
            self.update_config_notice(&problems, |p| p.path == path);
        }
        if saved_user && let Some(config) = user {
            self.apply_saved_config(config)
        }
    }

    /// 在后台重新读取用户配置文件，采用其他程序所作的修改。文件不存在或无法读取时保留当前设置。
    pub(in crate::app) fn check_user_config(&mut self) {
        let Some(path) = self.store.config_path.clone() else {
            return;
        };
        let base = self.store.saved_config.clone();
        let read = move || {
            let text = winc_backend::fs::read_to_string(&path).ok()?;
            let (user, problems) = parse_user(&path, &text);
            Some(Box::new(Reread {
                base,
                user,
                problems,
            }))
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn(move || {
                if let Some(reread) = read() {
                    let _ = proxy.send_event(UserEvent::ConfigReread(reread));
                }
            });
        } else if let Some(reread) = read() {
            self.config_reread(*reread);
        }
    }

    /// 应用重新读取的用户配置。读取期间写入过配置文件时忽略结果。
    pub(in crate::app) fn config_reread(&mut self, reread: Reread) {
        if reread.base != self.store.saved_config {
            return;
        }
        let path = self.store.config_path.clone();
        self.update_config_notice(&reread.problems, |p| Some(&p.path) == path.as_ref());
        // 与上次读入或写出的内容相同时不应用，以免丢弃尚未写入文件的修改。
        if let Some(config) = reread.user.filter(|config| *config != reread.base) {
            self.apply_saved_config(config);
        }
    }

    /// 记录启动时的用户配置问题。
    pub(crate) fn config_notice(&mut self, problems: &[ConfigProblem]) {
        if let Some(first) = problems.first() {
            self.update_config_notice(problems, |p| p.path == first.path);
        }
    }

    /// 新窗口只继承用户配置的问题。
    pub(crate) fn user_config_problems(&self) -> &[ConfigProblem] {
        self.store
            .problems
            .chunk_by(|a, b| a.path == b.path)
            .find(|group| Some(&group[0].path) == self.store.config_path.as_ref())
            .unwrap_or_default()
    }

    /// 更新指定目录的项目配置问题。
    pub(in crate::app) fn project_problems(&mut self, root: &Path, problems: &[ConfigProblem]) {
        if problems.is_empty() && self.store.problems.is_empty() {
            return;
        }
        let path = winc_config::project_config_path(root);
        self.update_config_notice(problems, |p| p.path == path);
    }

    /// 清除已关闭或移出工作区的目录所对应的问题。
    pub(in crate::app) fn prune_config_problems(&mut self) {
        if self.lsp_enabled() {
            self.prune_lsp_projects();
        }
        let user = self.store.config_path.as_ref();
        let workspace = self.editor.workspace.as_ref();
        let len = self.store.problems.len();
        self.store.problems.retain(|p| {
            Some(&p.path) == user
                || workspace.is_some_and(|ws| {
                    ws.folders()
                        .any(|root| p.path.parent().and_then(Path::parent) == Some(root))
                })
        });
        if self.store.problems.len() != len {
            self.refresh_config_notice(false);
        }
    }

    /// 替换本次读取涉及的文件的问题，保留其他文件的记录。
    pub(in crate::app) fn update_config_notice(
        &mut self,
        problems: &[ConfigProblem],
        replaced: impl Fn(&ConfigProblem) -> bool,
    ) {
        let current = &mut self.store.problems;
        if current.iter().filter(|p| replaced(p)).eq(problems) {
            return;
        }
        current.retain(|p| !replaced(p));
        self.add_config_problems(problems);
    }

    fn add_config_problems(&mut self, problems: &[ConfigProblem]) {
        let current = &mut self.store.problems;
        current.extend_from_slice(problems);
        current.sort_by(|a, b| (&a.path, a.line, a.column).cmp(&(&b.path, b.line, b.column)));
        let languages = self.store.languages.as_deref();
        let announce = problems.iter().any(|p| stands(p, languages));
        self.refresh_config_notice(announce);
    }

    /// 当前成立的配置问题。
    fn standing_problems(&self) -> impl Iterator<Item = &ConfigProblem> {
        let languages = self.store.languages.as_deref();
        (self.store.problems.iter()).filter(move |p| stands(p, languages))
    }

    /// 可用的语言变为 `languages` 后，重新判断配置中的语言能否识别。
    pub(in crate::app) fn config_languages_changed(&mut self, languages: Vec<&'static str>) {
        if self.store.languages.as_ref() == Some(&languages) {
            return;
        }
        let before = self.standing_problems().count();
        self.store.languages = Some(languages);
        let after = self.standing_problems().count();
        if before != after {
            self.refresh_config_notice(after > before);
        }
        let ids: Vec<_> = (self.editor.documents.iter())
            .filter(|doc| !doc.is_pending())
            .map(|doc| doc.id)
            .collect();
        for id in ids {
            self.config_opened(id);
        }
    }

    pub(in crate::app) fn refresh_config_notice(&mut self, announce: bool) {
        let live = self
            .notices
            .cards()
            .iter()
            .find(|card| card.live() && matches!(card.action, Some(NoticeAction::OpenConfig(..))))
            .map(|card| card.id);
        let count = self.standing_problems().count();
        let Some(first) = self.standing_problems().next().cloned() else {
            if let Some(id) = live {
                self.close_notice(id);
            }
            return;
        };
        if announce || live.is_some() {
            let path = winc_editor::display_path(&first.path, None);
            self.notify_detailed(
                NoticeKind::Warning,
                t!("config-problems", count = count),
                format!(
                    "{path}:{}:{}  {}  {}",
                    first.line, first.column, first.field, first.message
                ),
                NoticeAction::OpenConfig(
                    first.path.clone(),
                    first.line,
                    first.column,
                    first.move_server.clone(),
                ),
            );
        }
    }

    /// 从当前问题列表生成只读标签的内容。
    pub(in crate::app) fn show_config_problems(&mut self) {
        let text = self
            .standing_problems()
            .map(|p| {
                let path = winc_editor::display_path(&p.path, None);
                format!("{path}:{}:{}  {}  {}", p.line, p.column, p.field, p.message)
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.editor.show_output(t!("config-details"), &text);
        self.set_focus(Focus::Editor);
        self.relayout();
        self.ensure_caret_visible();
    }
}

/// 问题 `problem` 在可用的语言为 `languages` 时是否成立。插件加载之前，可能由插件提供的语言不算
/// 问题。
fn stands(problem: &ConfigProblem, languages: Option<&[&str]>) -> bool {
    (problem.language.as_deref())
        .is_none_or(|id| languages.is_some_and(|known| !known.contains(&id)))
}

fn diagnostic(problem: &ConfigProblem) -> Diagnostic {
    let position = |column: usize| Position {
        line: problem.line.saturating_sub(1),
        character: column.saturating_sub(1),
    };
    Diagnostic {
        range: Range {
            start: position(problem.column),
            end: position(problem.end_column),
        },
        severity: Some(Severity::Warning),
        message: format!("{}  {}", problem.field, problem.message),
        source: Some("Winc".into()),
        code: None,
        tags: Default::default(),
        data: None,
    }
}
