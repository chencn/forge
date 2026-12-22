//! 从已安装扩展或本地文件预览 VS Code 配色，确认后保存到用户主题目录。

use super::*;
use std::io::{self, Write as _};
use std::path::Path;
use winc_theme::{Themes, vscode};

#[derive(Debug)]
pub(super) enum ReadResult {
    Sources(Vec<vscode::Source>, Vec<String>),
    Theme(Result<Box<vscode::Import>, String>),
}

impl App {
    fn read_theme_source(&mut self, read: impl FnOnce() -> ReadResult + Send + 'static) {
        let (send, receive) = std::sync::mpsc::channel();
        self.settings.theme_read = Some(receive);
        self.settings.selected = Setting::ImportTheme;
        self.spawn_then(UserEvent::ThemeImportReady, move || {
            // 用户关闭设置或另选来源时接收端已释放。
            let _ = send.send(read());
        });
    }

    pub(in crate::app) fn discover_theme_sources(&mut self) {
        let root = std::env::var_os("VSCODE_EXTENSIONS")
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|p| p.join(".vscode/extensions")));
        self.read_theme_source(move || {
            let (sources, errors) = root.as_deref().map(vscode::installed).unwrap_or_default();
            ReadResult::Sources(sources, errors)
        });
    }

    pub(in crate::app) fn preview_theme_import(
        &mut self,
        path: &Path,
        source: Option<&vscode::Source>,
    ) {
        if !self.settings.open {
            return;
        }
        let path = path.to_owned();
        let source = source.cloned();
        let dark = self.palette.dark;
        self.read_theme_source(move || {
            ReadResult::Theme(vscode::convert(&path, source.as_ref(), dark).map(Box::new))
        });
    }

    pub(in crate::app) fn finish_theme_import(&mut self) {
        let Some(receiver) = &self.settings.theme_read else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(value) => value,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(error) => {
                self.settings.theme_read = None;
                return self.notify(NoticeKind::Error, error.to_string());
            }
        };
        self.settings.theme_read = None;
        if !self.settings.open || self.settings.selected != Setting::ImportTheme {
            return;
        }
        match result {
            ReadResult::Sources(sources, errors) => {
                self.settings.theme_sources = sources;
                if !errors.is_empty() {
                    self.notify(NoticeKind::Warning, errors.join("\n"));
                }
                if let Some(row) = self.settings_layout().row(Setting::ImportTheme) {
                    let anchor = menu_below(row.row.inset(4.0, 4.0));
                    self.open_context_menu(MenuTarget::ImportTheme, anchor);
                }
            }
            ReadResult::Theme(Ok(theme)) => {
                let existing = [theme.palette.dark, !theme.palette.dark]
                    .into_iter()
                    .flat_map(|dark| self.appearance.themes.list(dark))
                    .find(|entry| entry.name() == theme.name && entry.path().is_some());
                self.settings.replace_theme =
                    existing.and_then(|entry| entry.path()).map(Path::to_owned);
                self.settings.listed.theme_import = Some(self.settings.replace_theme.is_some());
                self.settings.theme_preview = Some(theme);
                self.settings.search.set_text("");
                self.settings.before_search = None;
                self.settings.selected = Setting::ThemePreview;
                self.settings_scroll_into_view();
                self.request_redraw();
            }
            ReadResult::Theme(Err(error)) => self.notify(NoticeKind::Error, error),
        }
    }

    pub(in crate::app) fn cancel_theme_import(&mut self) {
        self.settings.theme_read = None;
        self.settings.theme_preview = None;
        self.settings.replace_theme = None;
        self.settings.listed.theme_import = None;
        self.settings.selected = Setting::ImportTheme;
        self.settings_scroll_into_view();
        self.request_redraw();
    }

    pub(in crate::app) fn save_theme_import(&mut self, replace: bool) {
        let Some(theme) = self.settings.theme_preview.as_ref() else {
            return;
        };
        let Some(dir) = self.themes_dir() else {
            return self.notify(
                NoticeKind::Error,
                t!("theme-import-no-directory").to_owned(),
            );
        };
        let dark = theme.palette.dark;
        let existing = self.settings.replace_theme.as_deref();
        if replace && existing.is_none() {
            return;
        }
        let path = match save(&dir, theme, existing, replace, &self.appearance.themes) {
            Ok(path) => path,
            Err(error) => {
                return self.notify(
                    NoticeKind::Error,
                    t!("settings-theme-create-failed", error = error.to_string()),
                );
            }
        };
        self.reload_user_themes(&dir);
        let id = path.file_stem().and_then(|s| s.to_str());
        let index = id.and_then(|id| self.appearance.themes.index_of(dark, id));
        if replace && let Some(id) = id {
            let other = if dark {
                &mut self.config.light_theme
            } else {
                &mut self.config.dark_theme
            };
            if other.as_deref() == Some(id) {
                *other = None;
            }
        }
        if let Some(index) = index {
            self.cancel_theme_import();
            self.select_named_theme(dark, index, true);
        }
    }
}

// 先在同一目录写完临时文件。并发另存时只允许一个窗口占用该名字，另一个继续找空位。
#[allow(clippy::disallowed_methods, reason = "用户主题保存在本机配置目录")]
fn save(
    dir: &Path,
    theme: &vscode::Import,
    existing: Option<&Path>,
    replace: bool,
    themes: &Themes,
) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let stem: String = theme
        .name
        .char_indices()
        .take_while(|(offset, _)| *offset < 150)
        .map(|(_, c)| c)
        .map(|c| {
            if c.is_alphanumeric() || c == '+' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches('-');
    let id = if stem.is_empty() {
        "vscode".to_owned()
    } else {
        format!("vscode-{stem}")
    };
    for n in 1.. {
        let (name, filename) = if n == 1 {
            (theme.name.clone(), id.clone())
        } else {
            (format!("{} {n}", theme.name), format!("{id}-{n}"))
        };
        if !replace
            && [false, true]
                .into_iter()
                .flat_map(|dark| themes.list(dark))
                .any(|entry| entry.name() == name)
        {
            continue;
        }
        let path = if replace {
            existing.expect("替换前已确认目标").to_owned()
        } else {
            dir.join(format!("{filename}.json"))
        };
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(theme.file(&name).as_bytes())?;
        file.as_file().sync_all()?;
        let result = if replace {
            file.persist(&path)
        } else {
            file.persist_noclobber(&path)
        };
        match result {
            Ok(_) => return Ok(path),
            Err(e) if !replace && e.error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.error),
        }
    }
    unreachable!("序号用尽之前总能找到未被占用的文件名")
}
