//! 新建插件：对话框中的标识、名称和位置，生成插件目录，再登记为开发插件并打开清单。命令行的
//! `winc plugin new` 生成同样的插件目录。「新建代码插件」使用同一个对话框，生成的文件见 [`code`]。
//!
//! 生成的插件含一条在终端中运行 `git status` 的示例命令和插件栏中运行它的按钮，命令只在
//! Git 项目中可用，清单只申请运行 `git` 的权限。名称、说明和命令标题写在英文和简体中文的
//! 语言文件中，清单以 `%键%` 引用。插件目录中还有按钮图标、介绍和更新日志。

use winc_config::Json;
use winc_config::files::canonicalize;
use winc_config::plugin::authoring::{MANIFEST_FILE, SCHEMA_URL};

use super::install::{PluginOperation, io_problem};
use super::*;
use crate::app::git::clone::home_dir;
use crate::app::git::form::{FormDialog, FormKind, FormPlan};
use winc_layout::DialogPart;

mod code;

/// 声明式插件中生成的文件所在的子目录，相对插件目录。
const FOLDERS: [&str; 2] = ["locales", "icons"];

impl App {
    /// 打开新建插件对话框：标识、名称和位置三行，键盘焦点在标识上。`code` 为真时生成代码插件。
    pub(in crate::app) fn open_new_plugin_dialog(&mut self, code: bool) {
        if !self.plugins_enabled() || self.overlays.form_dialog.is_some() {
            return;
        }
        self.show_form_dialog(
            FormKind::NewPlugin { code },
            TextField::default(),
            DialogPart::Branch,
        );
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.second = TextField::default();
        }
    }

    /// 按对话框当前填写的内容，说明新建的结果。
    ///
    /// 位置默认是主目录。标识有效时 [`FormPlan::dir`] 是新插件目录 `<位置>/<标识>`，否则是位置。
    pub(in crate::app) fn new_plugin_plan(&self, dialog: &FormDialog) -> FormPlan {
        let id = dialog.name.text().trim();
        let valid = winc_config::plugin::valid_id(id);
        let parent = dialog.folder.clone().or_else(home_dir);
        let named = !dialog.second.text().trim().is_empty();
        let problem = !id.is_empty() && !valid;
        FormPlan {
            problem: problem.then(|| t!("settings-plugin-new-invalid-id").to_owned()),
            problem_in: None,
            confirm: t!("settings-plugin-new-create"),
            enabled: valid && named && parent.is_some(),
            base: String::new(),
            base_enabled: false,
            dir: parent.map(|parent| if valid { parent.join(id) } else { parent }),
        }
    }

    /// 按「创建」：在后台生成插件目录，结果由 [`App::new_plugin_created`] 处理。
    pub(in crate::app) fn submit_new_plugin(&mut self) {
        let Some(dialog) = &self.overlays.form_dialog else {
            return;
        };
        if !self.plugins_enabled() {
            return;
        }
        let FormKind::NewPlugin { code } = dialog.kind else {
            return;
        };
        let Some(folder) = self.new_plugin_plan(dialog).dir else {
            return;
        };
        let id = dialog.name.text().trim().to_owned();
        let name = dialog.second.text().trim().to_owned();
        if let Some(dialog) = &mut self.overlays.form_dialog {
            // git 操作的编号从 1 开始，0 只表示正在生成插件目录。
            dialog.running = Some(0);
            dialog.error = None;
        }
        self.request_redraw();
        self.run_plugin_operation(move || {
            Ok(PluginOperation::Created(create(&folder, &id, &name, code)))
        });
    }

    /// 处理生成插件目录的结果。
    ///
    /// 成功时关闭对话框，把目录登记为开发插件并打开其中的清单。失败时原因写在对话框按钮左侧，
    /// 对话框已关闭时改为通知。
    pub(super) fn new_plugin_created(&mut self, result: Result<PathBuf, String>) {
        let waiting = (self.overlays.form_dialog.as_ref())
            .is_some_and(|d| d.running.is_some() && matches!(d.kind, FormKind::NewPlugin { .. }));
        match result {
            Ok(folder) => {
                if waiting {
                    self.close_form_dialog();
                }
                self.register_plugin_folder(folder.clone());
                self.open_path(&folder.join(MANIFEST_FILE));
            }
            Err(error) if waiting => {
                if let Some(dialog) = &mut self.overlays.form_dialog {
                    dialog.running = None;
                    dialog.error = Some(error);
                    dialog.focus = DialogPart::Branch;
                }
                self.request_redraw();
            }
            Err(error) => self.notify(NoticeKind::Error, error),
        }
    }
}

