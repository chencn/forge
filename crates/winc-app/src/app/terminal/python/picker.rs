//! 命令「选择 Python 解释器」：在快速打开的卡片里列出找到的解释器（见 [`found`]），键入文字
//! 筛选；输入解释器的路径时列出这个路径。选中后记为打开的这组目录的解释器
//! （[`App::choose_python`]），之后运行按钮和新建的终端都用它。
//!
//! 结果列表的各行是 [`PythonList::row`] 的下标：0 是「自动选择」，之后依次是找到的解释器，最后
//! 是输入的路径。

use std::path::{Path, PathBuf};

use winc_i18n::t;

use super::found::{self, Env, Interpreter, Places};
use crate::app::input::palette::{matched, needle, rate};
use crate::app::workspace::picker::{home_dir, typed_path};
use crate::app::{App, Focus};

/// 面板中列出的解释器。
#[derive(Debug, Default)]
pub(crate) struct PythonList {
    /// 找到的解释器，按 [`found::interpreters`] 的顺序。
    pub(crate) found: Vec<Interpreter>,
    /// 输入框中写的解释器（存在的文件）；没有写路径时为 `None`。
    pub(crate) typed: Option<Interpreter>,
    /// 打开的各个目录，用来把项目中的环境写成相对路径。
    pub(crate) folders: Vec<PathBuf>,
    /// 打开的目录是否在远端主机上：解释器的路径是那台主机上的路径，不查找也不检查是否存在。
    pub(crate) remote: bool,
}

/// 列表中的一行。
#[derive(Debug, Clone, Copy)]
pub(crate) enum PythonRow<'a> {
    /// 按项目自动选择（见 [`crate::app::terminal::python`]）。
    Auto,
    /// 一个解释器。
    Interpreter(&'a Interpreter),
}

impl PythonList {
    /// 结果列表中的下标 `hit` 对应的行。
    pub(crate) fn row(&self, hit: usize) -> Option<PythonRow<'_>> {
        match hit {
            0 => Some(PythonRow::Auto),
            i if i <= self.found.len() => self.found.get(i - 1).map(PythonRow::Interpreter),
            i if i == self.found.len() + 1 => self.typed.as_ref().map(PythonRow::Interpreter),
            _ => None,
        }
    }

    /// 行的名字：「自动选择」，或版本号加上环境的名字，例如 `Python 3.12.1 (.venv)`。
    pub(crate) fn title(&self, row: PythonRow<'_>) -> String {
        let PythonRow::Interpreter(interpreter) = row else {
            return t!("terminal-python-auto").to_owned();
        };
        let mut title = match &interpreter.version {
            Some(version) => format!("Python {version}"),
            None => "Python".to_owned(),
        };
        let label = match &interpreter.env {
            Env::Venv(root) => Some(self.relative(root)),
            Env::Conda(root) => Some(format!("conda: {}", conda_name(root))),
            Env::System => None,
        };
        if let Some(label) = label {
            title.push_str(&format!(" ({label})"));
        }
        title
    }

    /// 名字后面淡色写出的说明：解释器的路径（项目中的写成相对路径）；「自动选择」写出它怎样选。
    pub(crate) fn detail(&self, row: PythonRow<'_>) -> String {
        match row {
            PythonRow::Auto => t!("terminal-python-auto-detail").to_owned(),
            PythonRow::Interpreter(interpreter) if self.remote => {
                interpreter.python.to_string_lossy().into_owned()
            }
            PythonRow::Interpreter(interpreter) => self.relative(&interpreter.python),
        }
    }

    /// `path` 在打开的某个目录中时写成相对于它的路径，否则写成以 `~` 开头或完整的路径。
    fn relative(&self, path: &Path) -> String {
        let folder = self.folders.iter().find(|folder| path.starts_with(folder));
        winc_editor::display_path(path, folder.map(PathBuf::as_path))
    }
}

/// conda 环境 `root` 的名字：`envs` 下的环境为目录名，安装目录本身为 `base`。
fn conda_name(root: &Path) -> String {
    let parent = root.parent().and_then(Path::file_name);
    match parent.is_some_and(|name| name == "envs") {
        true => root
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        false => "base".to_owned(),
    }
}

/// 远端主机上路径为 `python` 的解释器：不访问那台主机，不判断环境和版本。
fn on_host(python: PathBuf) -> Interpreter {
    Interpreter {
        python,
        env: Env::System,
        version: None,
    }
}

