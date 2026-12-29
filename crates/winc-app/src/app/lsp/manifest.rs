//! 插件清单文档的实时检查与结构补全。
//!
//! 文档打开、改名或另存时判断一次是否按插件清单处理：名为 `plugin.json`，且位于已安装插件的
//! 目录、已登记的开发插件目录，或顶层 `$schema` 指向清单结构说明。其他文档不参与后续处理。

use std::collections::HashMap;
use std::ffi::OsStr;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use winc_config::plugin::authoring::{self, CompletionItem, MANIFEST_FILE, Problem};
use winc_editor::DocumentId;
use winc_lsp::{Diagnostic, Position, Range as LspRange, Severity};

use super::{App, Background};
use crate::app::UserEvent;

/// 编辑停止后等待多久再检查清单（毫秒，300）。
const DEBOUNCE: Duration = Duration::from_millis(300);

/// 清单诊断在文档中使用的插件诊断来源。插件命令的来源依次递增编号，不会用到此值。
const SOURCE: u64 = u64::MAX;

/// 清单诊断显示的来源名称。
const SOURCE_NAME: &str = "Winc";

/// 各文档是否按插件清单处理及检查进度。
#[derive(Default)]
pub(super) struct Manifests {
    /// 判断过的文档及判断时的路径。
    decided: HashMap<DocumentId, Option<PathBuf>>,
    /// 按插件清单处理的文档。
    docs: HashMap<DocumentId, Watch>,
    /// 各配置文档中可移动的服务器选项。
    pub(super) fixes: HashMap<DocumentId, super::config_fix::Fixes>,
}

/// 一个清单文档的检查进度。
#[derive(Default)]
struct Watch {
    /// 当前诊断对应的文档版本。
    checked: Option<u64>,
    /// 正在后台检查的文档版本。
    running: Option<u64>,
    /// 安排下一次检查时的文档版本和检查时间。版本变化后重新计时。
    due: Option<(u64, Instant)>,
    /// 最近一次显示的问题。
    shown: Vec<Problem>,
}

/// 后台检查一个清单文档的结果。
#[derive(Debug)]
pub(crate) struct ManifestResult {
    doc: DocumentId,
    revision: u64,
    problems: Vec<Problem>,
}

impl App {
    /// 判断文档是否按插件清单处理，是时立即检查一次，不再是时清除清单诊断。
    pub(in crate::app) fn decide_manifest(&mut self, id: DocumentId) {
        self.config_opened(id);
        let Some(doc) = self.editor.document(id) else {
            return;
        };
        let (path, revision) = (doc.path.clone(), doc.revision);
        let manifest = path.as_deref().is_some_and(|path| {
            named_manifest(path)
                && (self.manifest_location(path)
                    || (doc.text().rope())
                        .is_some_and(|rope| authoring::declares_schema(&rope.to_string())))
        });
        let manifests = &mut self.lsp.manifests;
        manifests.decided.insert(id, path);
        if manifest {
            let watch = Watch {
                due: Some((revision, Instant::now())),
                ..Watch::default()
            };
            manifests.docs.insert(id, watch);
            self.manifest_tick(Instant::now());
        } else if manifests.docs.remove(&id).is_some() {
            if let Some(doc) = self.editor.document_mut(id) {
                doc.set_plugin_diagnostics(SOURCE, &[]);
            }
            self.plugin_diagnostics_changed();
        }
    }

    /// 文档改名或关闭后，判断尚未判断的已读取文档，重新判断路径变化的文档，并丢弃已关闭文档
    /// 的记录。
    pub(super) fn redecide_manifests(&mut self) {
        let editor = &self.editor;
        let manifests = &mut self.lsp.manifests;
        manifests
            .decided
            .retain(|id, _| editor.index_of(*id).is_some());
        manifests
            .docs
            .retain(|id, _| editor.index_of(*id).is_some());
        manifests
            .fixes
            .retain(|id, _| editor.index_of(*id).is_some());
        let moved: Vec<DocumentId> = (editor.documents.iter())
            .filter(|doc| match manifests.decided.get(&doc.id) {
                Some(path) => *path != doc.path,
                None => !doc.is_pending(),
            })
            .map(|doc| doc.id)
            .collect();
        for id in moved {
            self.decide_manifest(id);
        }
    }

    /// 保存后重新判断另存到新路径的文档，以及刚写入 `$schema` 的 `plugin.json`。
    pub(super) fn manifest_saved(&mut self, id: DocumentId) {
        let Some(doc) = self.editor.document(id) else {
            return;
        };
        let manifests = &self.lsp.manifests;
        let moved = manifests.decided.get(&id) != Some(&doc.path);
        let unrecognised =
            !manifests.docs.contains_key(&id) && doc.path.as_deref().is_some_and(named_manifest);
        if moved || unrecognised {
            self.decide_manifest(id);
        }
    }