/// 在 `folder` 中生成标识为 `id`、名称为 `name` 的插件，返回规范化后的目录。`code` 为真时生成
/// 代码插件，否则生成声明式插件。
///
/// `folder` 已存在且不为空、或不是目录时拒绝，不写入任何文件。写入中途失败时删除已写入的内容，
/// 修正问题后可以重试。
pub(super) fn create(folder: &Path, id: &str, name: &str, code: bool) -> Result<PathBuf, String> {
    let occupied = || {
        t!(
            "settings-plugin-new-occupied",
            path = folder.display().to_string()
        )
    };
    // 读不了目录时，路径上的文件或指向不存在之处的链接也算占用。
    match fs::read_dir(folder).map(|mut entries| entries.next().is_some()) {
        Ok(false) => {}
        Ok(true) => return Err(occupied()),
        Err(_) if fs::symlink_metadata(folder).is_ok_and(|m| !m.is_dir()) => {
            return Err(occupied());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_problem(error)),
    }
    let existed = fs::symlink_metadata(folder).is_ok();
    let (files, folders) = if code {
        (code::files(id, name), code::FOLDERS.as_slice())
    } else {
        (files(id, name).into(), FOLDERS.as_slice())
    };
    let written = (|| {
        for sub in folders {
            fs::create_dir_all(folder.join(sub))?;
        }
        for (path, text) in &files {
            fs::create_new(folder.join(path), text.as_bytes())?;
        }
        Ok(())
    })();
    if let Err(error) = written {
        // 目录原本为空，其中的内容都是这次写入的。
        if existed {
            for (path, _) in &files {
                let _ = fs::remove_file(folder.join(path));
            }
            for sub in folders {
                let _ = fs::remove_all(folder.join(sub));
            }
        } else {
            let _ = fs::remove_all(folder);
        }
        return Err(io_problem(error));
    }
    Ok(canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf()))
}

/// 按插件标识 `id` 拟定的名称：取最后一个点号之后的部分，按 `-` 和 `_` 分词，各词首字母大写。
/// 这一部分没有可用的词时用标识本身。
pub(super) fn default_name(id: &str) -> String {
    let last = id.rsplit('.').next().unwrap_or(id);
    let words = last.split(['-', '_']).filter(|word| !word.is_empty());
    let words: Vec<String> = words
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect();
    if words.is_empty() {
        return id.to_owned();
    }
    words.join(" ")
}

/// 新插件的全部文件：相对插件目录的路径与内容。
fn files(id: &str, name: &str) -> [(&'static str, String); 6] {
    let quoted = Json::String(name.to_owned()).compact();
    let locale = |description: &str, title: &str| {
        format!(
            r#"{{
  "plugin.name": {quoted},
  "plugin.description": "{description}",
  "command.git-status": "{title}"
}}
"#
        )
    };
    [
        (MANIFEST_FILE, manifest(id)),
        (
            "locales/en-US.json",
            locale("Shows the Git status of the project.", "Git Status"),
        ),
        (
            "locales/zh-CN.json",
            locale("显示项目的 Git 状态。", "Git 状态"),
        ),
        ("icons/git-status.svg", ICON.to_owned()),
        ("README.md", readme(name)),
        ("CHANGELOG.md", CHANGELOG.to_owned()),
    ]
}

/// 插件栏按钮的图标：一个分支的形状。
const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.5">
  <circle cx="4.5" cy="3.5" r="1.75"/>
  <circle cx="4.5" cy="12.5" r="1.75"/>
  <circle cx="11.5" cy="5" r="1.75"/>
  <path d="M4.5 5.25v5.5M11.5 6.75c0 3-7 1.5-7 4"/>
</svg>
"##;

/// 新插件的更新日志。
const CHANGELOG: &str = "# Changelog\n\n## 0.1.0\n\n- First version.\n";

/// 新插件的介绍，以名称 `name` 为标题。
fn readme(name: &str) -> String {
    format!(
        "# {name}\n\n\
         Adds a Git Status button to the plugin toolbar in Git projects. The button runs \
         `git status --short --branch` in a terminal tab.\n\n\
         ## Requirements\n\n\
         - Git on the `PATH`\n\n\
         ## Platforms\n\n\
         macOS, Linux and Windows\n\n\
         ## Publishing\n\n\
         Keep this directory under `plugins/<directory>/` in your repository. Before submitting \
         the plugin to Winc Registry, choose a license, add its text as `LICENSE`, and set the \
         manifest's `license` field to the corresponding license declaration.\n"
    )
}

/// 新插件的清单。`id` 已通过 [`winc_config::plugin::valid_id`]，无需转义。
fn manifest(id: &str) -> String {
    let version = winc_version::VERSION;
    format!(
        r#"{{
  "$schema": "{SCHEMA_URL}",
  "manifestVersion": 1,
  "type": "declarative",
  "id": "{id}",
  "name": "%plugin.name%",
  "description": "%plugin.description%",
  "version": "0.1.0",
  "winc": ">={version}",
  "permissions": [{{ "kind": "process", "command": "git" }}],
  "contributes": {{
    "commands": [
      {{
        "id": "git-status",
        "title": "%command.git-status%",
        "command": "git",
        "args": ["status", "--short", "--branch"],
        "in": "terminal",
        "when": {{ "projectFiles": [".git"] }}
      }}
    ],
    "buttons": [
      {{
        "command": "git-status",
        "where": "toolbar",
        "title": "%command.git-status%",
        "icon": "icons/git-status.svg"
      }}
    ]
  }}
}}
"#
    )
}
