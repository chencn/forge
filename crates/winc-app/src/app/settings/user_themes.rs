//! 用户主题文件的入口：在设置中新建、编辑和删除主题。主题目录在配置文件旁边，保存后由
//! 主题目录的监视重新读取，各窗口随之更新。

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use super::*;
use winc_theme::ThemeEntry;

/// 新建主题的文件名（不含扩展名）；已有同名文件时依次加上序号 2、3……
const NEW_THEME_ID: &str = "my-theme";

impl App {
    /// 选中深色（`dark`）或浅色主题列表里的第 `index` 个并记住。
    ///
    /// 外观固定为另一种时切过去，选中后立刻生效；跟随系统时只换该外观的主题，当前不是那种外观时
    /// 在状态栏说明它何时生效。
    pub(in crate::app) fn set_named_theme(&mut self, dark: bool, index: usize) {
        self.select_named_theme(dark, index, false);
    }

    /// 确认导入时立即应用；只有系统外观与所选主题不同才需要离开跟随系统模式。
    pub(super) fn select_named_theme(&mut self, dark: bool, index: usize, apply_now: bool) {
        let Some(entry) = self.appearance.themes.list(dark).get(index) else {
            return;
        };
        let id = entry.id.to_string();
        if dark {
            self.config.dark_theme = Some(id);
        } else {
            self.config.light_theme = Some(id);
        }
        let choice = match self.appearance.theme_choice {
            ThemeChoice::Auto if !apply_now || self.palette.dark == dark => ThemeChoice::Auto,
            _ if dark => ThemeChoice::Dark,
            _ => ThemeChoice::Light,
        };
        if choice != self.appearance.theme_choice {
            self.config.theme = Some(choice);
        }
        self.apply_theme(choice);
        if self.palette.dark != dark {
            self.flash(if dark {
                t!("settings-theme-used-when-dark")
            } else {
                t!("settings-theme-used-when-light")
            });
        }
        self.save_config();
        self.request_redraw();
    }

    /// 以 `dark` 外观当前的主题为起点新建一套用户主题，选用它，并在编辑区打开文件。
    ///
    /// 文件写出全部基本颜色，改哪种颜色就改哪一行，保存后即生效。
    pub(in crate::app) fn new_theme(&mut self, dark: bool) {
        let Some(dir) = self.themes_dir() else {
            return;
        };
        let source = &self.appearance.themes.list(dark)[self.theme_slot(dark)];
        match create_theme_file(&dir, source) {
            Ok((id, path)) => {
                // 本窗口先读取新主题，其他窗口收到目录变更通知后更新。
                self.reload_user_themes(&dir);
                if let Some(index) = self.appearance.themes.index_of(dark, &id) {
                    self.set_named_theme(dark, index);
                }
                self.open_from_settings(path);
            }
            Err(error) => self.notify(
                NoticeKind::Error,
                t!("settings-theme-create-failed", error = error.to_string()),
            ),
        }
    }

    /// 在编辑区打开 `dark` 外观第 `index` 个主题的文件；内置主题没有文件，不做任何事。
    pub(in crate::app) fn edit_theme(&mut self, dark: bool, index: usize) {
        if let Some(path) = self.theme_file(dark, index) {
            self.open_from_settings(path);
        }
    }

    /// 返回 `dark` 外观第 `index` 个主题的文件；内置主题返回 `None`。
    pub(in crate::app) fn theme_file(&self, dark: bool, index: usize) -> Option<PathBuf> {
        let entry = self.appearance.themes.list(dark).get(index)?;
        entry.path().map(Path::to_path_buf)
    }

    /// 在确认框里同时显示主题名和文件名，确认操作始终指向该文件。
    pub(in crate::app) fn ask_delete_theme(&mut self, dark: bool, index: usize) {
        let Some(entry) = self.appearance.themes.list(dark).get(index) else {
            return;
        };
        let Some(path) = entry.path().map(Path::to_path_buf) else {
            return;
        };
        let message = t!("settings-theme-delete-confirm", name = entry.name());
        let detail = t!(
            "settings-theme-delete-detail",
            name = winc_editor::display_name(&path)
        );
        self.show_confirm(&message, &detail, t!("common-trash-move"), move |ok| {
            ok.then(|| UserEvent::DeleteTheme(path.clone()))
        });
    }

    /// 文件成功移入回收站后，清除该主题的配置并刷新本窗口的列表。
    pub(in crate::app) fn delete_theme(&mut self, path: &Path) {
        let Some(dir) = self.themes_dir() else {
            return;
        };
        if let Err(error) = self.trash_theme_file(&dir, path) {
            if error.kind() == io::ErrorKind::NotFound {
                self.reload_user_themes(&dir);
            }
            self.notify(
                NoticeKind::Error,
                t!(
                    "common-trash-delete-failed",
                    name = winc_editor::display_name(path),
                    error = error.to_string()
                ),
            );
        }
    }