impl App {
    /// 命令「选择 Python 解释器」：在面板中列出找到的解释器，停在当前的选择上。
    ///
    /// 要先打开目录。本机的查找只检查文件是否存在、读取环境的配置文件，在界面线程上进行。远端
    /// 的目录不查找，只列出「自动选择」和之前选择的解释器，输入的路径是那台主机上的路径，不检查
    /// 是否存在。
    pub(in crate::app) fn open_python_picker(&mut self) {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            self.flash(t!("workspace-open-folder-first"));
            return;
        };
        self.finish_name_input();
        let remote = winc_backend::is_remote(&root);
        let mut list = PythonList {
            remote,
            ..PythonList::default()
        };
        if !remote {
            let folders: Vec<PathBuf> = std::iter::once(root).chain(self.extra_folders()).collect();
            let home = home_dir();
            let path = self.format.formatter.shell().path_now();
            let path = path.or_else(|| std::env::var_os("PATH"));
            let places = Places {
                folders: &folders,
                home: home.as_deref(),
                path: path.as_deref(),
                windows: cfg!(windows),
            };
            list.found = found::interpreters(&places);
            list.folders = folders;
        }
        // 选择的解释器不在找到的里面（输入的路径）时也列出，停在它上面。
        let chosen = self.chosen_python();
        if let Some(chosen) = &chosen
            && !list.found.iter().any(|f| f.python == *chosen)
        {
            let interpreter = match remote {
                true => on_host(chosen.clone()),
                false => found::describe(chosen, cfg!(windows)),
            };
            list.found.insert(0, interpreter);
        }
        let picker = &mut self.overlays.picker;
        picker.places = None;
        picker.log_choices = None;
        picker.branch_rows = None;
        picker.location_rows = None;
        picker.folders = false;
        picker.recent_files = false;
        picker.vim_list = None;
        picker.remote = None;
        picker.languages = false;
        picker.wsl_distros = false;
        picker.tab_windows = None;
        picker.snippets = false;
        picker.notices = false;
        picker.python = Some(list);
        picker.open = true;
        picker.doc = self.editor.active().map(|d| d.id);
        picker.input.set_text("");
        self.set_focus(Focus::Picker);
        self.picker_refresh();
        let at = self.overlays.picker.hits.iter().position(|&hit| {
            let list = self.overlays.picker.python.as_ref();
            match list.and_then(|list| list.row(hit)) {
                Some(PythonRow::Auto) => chosen.is_none(),
                Some(PythonRow::Interpreter(i)) => chosen.as_ref() == Some(&i.python),
                None => false,
            }
        });
        self.overlays.picker.selected = at.unwrap_or(0);
        self.relayout();
        self.picker_reveal();
        self.reset_blink();
        self.request_redraw();
    }

    /// 按查询筛选：没有查询时按顺序列出；输入的是存在的文件的路径时只列出它；否则按名字匹配，
    /// 名字不匹配的再按路径匹配，排在后面。远端的目录中，以 `/` 或 `~/` 开头的输入就是主机上的
    /// 解释器的路径。
    pub(in crate::app) fn python_picker_refresh(&mut self) {
        let query = self.overlays.picker.input.text().to_owned();
        let Some(list) = self.overlays.picker.python.as_mut() else {
            return;
        };
        list.typed = match list.remote {
            true => {
                let path = query.trim();
                let absolute = path.starts_with('/') || path.starts_with("~/");
                absolute.then(|| on_host(PathBuf::from(path)))
            }
            false => typed_path(&query, home_dir().as_deref())
                .map(|path| found::describe(&path, cfg!(windows))),
        };
        let count = list.found.len() + 1;
        let hits = if list.typed.is_some() {
            vec![count]
        } else {
            let needle = needle(&query);
            let mut ranked: Vec<((u8, u32), usize)> = (0..count)
                .filter_map(|hit| {
                    let row = list.row(hit)?;
                    if needle.is_empty() {
                        return Some(((0, 0), hit));
                    }
                    let by_title = rate(&needle, &list.title(row)).map(|score| (0, score));
                    let by_path = || rate(&needle, &list.detail(row)).map(|score| (1, score));
                    Some((by_title.or_else(by_path)?, hit))
                })
                .collect();
            ranked.sort_by_key(|&(rank, hit)| (rank, hit));
            ranked.into_iter().map(|(_, hit)| hit).collect()
        };
        self.overlays.picker.hits = hits;
    }

    /// 第 `row` 行（`Picker::hits` 中的下标）的名字中命中查询的字符下标，绘制时标出。
    pub(crate) fn python_matched(&self, row: usize) -> Vec<usize> {
        let picker = &self.overlays.picker;
        let needle = needle(picker.input.text());
        let Some(list) = picker.python.as_ref() else {
            return Vec::new();
        };
        (picker.hits.get(row))
            .and_then(|&hit| list.row(hit))
            .map_or_else(Vec::new, |row| matched(&needle, &list.title(row)))
    }

    /// 选用选中的解释器，在状态栏说明。
    pub(in crate::app) fn python_picker_accept(&mut self) {
        let picker = &self.overlays.picker;
        let Some(list) = picker.python.as_ref() else {
            return;
        };
        let Some(row) = picker
            .hits
            .get(picker.selected)
            .and_then(|&hit| list.row(hit))
        else {
            return;
        };
        let title = list.title(row);
        let python = match row {
            PythonRow::Auto => None,
            PythonRow::Interpreter(interpreter) => Some(interpreter.python.clone()),
        };
        self.close_picker();
        self.set_focus(Focus::Editor);
        self.choose_python(python);
        self.flash(t!("terminal-python-chosen", name = title));
    }
}
