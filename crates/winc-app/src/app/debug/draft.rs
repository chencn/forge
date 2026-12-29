//! 没有调试配置时为当前的 C、C++ 或 Rust 源文件生成一个：用户确认后写入 `.winc/run.json`，然后开始
//! 调试。

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use winc_config::{DebugDraft, add_debug_config, debug_draft, drafts_debug, run_configs_path};
use winc_i18n::t;

use super::host_text;
use crate::app::lifecycle::alert::AlertButton;
use crate::app::plugins::native_debugger;
use crate::app::{App, NoticeKind, UserEvent};

/// 为源文件 `file` 生成的配置，`folder` 是它所属的打开的目录。
#[derive(Debug, Clone)]
pub struct Draft {
    folder: PathBuf,
    file: PathBuf,
    /// 适配器的类型。
    adapter: String,
    config: DebugDraft,
}

/// 后台生成的配置，没有找到编译器时为它的名字，不能生成时为空字符串。
pub(crate) type Drafted = Arc<OnceLock<Result<Draft, &'static str>>>;

/// 写入了文件的配置和写入的名字。
pub(crate) type Added = Arc<OnceLock<(Draft, io::Result<String>)>>;

impl App {
    /// 在后台为源文件 `file` 生成调试配置，返回能否为它生成。
    pub(super) fn draft_debug_config(&mut self, file: Option<PathBuf>) -> bool {
        let Some(file) = file.filter(|file| drafts_debug(file)) else {
            return false;
        };
        let workspace = self.editor.workspace.as_ref();
        let Some(folder) = workspace.and_then(|workspace| workspace.folder_of(&file)) else {
            return false;
        };
        let folder = folder.to_path_buf();
        let language = self.editor.detect_language(&file.to_string_lossy()).id;
        let native = (self.installed_adapters(&folder))
            .filter(|adapter| adapter.declared.native)
            .find(|adapter| adapter.languages.contains(&language));
        let adapter = native.map_or(native_debugger(), |adapter| &adapter.declared.name);
        let adapter = adapter.to_owned();
        let shell = self.format.formatter.shell().clone();
        let drafted = Drafted::default();
        let slot = Arc::clone(&drafted);
        self.spawn_blocking_then(UserEvent::DebugDrafted(drafted), move || {
            let windows = winc_backend::host_path::from_windows_text(&host_text(&folder)).is_some();
            let finds = |name: &str| {
                shell
                    .lsp_program(&Default::default(), "debug", &folder, Some(name), &[])
                    .is_ok()
            };
            let draft = debug_draft(&folder, &file, windows, finds);
            let _ = slot.set(draft.map(|config| Draft {
                folder: folder.clone(),
                file,
                adapter,
                config,
            }));
        });
        true
    }

    /// 询问是否使用生成的配置。
    pub(in crate::app) fn debug_drafted(&mut self, drafted: &Drafted) {
        let draft = match drafted.get() {
            Some(Ok(draft)) => draft.clone(),
            Some(Err("")) => return self.notify_nothing_to_debug(),
            Some(Err(name)) => {
                let message = t!("debug-draft-no-compiler", name = *name);
                self.notify(NoticeKind::Info, message);
                return;
            }
            None => return,
        };
        let name = winc_editor::display_name(&draft.file);
        let message = t!("debug-draft-confirm", name = &*name);
        let detail = match draft.config.build {
            Some(_) => t!("debug-draft-detail"),
            None => t!("debug-draft-detail-fill"),
        };
        let buttons = vec![
            AlertButton::new(t!("debug-draft-action")),
            AlertButton::cancel(t!("common-cancel")),
        ];
        self.show_alert(&message, detail, buttons, None, move |index, _| {
            (index == 0).then(|| UserEvent::DebugDraftApproved(Box::new(draft.clone())))
        });
    }

    /// 在后台把生成的配置加到配置文件，文件有未保存的修改时先保存。
    pub(in crate::app) fn add_debug_draft(&mut self, draft: Draft) {
        if !self.save_for_debugging(Some(&run_configs_path(&draft.folder))) {
            return;
        }
        let added = Added::default();
        let slot = Arc::clone(&added);
        self.spawn_blocking_then(UserEvent::DebugDraftAdded(added), move || {
            let result = add_debug_config(&draft.folder, &draft.adapter, &draft.config);
            let _ = slot.set((draft, result));
        });
    }

    /// 选中写入的配置并开始调试，需要用户填写构建命令时改为打开配置文件。
    pub(in crate::app) fn debug_draft_added(&mut self, added: &Added) {
        let (draft, name) = match added.get() {
            Some((draft, Ok(name))) => (draft.clone(), name.clone()),
            Some((_, Err(error))) => {
                let message = t!("debug-draft-failed", error = error.to_string());
                self.notify(NoticeKind::Error, message);
                return;
            }
            None => return,
        };
        self.debug.selected = Some((draft.folder.clone(), name.clone()));
        if draft.config.build.is_none() {
            self.open_path(&run_configs_path(&draft.folder));
            self.reload_run_configs();
            return;
        }
        self.reload_run_configs_then(move |app| {
            let entry = (app.debug.entries.iter()).find(|entry| {
                entry.folder == draft.folder
                    && entry.config.name == name
                    && entry.config.build == draft.config.build
            });
            // 用户已经同意使用这个配置，不再询问。
            if let Some(mut entry) = entry.cloned() {
                entry.target = Some(draft.file);
                app.approved_debug(entry);
            }
        });
    }
}