    fn trash_theme_file(&mut self, dir: &Path, path: &Path) -> io::Result<()> {
        let invalid =
            || io::Error::new(io::ErrorKind::InvalidInput, t!("common-trash-invalid-path"));
        if path.parent() != Some(winc_config::files::canonicalize(dir)?.as_path()) {
            return Err(invalid());
        }
        if crate::system::has_no_trash(path, cfg!(windows)) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                t!("settings-theme-no-trash"),
            ));
        }
        let document_path = self.editor.document_path(path);
        let doc = self
            .editor
            .documents
            .iter()
            .find(|doc| doc.path.as_ref() == Some(&document_path))
            .map(|doc| doc.id);
        if let Some(id) = doc {
            self.wait_for_save(id);
        }
        if !winc_backend::fs::symlink_metadata(path)?.is_file() {
            return Err(io::Error::other(t!("settings-theme-not-file")));
        }
        let entry = self
            .appearance
            .themes
            .list(false)
            .iter()
            .chain(self.appearance.themes.list(true))
            .find(|entry| entry.path() == Some(path))
            .ok_or_else(invalid)?;
        let id = entry.id.clone();
        (self.trash)(path)?;
        let mut changed = false;
        for choice in [&mut self.config.light_theme, &mut self.config.dark_theme] {
            if choice.as_deref() == Some(id.as_ref()) {
                *choice = None;
                changed = true;
            }
        }
        if let Some(id) = doc
            && self.editor.document(id).is_some_and(|doc| !doc.is_dirty())
        {
            self.close_documents(&[id]);
        }
        self.forget_recent(&[document_path]);
        if changed {
            self.save_config();
        }
        self.reload_user_themes(dir);
        Ok(())
    }

    pub(super) fn reload_user_themes(&mut self, dir: &Path) -> Vec<String> {
        self.appearance.themes_edited_at = Some(Instant::now());
        let (themes, problems) = winc_theme::Themes::load(Some(dir));
        self.reload_themes(Arc::new(themes));
        problems
    }

    /// 文档 `id` 保存完成时，若它位于用户主题目录中则立即重新加载用户主题并更新当前配色，
    /// 不必依赖后台目录监视。
    pub(in crate::app) fn theme_file_saved(&mut self, id: DocumentId) {
        let Some(dir) = self.themes_dir() else {
            return;
        };
        let Some(path) = self
            .editor
            .document(id)
            .and_then(|doc| doc.path.as_deref())
            .filter(|path| path.extension() == Some("json".as_ref()))
            .map(Path::to_path_buf)
        else {
            return;
        };
        let canonical = winc_config::files::canonicalize(&path).ok();
        let canonical_dir = winc_config::files::canonicalize(&dir).ok();
        let same_dir = path.parent() == Some(dir.as_path())
            || canonical
                .as_deref()
                .zip(canonical_dir.as_deref())
                .is_some_and(|(file, dir)| file.parent() == Some(dir));
        if same_dir {
            let problems = self.reload_user_themes(&dir);
            let target = canonical.as_deref().unwrap_or(path.as_path());
            let prefix = format!("{}: ", target.display());
            if let Some(problem) = problems.iter().find(|p| p.starts_with(&prefix)) {
                self.notify(NoticeKind::Warning, problem.clone());
            }
        }
    }

    /// 返回用户主题目录：配置文件所在目录下的 `themes`；没有配置文件时为 `None`。
    pub(super) fn themes_dir(&self) -> Option<PathBuf> {
        let config = self.store.config_path.as_deref()?;
        Some(config.parent()?.join("themes"))
    }
}

/// 在 `dir` 中新建以 `source` 为起点的主题文件，返回主题 id 和文件路径。
///
/// 不覆盖已有的文件：从 [`NEW_THEME_ID`] 起依次加序号，直到文件名未被占用。
///
/// # Errors
///
/// 无法创建目录或写入文件时返回错误。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：用户主题存放在本机的配置目录"
)]
fn create_theme_file(dir: &Path, source: &ThemeEntry) -> io::Result<(String, PathBuf)> {
    fs::create_dir_all(dir)?;
    let base = t!("settings-theme-new-name");
    for n in 1.. {
        let (id, name) = match n {
            1 => (NEW_THEME_ID.to_owned(), base.to_owned()),
            n => (format!("{NEW_THEME_ID}-{n}"), format!("{base} {n}")),
        };
        let path = dir.join(format!("{id}.json"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(source.template(&name).as_bytes())?;
                return Ok((id, path));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    unreachable!("序号用尽之前总能找到未被占用的文件名")
}
