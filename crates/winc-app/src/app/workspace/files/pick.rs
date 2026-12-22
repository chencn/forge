//! 系统文件对话框的选择类型。

use super::*;
use crate::app::settings::{EXPORTED_SETTINGS, SETTINGS_EXTENSIONS};

/// 独立导入键位方案支持的文件扩展名（`JetBrains` XML 与 VS Code `keybindings.json`）。
const KEYMAP_EXTENSIONS: &[&str] = &["xml", "json", "jsonc"];

/// 插件路径选择结果填入的位置。
#[derive(Debug, Clone)]
pub enum PickField {
    /// 插件对话框中的第几个字段。
    Input(usize),
    /// 插件设置页中的一项设置。
    Setting(Box<crate::layout::Setting>),
}

/// 系统文件对话框的用途。
#[derive(Debug, Clone)]
pub enum Pick {
    /// 可选择文件和目录（`⌘O`）。
    Open,
    /// 只能选择目录。
    OpenFolder,
    /// 顶栏项目切换器的「添加文件夹…」：只能选择目录，选定后在已有窗口或新窗口中打开该项目。
    ProjectFolder,
    /// 只能选择目录，从参数指定的目录开始。
    FolderOf(PathBuf),
    /// 选择目录，初始位置是参数指定的 WSL 发行版的根目录。
    WslFolder(#[cfg_attr(not(windows), allow(dead_code))] String),
    /// 把文档另存为，参数为要保存的文档。
    SaveAs(DocumentId),
    /// 新建工作树对话框「位置」右端的目录按钮：选工作树放在哪个目录下面。
    WorktreeFolder,
    /// 选择要加为附加目录的目录。
    AddFolder,
    /// 设置中选择窗口的背景图片。
    BackgroundImage,
    /// 连接远端主机对话框中密钥文件右端的按钮：选密钥文件，从 `~/.ssh` 开始。
    KeyFile,
    /// 远端文件树的「下载…」：选本机的目录，把参数中的各项下载到那里。
    Download(Vec<PathBuf>),
    /// 「将项目另存为…」：选项目文件的保存位置。
    SaveProject,
    /// 「打开项目…」：只能选项目文件（见 [`winc_config::PROJECT_EXTENSIONS`]）。
    OpenProject,
    /// 「导出设置…」：选导出文件的保存位置。
    ExportSettings,
    /// 「导入设置…」：只能选 JSON 文件。
    ImportSettings,
    /// 导入独立的键位方案文件（`JetBrains` XML 或 VS Code `keybindings.json`）。
    ImportKeymapFile,
    /// 导入 VS Code 的 JSON 或 JSONC 主题文件。
    ImportTheme,
    /// 安装插件目录。
    PluginFolder,
    /// 登记开发插件的目录。
    DevelopmentPluginFolder,
    /// 安装插件压缩包。
    PluginArchive,
    /// 插件运行时输入选择已有文件。
    PluginInputFile {
        /// 选中的路径填入的位置。
        field: PickField,
        /// 起始目录。
        dir: Option<PathBuf>,
        /// 允许的扩展名列表。
        extensions: Box<[String]>,
    },
    /// 插件运行时输入选择已有文件夹。
    PluginInputFolder {
        /// 选中的路径填入的位置。
        field: PickField,
        /// 起始目录。
        dir: Option<PathBuf>,
    },
    /// 插件运行时输入选择保存文件路径。
    PluginInputSaveFile {
        /// 选中的路径填入的位置。
        field: PickField,
        /// 起始目录。
        dir: Option<PathBuf>,
        /// 默认文件名。
        name: Box<str>,
        /// 允许的扩展名列表。
        extensions: Box<[String]>,
    },
}

impl Pick {
    /// 是否选目录；其余的选文件或保存的位置。
    #[cfg(all(unix, not(target_os = "macos")))]
    pub(in crate::app) fn chooses_folder(&self) -> bool {
        matches!(
            self,
            Pick::OpenFolder
                | Pick::ProjectFolder
                | Pick::PluginFolder
                | Pick::DevelopmentPluginFolder
                | Pick::FolderOf(_)
                | Pick::WslFolder(_)
                | Pick::WorktreeFolder
                | Pick::AddFolder
                | Pick::Download(_)
                | Pick::PluginInputFolder { .. }
        )
    }
}

impl App {
    /// 弹出系统的打开或另存为面板，选择完成后经事件循环回到 `on_picked`。
    ///
    /// macOS 和 Windows 使用系统对话框，其他 Unix 平台使用 XDG 桌面门户。
    /// 门户不可用时由 `App::pick_failed` 说明原因。
    pub(in crate::app) fn pick(&mut self, kind: Pick) {
        let Some(proxy) = self.link.proxy.clone() else {
            return;
        };
        // 另存为从原目录开始。新文件使用所用语言的扩展名，从已打开的目录开始。
        let (name, dir) = match &kind {
            Pick::SaveAs(id) => {
                let doc = self.editor.document(*id);
                let name = self.save_name(*id);
                let dir = doc
                    .and_then(|d| d.path.as_ref()?.parent().map(Path::to_path_buf))
                    .or_else(|| self.editor.root().map(Path::to_path_buf));
                (name, dir)
            }
            Pick::FolderOf(dir) => (String::new(), Some(dir.clone())),
            Pick::KeyFile => (String::new(), crate::app::remote::key_dir()),
            Pick::SaveProject => self.project_save_place(),
            Pick::ExportSettings => (EXPORTED_SETTINGS.to_owned(), None),
            Pick::PluginInputFile { dir, .. } | Pick::PluginInputFolder { dir, .. } => {
                (String::new(), dir.clone())
            }
            Pick::PluginInputSaveFile { dir, name, .. } => (name.to_string(), dir.clone()),
            Pick::Open
            | Pick::OpenFolder
            | Pick::ProjectFolder
            | Pick::WslFolder(_)
            | Pick::WorktreeFolder
            | Pick::AddFolder
            | Pick::BackgroundImage
            | Pick::OpenProject
            | Pick::ImportSettings
            | Pick::ImportKeymapFile
            | Pick::ImportTheme
            | Pick::PluginFolder
            | Pick::DevelopmentPluginFolder
            | Pick::PluginArchive
            | Pick::Download(_) => (String::new(), None),
        };

        #[cfg(target_os = "macos")]
        {
            use crate::macos::{Panel, show_panel};

            let Some(window) = self.window.handle.clone() else {
                return;
            };
            let ext_owned: Vec<String> = match &kind {
                Pick::PluginInputFile { extensions, .. }
                | Pick::PluginInputSaveFile { extensions, .. } => extensions.to_vec(),
                _ => Vec::new(),
            };
            let ext_refs: Vec<&str> = ext_owned.iter().map(String::as_str).collect();
            let panel = match &kind {
                Pick::Open | Pick::BackgroundImage | Pick::KeyFile => Panel::Open {
                    files: true,
                    dir: dir.as_deref(),
                    types: &[],
                },
                Pick::PluginInputFile { .. } => Panel::Open {
                    files: true,
                    dir: dir.as_deref(),
                    types: &ext_refs,
                },
                Pick::PluginArchive => Panel::Open {
                    files: true,
                    dir: None,
                    types: &["zip"],
                },
                Pick::OpenProject => Panel::Open {
                    files: true,
                    dir: None,
                    types: winc_config::PROJECT_EXTENSIONS,
                },
                Pick::ImportTheme | Pick::ImportSettings => Panel::Open {
                    files: true,
                    dir: None,
                    types: SETTINGS_EXTENSIONS,
                },
                Pick::ImportKeymapFile => Panel::Open {
                    files: true,
                    dir: None,
                    types: KEYMAP_EXTENSIONS,
                },
                Pick::OpenFolder
                | Pick::ProjectFolder
                | Pick::PluginFolder
                | Pick::DevelopmentPluginFolder
                | Pick::FolderOf(_)
                | Pick::WslFolder(_)
                | Pick::WorktreeFolder
                | Pick::AddFolder
                | Pick::Download(_)
                | Pick::PluginInputFolder { .. } => Panel::Open {
                    files: false,
                    dir: dir.as_deref(),
                    types: &[],
                },
                Pick::SaveAs(_) | Pick::SaveProject | Pick::ExportSettings => Panel::Save {
                    name: &name,
                    dir: dir.as_deref(),
                    types: &[],
                },
                Pick::PluginInputSaveFile { .. } => Panel::Save {
                    name: &name,
                    dir: dir.as_deref(),
                    types: &ext_refs,
                },
            };

            let unshown = kind.clone();
            let shown = show_panel(&window, panel, move |path| {
                let _ = proxy.send_event(UserEvent::Picked(kind.clone(), path));
            });
            // 没有弹出时按取消处理：关闭流程里等这次另存为的部分随之放弃，不一直等下去。
            if !self.dialog_shown(shown) {
                self.on_picked(unshown, None);
            }
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        {
            use crate::portal::Choose;
            let ext_owned: Vec<String> = match &kind {
                Pick::PluginInputFile { extensions, .. }
                | Pick::PluginInputSaveFile { extensions, .. } => extensions.to_vec(),
                _ => Vec::new(),
            };
            let ext_refs: Vec<&str> = ext_owned.iter().map(String::as_str).collect();
            let ext_filter = (!ext_refs.is_empty())
                .then_some((t!("settings-plugin-input-filter"), ext_refs.as_slice()));
            // 门户的面板只能选文件或者只能选目录：「打开…」选文件，目录从「打开目录…」选。
            let (choose, title) = match &kind {
                Pick::Open | Pick::BackgroundImage => {
                    let choose = Choose::Open {
                        directory: false,
                        dir: None,
                        types: None,
                    };
                    (choose, t!("cmd-open-file"))
                }
                Pick::PluginInputFile { .. } => (
                    Choose::Open {
                        directory: false,
                        dir: dir.as_deref(),
                        types: ext_filter,
                    },
                    t!("settings-plugin-input-choose-file"),
                ),
                Pick::PluginInputFolder { .. } => (
                    Choose::Open {
                        directory: true,
                        dir: dir.as_deref(),
                        types: None,
                    },
                    t!("settings-plugin-input-choose-folder"),
                ),
                Pick::PluginInputSaveFile { .. } => (
                    Choose::Save {
                        name: &name,
                        dir: dir.as_deref(),
                        types: ext_filter,
                    },
                    t!("settings-plugin-input-save-file"),
                ),
                Pick::PluginFolder | Pick::DevelopmentPluginFolder | Pick::PluginArchive => {
                    let directory = !matches!(kind, Pick::PluginArchive);
                    let title = match kind {
                        Pick::DevelopmentPluginFolder => t!("settings-plugin-install-development"),
                        Pick::PluginFolder => t!("settings-plugin-pick-folder"),
                        _ => t!("settings-plugin-pick-archive"),
                    };
                    let types =
                        (!directory).then_some((t!("settings-plugin-archive"), &["zip"][..]));
                    (
                        Choose::Open {
                            directory,
                            dir: None,
                            types,
                        },
                        title,
                    )
                }
                Pick::OpenProject => {
                    let choose = Choose::Open {
                        directory: false,
                        dir: None,
                        types: Some((
                            t!("workspace-project-files"),
                            winc_config::PROJECT_EXTENSIONS,
                        )),
                    };
                    (choose, t!("cmd-open-project"))
                }
                Pick::ImportTheme | Pick::ImportSettings => {
                    let (title, filter) = if matches!(kind, Pick::ImportTheme) {
                        (t!("theme-import-file"), t!("theme-import-files"))
                    } else {
                        (t!("cmd-import-settings"), t!("settings-files"))
                    };
                    let choose = Choose::Open {
                        directory: false,
                        dir: None,
                        types: Some((filter, SETTINGS_EXTENSIONS)),
                    };
                    (choose, title)
                }
                Pick::ImportKeymapFile => {
                    let choose = Choose::Open {
                        directory: false,
                        dir: None,
                        types: Some((t!("settings-keys-keymap-files"), KEYMAP_EXTENSIONS)),
                    };
                    (choose, t!("settings-keys-import-file"))
                }
                Pick::KeyFile => {
                    let choose = Choose::Open {
                        directory: false,
                        dir: dir.as_deref(),
                        types: None,
                    };
                    (choose, t!("workspace-remote-dialog-key-choose"))
                }
                Pick::OpenFolder
                | Pick::ProjectFolder
                | Pick::FolderOf(_)
                | Pick::WslFolder(_)
                | Pick::WorktreeFolder
                | Pick::AddFolder => {
                    let choose = Choose::Open {
                        directory: true,
                        dir: dir.as_deref(),
                        types: None,
                    };
                    (choose, t!("cmd-open-folder"))
                }
                Pick::Download(_) => {
                    let choose = Choose::Open {
                        directory: true,
                        dir: None,
                        types: None,
                    };
                    (choose, t!("menu-download"))
                }
                Pick::SaveAs(_) => (
                    Choose::Save {
                        name: &name,
                        dir: dir.as_deref(),
                        types: None,
                    },
                    t!("cmd-save-as"),
                ),
                Pick::SaveProject => (
                    Choose::Save {
                        name: &name,
                        dir: dir.as_deref(),
                        types: None,
                    },
                    t!("cmd-save-project-as"),
                ),
                Pick::ExportSettings => (
                    Choose::Save {
                        name: &name,
                        dir: dir.as_deref(),
                        types: None,
                    },
                    t!("cmd-export-settings"),
                ),
            };
            // 面板的标题不带省略号。
            let title = title.trim_end_matches('…');
            crate::portal::choose(choose, title, move |result| {
                let event = match result {
                    Ok(path) => UserEvent::Picked(kind, path),
                    Err(error) => UserEvent::PickFailed(kind, error),
                };
                let _ = proxy.send_event(event);
            });
        }

        #[cfg(windows)]
        {
            // 系统的对话框只能选文件或者只能选目录：「打开…」选文件，目录从「打开目录…」选。
            let title = match &kind {
                Pick::Open | Pick::BackgroundImage => t!("cmd-open-file"),
                Pick::OpenProject => t!("cmd-open-project"),
                Pick::KeyFile => t!("workspace-remote-dialog-key-choose"),
                Pick::OpenFolder
                | Pick::ProjectFolder
                | Pick::FolderOf(_)
                | Pick::WorktreeFolder => {
                    t!("cmd-open-folder")
                }
                Pick::AddFolder => t!("cmd-add-folder"),
                Pick::WslFolder(_) => t!("cmd-open-wsl-folder"),
                Pick::SaveAs(_) => t!("cmd-save-as"),
                Pick::SaveProject => t!("cmd-save-project-as"),
                Pick::ExportSettings => t!("cmd-export-settings"),
                Pick::ImportTheme => t!("theme-import-file"),
                Pick::PluginFolder => t!("settings-plugin-pick-folder"),
                Pick::DevelopmentPluginFolder => t!("settings-plugin-install-development"),
                Pick::PluginArchive => t!("settings-plugin-pick-archive"),
                Pick::ImportSettings => t!("cmd-import-settings"),
                Pick::ImportKeymapFile => t!("settings-keys-import-file"),
                Pick::Download(_) => t!("menu-download"),
                Pick::PluginInputFile { .. } => t!("settings-plugin-input-choose-file"),
                Pick::PluginInputFolder { .. } => t!("settings-plugin-input-choose-folder"),
                Pick::PluginInputSaveFile { .. } => t!("settings-plugin-input-save-file"),
            };
            // 对话框标题不带省略号；打开前先在界面线程防重入并禁用主窗口，避免重复弹窗竞态。
            let mut dialog = rfd::FileDialog::new().set_title(title.trim_end_matches('…'));
            let main = if let Some(window) = self.window.handle.as_deref() {
                let Some(main) = crate::windows::begin_file_dialog(window) else {
                    return;
                };
                Some(main)
            } else {
                None
            };
            if let Some(dir) = &dir {
                dialog = dialog.set_directory(dir);
            }
            if matches!(kind, Pick::OpenProject) {
                let name = t!("workspace-project-files");
                dialog = dialog.add_filter(name, winc_config::PROJECT_EXTENSIONS);
            }
            if matches!(kind, Pick::PluginArchive) {
                dialog = dialog.add_filter(t!("settings-plugin-archive"), &["zip"]);
            }
            if matches!(kind, Pick::ImportKeymapFile) {
                dialog = dialog.add_filter(t!("settings-keys-keymap-files"), KEYMAP_EXTENSIONS);
            }
            if matches!(kind, Pick::ImportSettings | Pick::ImportTheme) {
                let filter = if matches!(kind, Pick::ImportTheme) {
                    t!("theme-import-files")
                } else {
                    t!("settings-files")
                };
                dialog = dialog.add_filter(filter, SETTINGS_EXTENSIONS);
            }
            if let Pick::PluginInputFile { extensions, .. }
            | Pick::PluginInputSaveFile { extensions, .. } = &kind
                && !extensions.is_empty()
            {
                let refs: Vec<&str> = extensions.iter().map(String::as_str).collect();
                dialog = dialog.add_filter(t!("settings-plugin-input-filter"), &refs);
            }
            // 对话框在常驻的后台 STA 线程上运行，事件循环正常运行且不反复卸载 COM。
            let dispatched = crate::windows::run_file_dialog(move || {
                // 最先构造 `DialogOwner`，确保即便后续准备目录阶段提前退出或 panic，也会经 `Drop` 恢复主窗口。
                let owner = main.and_then(crate::windows::DialogOwner::new);
                // 从发行版内用户的主目录开始，查不到时从根目录开始。查询可能要等发行版启动，
                // 不在界面线程上进行。
                if let Pick::WslFolder(distro) = &kind {
                    let root = winc_editor::wsl::distro_root(distro);
                    let home = winc_editor::wsl::home_dir(&root);
                    dialog = dialog.set_directory(home.unwrap_or(root));
                }
                if let Some(owner) = &owner {
                    dialog = dialog.set_parent(owner);
                }
                let path = match &kind {
                    Pick::Open
                    | Pick::BackgroundImage
                    | Pick::KeyFile
                    | Pick::OpenProject
                    | Pick::ImportTheme
                    | Pick::PluginArchive
                    | Pick::ImportSettings
                    | Pick::ImportKeymapFile
                    | Pick::PluginInputFile { .. } => dialog.pick_file(),
                    Pick::OpenFolder
                    | Pick::ProjectFolder
                    | Pick::PluginFolder
                    | Pick::DevelopmentPluginFolder
                    | Pick::FolderOf(_)
                    | Pick::WslFolder(_)
                    | Pick::WorktreeFolder
                    | Pick::AddFolder
                    | Pick::Download(_)
                    | Pick::PluginInputFolder { .. } => dialog.pick_folder(),
                    Pick::SaveAs(_)
                    | Pick::SaveProject
                    | Pick::ExportSettings
                    | Pick::PluginInputSaveFile { .. } => dialog.set_file_name(&name).save_file(),
                };
                drop(owner);
                let _ = proxy.send_event(UserEvent::Picked(kind, path));
            });
            if !dispatched && let Some(window) = self.window.handle.as_deref() {
                crate::windows::restore_after_file_dialog(window);
            }
        }

        #[cfg(not(any(unix, windows)))]
        {
            let _ = (kind, name, dir, proxy);
            self.flash(t!("workspace-drop-to-open"));
        }
    }

    /// 系统面板无法打开时，使用应用内的目录面板。其他选择按取消处理，并说明原因。
    /// 没有桌面门户时给出替代方法。
    #[cfg(all(unix, not(target_os = "macos")))]
    pub(in crate::app) fn pick_failed(&mut self, kind: Pick, error: Option<&str>) {
        // 选目录时系统的面板不可用：在应用内的面板中选（见 `App::browse_local_folders`）。
        if error.is_none() && kind.chooses_folder() {
            self.browse_local_folders(kind);
            return;
        }
        self.on_picked(kind, None);
        self.notify(
            NoticeKind::Error,
            match error {
                Some(error) => t!("workspace-picker-failed", error = error),
                None => t!("workspace-picker-unavailable").to_owned(),
            },
        );
    }

    /// 处理系统面板的选择结果：`path` 为选中的路径，用户取消时为 `None`。
    pub(in crate::app) fn on_picked(&mut self, kind: Pick, path: Option<PathBuf>) {
        // Windows 上在界面线程兜底恢复窗口可用态和前台焦点（含取消关闭弹窗的情形）。
        #[cfg(windows)]
        if let Some(window) = self.window.handle.as_deref() {
            crate::windows::restore_after_file_dialog(window);
        }
        // 关闭时等待另存为完成。保存成功后继续处理其余文档，取消或失败时停止关闭。
        let continuation = match kind {
            Pick::SaveAs(_) => self.closing.continuation.take(),
            Pick::Open
            | Pick::OpenFolder
            | Pick::ProjectFolder
            | Pick::FolderOf(_)
            | Pick::WslFolder(_)
            | Pick::WorktreeFolder
            | Pick::AddFolder
            | Pick::BackgroundImage
            | Pick::KeyFile
            | Pick::Download(_)
            | Pick::SaveProject
            | Pick::OpenProject
            | Pick::ExportSettings
            | Pick::ImportTheme
            | Pick::PluginFolder
            | Pick::DevelopmentPluginFolder
            | Pick::PluginArchive
            | Pick::ImportSettings
            | Pick::ImportKeymapFile
            | Pick::PluginInputFile { .. }
            | Pick::PluginInputFolder { .. }
            | Pick::PluginInputSaveFile { .. } => None,
        };

        let Some(path) = path else { return };

        match kind {
            Pick::Open => self.open_picked_file(&path),
            Pick::OpenFolder | Pick::FolderOf(_) | Pick::WslFolder(_) => self.open_path(&path),
            Pick::ProjectFolder => self
                .link
                .shared
                .request(crate::winc::Request::OpenProject(path)),
            Pick::WorktreeFolder => self.worktree_folder_picked(path),
            Pick::AddFolder => self.add_folder(&path),
            Pick::BackgroundImage => self.set_background_image(Some(path)),
            Pick::KeyFile => self.key_file_picked(&path),
            Pick::Download(paths) => self.download(paths, path),
            Pick::SaveProject => self.save_project_as(path),
            Pick::OpenProject => self.open_from_outside(&path),
            Pick::ExportSettings => self.export_settings(&path),
            Pick::ImportTheme => self.preview_theme_import(&path, None),
            Pick::PluginFolder => self.prepare_plugin(path, false),
            Pick::DevelopmentPluginFolder => self.register_plugin_folder(path),
            Pick::PluginArchive => self.prepare_plugin(path, true),
            Pick::ImportSettings => self.import_settings(&path),
            Pick::ImportKeymapFile => self.import_keymap_file(&path),
            Pick::PluginInputFile { field, .. }
            | Pick::PluginInputFolder { field, .. }
            | Pick::PluginInputSaveFile { field, .. } => match field {
                PickField::Input(index) => self.plugin_input_picked(index, path),
                PickField::Setting(setting) => self.plugin_setting_picked(*setting, path),
            },
            Pick::SaveAs(id) => {
                if self.save_picked(id, path)
                    && let Some(prompt) = continuation
                {
                    self.save_then_close(prompt);
                }
            }
        }

        self.request_redraw();
    }
}