    /// 文档是否按插件清单处理。
    pub(in crate::app) fn is_manifest(&self, id: DocumentId) -> bool {
        self.lsp.manifests.docs.contains_key(&id)
            || self.lsp_enabled()
                && self
                    .editor
                    .document(id)
                    .and_then(|doc| doc.path.as_deref())
                    .and_then(|path| self.config_kind(path))
                    .is_some()
    }

    /// 当前文档是否按插件清单处理。
    pub(super) fn manifest_active(&self) -> bool {
        self.editor
            .active()
            .is_some_and(|doc| self.is_manifest(doc.id))
    }

    /// 推进清单检查的防抖计时，到时的文档交给后台检查。返回下一次需要唤醒的时间。
    pub(super) fn manifest_tick(&mut self, now: Instant) -> Option<Instant> {
        let mut wake = None::<Instant>;
        let mut due = Vec::new();
        for (id, watch) in &mut self.lsp.manifests.docs {
            let Some(doc) = self.editor.document(*id) else {
                continue;
            };
            if watch.checked == Some(doc.revision) || watch.running.is_some() {
                continue;
            }
            let at = match watch.due {
                Some((revision, at)) if revision == doc.revision => at,
                _ => {
                    let at = now + DEBOUNCE;
                    watch.due = Some((doc.revision, at));
                    at
                }
            };
            if now >= at {
                due.push(*id);
            } else {
                wake = Some(wake.map_or(at, |wake| wake.min(at)));
            }
        }
        for id in due {
            self.check_manifest(id);
        }
        wake
    }

    fn check_manifest(&mut self, id: DocumentId) {
        let Some(doc) = self.editor.document(id) else {
            return;
        };
        let Some(rope) = doc.text().rope().cloned() else {
            return;
        };
        let revision = doc.revision;
        if let Some(watch) = self.lsp.manifests.docs.get_mut(&id) {
            watch.running = Some(revision);
            watch.due = None;
        }
        let work = move || ManifestResult {
            doc: id,
            revision,
            problems: crate::app::plugins::check_manifest(&rope.to_string()),
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn(move || {
                let _ =
                    proxy.send_event(UserEvent::LspTask(Box::new(Background::Manifest(work()))));
            });
        } else {
            self.manifest_checked(work());
        }
    }

    /// 文档版本未变时以检查结果替换清单诊断。
    pub(super) fn manifest_checked(&mut self, result: ManifestResult) {
        let Some(watch) = self.lsp.manifests.docs.get_mut(&result.doc) else {
            return;
        };
        watch.running = None;
        let Some(doc) =
            (self.editor.document_mut(result.doc)).filter(|doc| doc.revision == result.revision)
        else {
            return;
        };
        watch.checked = Some(result.revision);
        if watch.shown == result.problems {
            return;
        }
        let items: Vec<Diagnostic> = result.problems.iter().map(diagnostic).collect();
        doc.set_plugin_diagnostics(SOURCE, &items);
        watch.shown = result.problems;
        self.plugin_diagnostics_changed();
    }

    /// 返回当前清单文档光标处的补全：替换的字符范围和候选项。
    pub(super) fn manifest_completion(&self) -> Option<(Range<usize>, Vec<CompletionItem>)> {
        let doc = self
            .editor
            .active()
            .filter(|doc| self.is_manifest(doc.id))?;
        let rope = doc.text().rope()?;
        let head = rope.char_to_byte(doc.selection.head);
        let text = rope.to_string();
        let servers = self.lsp_choices();
        let completion = if let Some(kind) = doc.path.as_deref().and_then(|p| self.config_kind(p)) {
            let mut names: Vec<&str> = Vec::new();
            for server in &servers {
                if !names.contains(&server.name.as_str()) {
                    names.push(&server.name);
                }
            }
            kind.complete(&text, head, names.into_iter())?
        } else {
            authoring::complete(&text, head)?
        };
        let range = completion.range;
        let range = rope.byte_to_char(range.start)..rope.byte_to_char(range.end);
        Some((range, completion.items))
    }

    /// 路径是否为已安装插件或已登记开发插件目录中的清单。
    pub(in crate::app) fn manifest_location(&self, path: &Path) -> bool {
        let Some(folder) = path.parent() else {
            return false;
        };
        let installed = self
            .plugins_root()
            .is_some_and(|root| folder.parent() == Some(root.as_path()));
        installed || self.config.plugins_dev.iter().any(|dev| dev == folder)
    }
}

pub(in crate::app) fn named_manifest(path: &Path) -> bool {
    path.file_name() == Some(OsStr::new(MANIFEST_FILE))
}

fn diagnostic(problem: &Problem) -> Diagnostic {
    let position = |at: authoring::Position| Position {
        line: at.line,
        character: at.column,
    };
    Diagnostic {
        range: LspRange {
            start: position(problem.start),
            end: position(problem.end),
        },
        severity: Some(if problem.error {
            Severity::Error
        } else {
            Severity::Warning
        }),
        message: problem.message.clone(),
        source: Some(SOURCE_NAME.to_owned()),
        code: None,
        tags: Default::default(),
        data: None,
    }
}
