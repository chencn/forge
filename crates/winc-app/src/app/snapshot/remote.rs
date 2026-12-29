//! 远程模块的测试：模块开关、经连接打开目录和文件、失败的提示，以及最近列表中的远端目录；
//! 系统面板选不了目录时，在同一个面板中选本机的目录。
//!
//! 服务端在本进程内运行。关闭模块会断开所有连接，因此该检查独占连接状态。

use std::os::unix::ffi::OsStrExt;
use std::sync::{RwLock, RwLockReadGuard};

use winc_backend::remote;

use super::*;
use crate::app::git::form::FormKind;
use crate::keymap::Action;
use winc_pty::protocol::Modes;

mod project;

static CONNECTIONS: RwLock<()> = RwLock::new(());

pub(super) fn remote_test() -> RwLockReadGuard<'static, ()> {
    let guard = CONNECTIONS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    remote::forbid_blocking();
    guard
}

/// 在本进程内启动服务端并登记为到 `name` 的连接：该目标的虚拟路径指向本机的同名路径。
pub(super) fn loopback(name: &str) -> winc_backend::Target {
    // 对端在本进程内，没有服务进程的程序可以运行：搜索、列出文件改在对端的线程上进行。
    for (name, run) in winc_search::host::COMMANDS {
        remote::register_builtin(name, run);
    }
    let target = winc_backend::Target::new(name).unwrap();
    remote::register(target.clone(), loopback_connection());
    target
}

/// 在进程内用管道连接到服务端，供需要自行登记连接的测试使用。
pub(super) fn loopback_connection() -> remote::Connection {
    let (requests, to_server) = std::io::pipe().unwrap();
    let (replies, from_server) = std::io::pipe().unwrap();
    std::thread::spawn(move || {
        let _ = remote::serve(requests, from_server);
    });
    remote::Connection::over(replies, to_server).unwrap()
}

/// 在面板的输入框中键入 `text`。
fn typed(app: &mut App, text: &str) {
    app.edit_field(|field| field.insert(text));
}

/// 连接远端主机的面板中各行的文字。
fn titles(app: &App) -> Vec<String> {
    let list = app.overlays.picker.remote().unwrap();
    (app.overlays.picker.hits.iter())
        .map(|&row| list.rows[row].title.clone())
        .collect()
}

#[test]
fn a_folder_on_a_connected_host_opens_as_the_workspace() {
    let _connections = remote_test();
    let dir = sample_folder("remote-open").canonicalize().unwrap();
    // 上次运行中途失败时链接仍然存在。
    let _ = std::fs::remove_file(dir.with_extension("link"));
    std::os::unix::fs::symlink(&dir, dir.with_extension("link")).unwrap();
    let repository = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .status()
        .is_ok_and(|status| status.success());
    let mut app = blank_app(false);
    app.config.git_enabled = Some(true);
    // 模块关闭时，连接命令不可用。
    assert!(!app.action_available(Action::RemoteConnect));
    assert!(!app.run_action(Action::RemoteConnect));
    assert!(!app.overlays.picker.open);
    app.config.remote_enabled = Some(true);
    assert!(app.run_action(Action::RemoteConnect));
    assert!(app.overlays.picker.open && app.overlays.picker.remote().is_some());

    // 不能作为主机名的输入没有可选的行，回车什么也不做。（列出的主机取自用户的 `ssh` 配置，
    // 这里不对它们作断言。）
    typed(&mut app, "-oProxyCommand=touch /tmp/x:/");
    assert!(titles(&app).is_empty() && app.remote_picker_message().is_some());
    app.picker_accept();
    assert!(app.overlays.picker.open && app.notices.is_empty());
    app.close_picker();
    // 已连接的主机列在面板中；选中后从主目录开始浏览。
    let target = loopback("app-remote-open");
    let link = dir.with_extension("link");
    app.open_remote_picker();
    assert!(titles(&app).iter().any(|title| title == "app-remote-open"));
    // 新主机：在对话框中填写主机和端口。填写的内容无效时不能连接，原因写在输入框里。
    app.picker_accept();
    let dialog = |app: &App| {
        let dialog = app.overlays.form_dialog.as_ref().unwrap();
        assert_eq!(dialog.kind, FormKind::Connect);
        let plan = app.form_plan(dialog);
        (plan.enabled, plan.problem, dialog.error.clone())
    };
    assert_eq!(dialog(&app), (false, None, None));
    app.edit_field(|field| field.insert("bad host"));
    assert_eq!(dialog(&app), (false, Some("主机名无效".to_owned()), None));
    // 连接失败：对话框留着，原因写在里面，改了可以再连。（测试环境中没有可上传的服务程序。）
    app.open_connect_dialog("winc-test.invalid", "22022", true);
    let (enabled, problem, error) = dialog(&app);
    assert!(enabled && problem.is_none());
    assert!(error.is_some_and(|text| text.contains("缺少远端服务程序")));
    assert!(app.notices.is_empty(), "{:?}", app.notices.text());
    // 取消是上一步：回到主机面板。
    app.close_form_dialog();
    assert!(app.overlays.form_dialog.is_none() && app.overlays.picker.open);
    assert!(app.remote_picker_host().is_none());

    // 选中已连接的主机：经对话框连接，成功后进入选择目录的面板，从主目录开始。
    let select_host = |app: &mut App| {
        app.overlays.picker.selected = titles(app)
            .iter()
            .position(|title| title == "app-remote-open")
            .unwrap();
        app.picker_accept();
    };
    select_host(&mut app);
    assert!(app.overlays.form_dialog.is_none());
    assert_eq!(app.remote_picker_host(), Some("app-remote-open"));
    // `Esc` 回到上一步（主机面板），再选一次回来。
    assert!(app.remote_picker_back());
    assert!(app.remote_picker_host().is_none() && !app.remote_picker_back());
    select_host(&mut app);
    assert_eq!(app.remote_picker_host(), Some("app-remote-open"));
    assert_eq!(titles(&app)[0], "打开此目录");
    // 输入路径：到 `/` 为止的部分是要进入的目录，之后的用来筛选。
    typed(&mut app, &format!("{}/", link.display()));
    assert_eq!(
        app.overlays.picker.input.text(),
        format!("{}/", link.display())
    );
    assert_eq!(titles(&app), ["打开此目录", "..", "src", "打开本机目录…"]);
    typed(&mut app, "sr");
    assert_eq!(titles(&app), ["src"]);
    typed(&mut app, "x");
    assert!(titles(&app).is_empty());
    assert!(
        app.remote_picker_message()
            .is_some_and(|text| text.contains("无匹配"))
    );
    app.edit_field(|field| field.delete(crate::field::Unit::Char, false));
    // `⇥` 进入选中的目录；输入为空时 `⌫` 回到上级。以 `.` 开头的目录输入 `.` 才列出。
    use winit::keyboard::{Key, NamedKey};
    assert!(app.remote_picker_key(&Key::Named(NamedKey::Tab)));
    assert_eq!(
        app.overlays.picker.input.text(),
        format!("{}/src/", link.display())
    );
    assert_eq!(titles(&app), ["打开此目录", "..", "打开本机目录…"]);
    app.edit_field(|field| {
        field.select_all();
        field.delete(crate::field::Unit::Char, false)
    });
    assert!(app.remote_picker_key(&Key::Named(NamedKey::Backspace)));
    assert_eq!(
        app.overlays.picker.input.text(),
        format!("{}/", link.display())
    );
    assert_eq!(titles(&app), ["打开此目录", "..", "src", "打开本机目录…"]);
    if repository {
        typed(&mut app, ".");
        assert_eq!(titles(&app), [".git"]);
        app.edit_field(|field| field.delete(crate::field::Unit::Char, false));
    }
    // 回车执行选中的一行：第一行是打开此目录。经符号链接走到的目录按远端的真实路径打开。
    app.picker_accept();
    assert!(!app.overlays.picker.open);
    let root = winc_backend::virtual_path(&target, dir.as_os_str().as_bytes());
    assert_eq!(app.editor.root(), Some(root.as_path()));
    assert!(app.notices.is_empty(), "{:?}", app.notices.text());
    let names: Vec<_> = (app.editor.workspace.as_ref().unwrap().rows().iter())
        .map(|entry| entry.name.clone())
        .collect();
    assert!(names.iter().any(|name| name == "src"), "{names:?}");
    assert!(names.iter().any(|name| name == "a.txt"), "{names:?}");

    // 仓库由后台查找，状态经连接上的 `git` 读取：尚未提交的文件都是未跟踪的。
    if repository {
        assert_eq!(app.git.root.as_deref(), Some(root.as_path()));
        assert!(app.git.status.is_some(), "没有读到仓库的状态");
    }

    // 其中的文件经连接读取。
    app.open_path(&root.join("src/main.rs"));
    let doc = app.editor.active().unwrap();
    assert_eq!(
        doc.path.as_deref(),
        Some(root.join("src/main.rs").as_path())
    );
    assert!(doc.text().rope().unwrap().to_string().contains("println!"));
    // 格式化在那台主机上进行：工具按名字在那里查找，内容经标准输入送去；本机的环境不带过去。
    let shown = |app: &App| app.editor.active().unwrap().text_range(0, usize::MAX);
    let before = shown(&app).unwrap();
    let command = "tr a-z A-Z".to_owned();
    app.config
        .format_commands
        .insert("rust".to_owned(), command);
    app.format_active();
    app.wait_formatting();
    assert_eq!(shown(&app).unwrap(), before.to_uppercase());
    assert!(app.notices.is_empty(), "{:?}", app.notices.text());
    // 那台主机上没有的工具：说明找不到。
    let missing = "winc-no-such-formatter".to_owned();
    app.config
        .format_commands
        .insert("rust".to_owned(), missing);
    app.format_active();
    app.wait_formatting();
    let notice = app.notices.take_text().unwrap();
    assert!(notice.contains("winc-no-such-formatter"), "{notice}");
    app.config.format_commands.clear();
    assert!(app.run_action(Action::Undo));
    assert_eq!(shown(&app).unwrap(), before);

    assert!(app.action_available(Action::RemoteDisconnect));

    // 展开子目录：内容由后台读取后换入。
    let src = row_of(&app, "src");
    app.set_dir_expanded(src, Some(true));
    assert_eq!(row_of(&app, "main.rs"), src + 1);

    // 编辑后保存：内容经连接写到远端。
    let doc = app.editor.active_mut().unwrap();
    doc.apply(winc_core::edit::replace_selection(
        doc.text().rope().unwrap(),
        winc_core::Selection::point(0),
        "// remote\n",
        winc_core::EditKind::Other,
    ));
    assert!(app.run_action(Action::Save));
    let saved = std::fs::read_to_string(dir.join("src/main.rs")).unwrap();
    assert!(saved.starts_with("// remote\n"), "{saved}");
    assert!(!app.editor.active().unwrap().is_dirty());

    // 其他程序在远端新建了文件，窗口重新获得焦点：文件树重读后出现，已展开的目录保持展开。
    std::fs::write(dir.join("src/new.rs"), "").unwrap();
    app.check_disk();
    assert_eq!(row_of(&app, "new.rs"), src + 2);
    assert_eq!(row_of(&app, "main.rs"), src + 1);

    // 文件树中的操作在后台执行，完成后文件树随之更新。新建：
    let new_input = |dir: &Path, name: &str| crate::app::workspace::tree::NameInput {
        dir: dir.to_path_buf(),
        kind: winc_editor::EntryKind::File,
        field: {
            let mut field = crate::app::TextField::default();
            field.set_text(name);
            field
        },
        error: None,
        rename: None,
        contents: None,
        save: None,
    };
    app.panels.name_input = Some(new_input(&root.join("src"), "made.rs"));
    app.submit_name_input();
    assert!(dir.join("src/made.rs").is_file());
    assert!(app.panels.name_input.is_none());
    let made = row_of(&app, "made.rs");
    assert_eq!(app.editor.workspace.as_ref().unwrap().selected, Some(made));
    // 同名的再建一次：原因显示在输入行上。
    app.panels.name_input = Some(new_input(&root.join("src"), "made.rs"));
    app.focus = Focus::Prompt;
    app.submit_name_input();
    assert!(
        app.panels
            .name_input
            .as_ref()
            .is_some_and(|entry| entry.error.is_some())
    );
    app.close_name_input();

    // 改名：已打开的文档换成新路径。
    let mut rename = new_input(&root.join("src"), "renamed.rs");
    rename.rename = Some((root.join("src/made.rs"), false));
    app.submit_rename(rename);
    assert!(dir.join("src/renamed.rs").is_file() && !dir.join("src/made.rs").exists());
    row_of(&app, "renamed.rs");
    assert!((app.editor.documents.iter()).any(|d| d.path == Some(root.join("src/renamed.rs"))));

    // 移动到根目录，再删除：远端没有废纸篓，直接删除。
    app.move_entries(&[root.join("src/renamed.rs")], &root);
    assert!(dir.join("renamed.rs").is_file() && !dir.join("src/renamed.rs").exists());
    row_of(&app, "renamed.rs");
    std::fs::create_dir_all(dir.join("old/deep")).unwrap();
    std::fs::write(dir.join("old/deep/x"), "").unwrap();
    app.delete_entries(&[root.join("renamed.rs"), root.join("old")], true);
    assert!(!dir.join("renamed.rs").exists() && !dir.join("old").exists());
    assert!(app.notices.is_empty(), "{:?}", app.notices.text());

    // 本机的文件和目录拖进远端的文件树：内容传到那台主机上；远端的文件也能复制回本机。
    let near = sample_folder("remote-near").canonicalize().unwrap();
    std::fs::create_dir_all(near.join("kit/inner")).unwrap();
    std::fs::write(near.join("kit/inner/tool.txt"), "from here").unwrap();
    app.copy_entries_into(vec![near.join("kit")], root.clone());
    assert_eq!(
        std::fs::read(dir.join("kit/inner/tool.txt")).unwrap(),
        b"from here"
    );
    assert!(app.notices.is_empty(), "{:?}", app.notices.text());
    row_of(&app, "kit");
    let from = root.join("kit/inner/tool.txt");
    let back = remote::allow_blocking(|| {
        winc_editor::copy_entry(&near, &from, &near, &Default::default())
    })
    .unwrap();
    assert_eq!(std::fs::read(back).unwrap(), b"from here");

    // 目录不存在：连接保留，提示找不到，从仍然存在的最近一级上级目录开始选择别的目录；已打开的
    // 目录不变。
    let browsing = |app: &App| match app.overlays.picker.remote().map(|list| &list.stage) {
        Some(crate::app::remote::picker::Stage::Browse { dir, .. }) => Some(dir.clone()),
        _ => None,
    };
    let local = dir.display().to_string();
    app.open_remote_picker();
    typed(&mut app, &format!("app-remote-open:{local}/gone/inner"));
    app.picker_accept();
    let notice = app.notices.take_text().unwrap();
    assert!(
        notice.starts_with("未找到「") && notice.contains("/gone/inner"),
        "{notice}"
    );
    assert!(!notice.contains("最近列表"), "{notice}");
    assert_eq!(browsing(&app), Some(local.clone()));
    assert!(remote::is_connected(&target));
    assert_eq!(app.editor.root(), Some(root.as_path()));
    app.close_picker();
    // 相对于主目录的路径同样给出最近一级上级目录。
    app.open_remote_picker();
    typed(&mut app, "app-remote-open:~/winc-no-such-folder/inner");
    app.picker_accept();
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap();
    let home = home.canonicalize().unwrap().display().to_string();
    let notice = app.notices.take_text().unwrap();
    assert!(
        notice.contains(&format!("{home}/winc-no-such-folder/inner")),
        "{notice}"
    );
    assert_eq!(browsing(&app), Some(home));
    app.close_picker();

    // 最近列表中远端的目录经同一流程打开，不在界面线程上判断它是否存在；本机的目录不经此处。
    assert!(app.state.recent.contains(&root));
    assert!(app.reopen_remote(&root));
    assert!(app.notices.is_empty(), "{:?}", app.notices.text());
    assert_eq!(app.editor.root(), Some(root.as_path()));
    assert!(!app.reopen_remote(&dir));

    // 最近列表中的远端目录已被删除：移出最近列表，连接保留，从它的上级目录开始选择。
    let old = dir.join("old");
    std::fs::create_dir(&old).unwrap();
    let old = winc_backend::virtual_path(&target, old.as_os_str().as_bytes());
    assert!(app.reopen_remote(&old));
    assert_eq!(app.editor.root(), Some(old.as_path()));
    assert!(app.reopen_remote(&root));
    assert!(app.state.recent.contains(&old));
    std::fs::remove_dir(dir.join("old")).unwrap();
    assert!(app.reopen_remote(&old));
    let notice = app.notices.take_text().unwrap();
    assert!(notice.contains("已从最近列表中移除"), "{notice}");
    assert!(!app.state.recent.contains(&old));
    assert_eq!(browsing(&app), Some(local.clone()));
    assert!(remote::is_connected(&target));
    assert_eq!(app.editor.root(), Some(root.as_path()));
    app.close_picker();

    // 连接中断（这里由本程序断开来模拟）：窗口重新获得焦点时提示一次，按钮重新连接。
    remote::disconnect(&target);
    app.check_disk();
    let notice = app.notices.text().map(str::to_owned).unwrap();
    assert!(notice.contains("连接已断开"), "{notice}");
    assert_eq!(
        app.notices.action().cloned(),
        Some(crate::app::NoticeAction::Reconnect(root.clone()))
    );
    // 目录仍然打开，文件树保持原样。
    assert_eq!(app.editor.root(), Some(root.as_path()));
    row_of(&app, "src");
    app.notices.clear();
    app.check_disk();
    assert!(app.notices.is_empty());
    let target = loopback("app-remote-open");
    app.run_top_notice_action();
    assert!(app.notices.is_empty(), "{:?}", app.notices.text());
    std::fs::write(dir.join("after.txt"), "").unwrap();
    app.check_disk();
    row_of(&app, "after.txt");

    // 断开连接：关闭目录并断开，不弹出连接中断的提示；之后经最近列表重新连接。
    assert!(app.run_action(Action::RemoteDisconnect));
    assert_eq!(app.editor.root(), None);
    assert!(!remote::is_connected(&target));
    assert!(app.notices.is_empty(), "{:?}", app.notices.text());
    assert!(!app.action_available(Action::RemoteDisconnect));
    let target = loopback("app-remote-open");
    assert!(app.reopen_remote(&root));
    assert_eq!(app.editor.root(), Some(root.as_path()));

    remote::disconnect(&target);

    // 在主机面板按下 `⇥` 后修改所选主机，取消后回到面板。
    app.open_remote_picker();
    let host = (titles(&app).iter())
        .position(|title| title == "app-remote-open")
        .unwrap();
    app.overlays.picker.selected = host;
    assert!(app.remote_picker_key(&Key::Named(NamedKey::Tab)));
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    assert_eq!(dialog.kind, FormKind::Connect);
    assert_eq!(
        (dialog.name.text(), dialog.running),
        ("app-remote-open", None)
    );
    assert!(dialog.error.is_none() && !app.overlays.picker.open);
    // 密钥文件：不存在时不能连接并说明；存在时按主机记下，`ssh` 的命令带上它，再打开对话框
    // 时已经填好。（连接本身因为测试环境中没有服务程序而失败。）
    let key = dir.join("id_test");
    let fill = |app: &mut App, text: &str| {
        let dialog = app.overlays.form_dialog.as_mut().unwrap();
        dialog.third.set_text("");
        dialog.third.insert(text);
    };
    fill(&mut app, "/winc/no/such/key");
    let plan = app.form_plan(app.overlays.form_dialog.as_ref().unwrap());
    assert!(!plan.enabled);
    assert_eq!(plan.problem.as_deref(), Some("未找到密钥文件"));
    std::fs::write(&key, "").unwrap();
    app.key_file_picked(&key);
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    assert_eq!(dialog.third.text(), key.to_str().unwrap());
    assert_eq!(dialog.focus, crate::layout::DialogPart::Third);
    assert!(
        app.form_plan(app.overlays.form_dialog.as_ref().unwrap())
            .enabled
    );
    app.submit_form_dialog();
    assert_eq!(app.state.remote_key("app-remote-open"), key.to_str());
    assert_eq!(remote::identity(&target).as_deref(), key.to_str());
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    assert!(dialog.error.is_some());
    assert_eq!(dialog.third.text(), key.to_str().unwrap());
    app.close_form_dialog();
    assert!(app.overlays.picker.open);
    // 移除主机时一并移除它的最近目录和密钥。并行的测试可能已登记新的连接，行号需重新查找。
    let host = (titles(&app).iter())
        .position(|title| title == "app-remote-open")
        .unwrap();
    app.overlays.picker.selected = host;
    paint(&mut app);
    let forget = crate::app::PickerPart::ForgetRemote(host);
    app.press_picker_part(forget);
    assert!(!app.state.recent.contains(&root));
    assert!(!titles(&app).iter().any(|title| title == "app-remote-open"));
    assert_eq!(app.state.remote_key("app-remote-open"), None);
    assert_eq!(remote::identity(&target), None);
    app.close_picker();
    remote::disconnect(&target);
}

/// 远端主机上的终端里粘贴剪贴板中的图片或本机文件：先传到那台主机上的缓存目录，再粘贴那里的
/// 路径（那里的程序读不到本机的剪贴板）。
#[test]
fn clipboard_images_pasted_into_a_remote_terminal_are_sent_there_first() {
    let _connections = remote_test();
    let dir = sample_folder("remote-terminal-paste")
        .canonicalize()
        .unwrap();
    let cache = dir.join("cache");
    *crate::app::terminal::upload::CACHE.lock().unwrap() = Some(cache.clone());
    let target = loopback("app-remote-terminal-paste");
    let root = winc_backend::virtual_path(&target, dir.as_os_str().as_bytes());
    let mut app = blank_app(false);
    app.config.remote_enabled = Some(true);
    app.open_folder(&root);
    super::terminal::show_terminal(&mut app, "\x1b[?2004h");
    let id = app.terminal.tab().unwrap().id;
    app.terminal.tab_mut().unwrap().cwd = root.as_os_str().as_bytes().to_vec();
    let log = app.attach_recording_helper(&dir);
    let pasted = |app: &App, from: usize| -> String {
        let sent = app.input_sent_to(&log, id);
        let text = String::from_utf8(sent[from..].to_vec()).unwrap();
        let inner = text
            .strip_prefix("\x1b[200~")
            .and_then(|t| t.strip_suffix("\x1b[201~"));
        inner.unwrap_or_else(|| panic!("{text:?}")).to_owned()
    };
    let folder = cache.join("app.forge.desktop/paste");

    // 剪贴板里只有图片：存为缓存目录中的 PNG，粘贴它在那台主机上的路径。
    let png = winc_editor::paste::encode_png(1, 1, &[255, 0, 0, 255]).unwrap();
    app.clipboard.copied = None;
    app.clipboard.copied_image = Some(png.clone());
    app.terminal_paste();
    let path = pasted(&app, 0);
    assert!(path.starts_with(folder.to_str().unwrap()), "{path}");
    assert!(path.ends_with(".png"), "{path}");
    assert_eq!(std::fs::read(&path).unwrap(), png);
    assert!(app.notices.is_empty(), "{:?}", app.notices.text());

    // 从文件管理器复制的本机文件：传过去，名字里的空白换掉，粘贴的路径不需要引号。剪贴板里
    // 同时有文件名的文字（访达复制文件时如此），仍然传文件。
    let shot = dir.join("my shot.png");
    std::fs::write(&shot, &png).unwrap();
    app.clipboard.copied_image = None;
    app.clipboard.copied = Some("my shot.png".into());
    app.clipboard.copied_files = vec![shot];
    let before = app.input_sent_to(&log, id).len();
    app.terminal_paste();
    let path = pasted(&app, before);
    assert!(
        path.starts_with(folder.to_str().unwrap()) && path.ends_with("-my_shot.png"),
        "{path}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), png);

    // ⌃V：有程序运行、在主屏上、开启了括号粘贴时同样先传再粘贴路径。shell 的提示符下（⌃V 是
    // 逐字输入）、备用屏上的程序（vim 的 ⌃V 是列选择）和剪贴板里只有文字时仍然发给程序。
    app.clipboard.copied = None;
    app.clipboard.copied_files.clear();
    app.clipboard.copied_image = Some(png.clone());
    app.terminal.tab_mut().unwrap().process = "bash".into();
    assert!(!app.ctrl_v_uploads());
    app.terminal.tab_mut().unwrap().process = "claude".into();
    let before = app.input_sent_to(&log, id).len();
    assert!(app.ctrl_v_uploads());
    assert!(pasted(&app, before).starts_with(folder.to_str().unwrap()));
    app.terminal
        .tab_mut()
        .unwrap()
        .modes
        .set(Modes::ALT_SCREEN, true);
    assert!(!app.ctrl_v_uploads());
    app.terminal
        .tab_mut()
        .unwrap()
        .modes
        .set(Modes::ALT_SCREEN, false);
    app.clipboard.copied = Some("text".into());
    assert!(!app.ctrl_v_uploads());
    app.clipboard.copied = None;
    app.terminal
        .tab_mut()
        .unwrap()
        .modes
        .set(Modes::BRACKETED_PASTE, false);
    assert!(!app.ctrl_v_uploads());
    app.terminal
        .tab_mut()
        .unwrap()
        .modes
        .set(Modes::BRACKETED_PASTE, true);

    // 目录和超过上限的文件不传：说明原因，什么也不粘贴。
    app.clipboard.copied_files = vec![dir.join("cache")];
    let before = app.input_sent_to(&log, id).len();
    app.terminal_paste();
    assert_eq!(app.input_sent_to(&log, id).len(), before);
    let notice = app.notices.take_text().unwrap();
    assert!(notice.contains("不能把文件夹粘贴到远端终端"), "{notice}");
    let large = dir.join("large.bin");
    let file = std::fs::File::create(&large).unwrap();
    file.set_len(crate::app::terminal::upload::MAX_UPLOAD + 1)
        .unwrap();
    app.clipboard.copied_files = vec![large];
    app.terminal_paste();
    assert_eq!(app.input_sent_to(&log, id).len(), before);
    let notice = app.notices.take_text().unwrap();
    assert!(notice.contains("太大"), "{notice}");

    *crate::app::terminal::upload::CACHE.lock().unwrap() = None;
    remote::disconnect(&target);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 回归（#272）：系统剪贴板的文件列表放不下远端的文件，写入失败被忽略，粘贴时用的是剪贴板里
/// 原有的内容：旧文字写成 `untitled.txt`，旧的本机文件被复制到远端，剪切永远不移动。
#[test]
fn files_copied_in_a_remote_tree_are_pasted_there() {
    let _connections = remote_test();
    let dir = search_folder("remote-tree-copy").canonicalize().unwrap();
    std::fs::write(dir.join("notes.txt"), "note\n").unwrap();
    std::fs::create_dir(dir.join("into-copy")).unwrap();
    std::fs::create_dir(dir.join("into-cut")).unwrap();
    let stale = sample_folder("remote-tree-stale").join("a.txt");
    let target = loopback("app-remote-tree-copy");
    let root = winc_backend::virtual_path(&target, dir.as_os_str().as_bytes());
    let mut app = blank_app(false);
    app.config.remote_enabled = Some(true);
    app.open_folder(&root);
    let select = |app: &mut App, name: &str| {
        let row = row_of(app, name);
        app.editor.workspace.as_mut().unwrap().selected = Some(row);
    };
    let notes = root.join("notes.txt");

    // 剪贴板里原有本机的文件：复制远端的文件以后，粘贴的是远端的文件。系统剪贴板里写的是它在
    // 那台主机上的路径，粘贴到终端、聊天窗口里可以直接用。
    app.clipboard.copied_files = vec![stale.clone()];
    app.copy_entry(&notes);
    let native = dir.join("notes.txt").to_string_lossy().into_owned();
    assert_eq!(app.clipboard_text(), Some(native.clone()));
    assert_eq!(app.clipboard_files(), std::slice::from_ref(&notes));
    select(&mut app, "into-copy");
    app.paste_into_tree();
    assert_eq!(
        std::fs::read_to_string(dir.join("into-copy/notes.txt")).unwrap(),
        "note\n"
    );
    assert!(!dir.join("into-copy/a.txt").exists() && dir.join("notes.txt").exists());
    assert!(app.notices.is_empty(), "{:?}", app.notices.text());

    // 剪切：粘贴时移过去，只移一次。
    app.cut_entries(std::slice::from_ref(&notes));
    assert_eq!(
        *app.link.shared.cut_files.borrow(),
        std::slice::from_ref(&notes)
    );
    select(&mut app, "into-cut");
    app.paste_into_tree();
    assert!(dir.join("into-cut/notes.txt").exists() && !dir.join("notes.txt").exists());
    assert!(app.link.shared.cut_files.borrow().is_empty());

    // 粘贴到编辑区：非 Markdown 文档中写那台主机上的路径，不写本机的虚拟路径。
    let moved = root.join("into-cut/notes.txt");
    app.copy_entry(&moved);
    app.open_path(&root.join("src/main.rs"));
    app.focus = Focus::Editor;
    app.select(0, 0);
    app.paste();
    let text = app
        .editor
        .active()
        .unwrap()
        .text_range(0, usize::MAX)
        .unwrap();
    let native = dir
        .join("into-cut/notes.txt")
        .to_string_lossy()
        .into_owned();
    assert!(text.starts_with(&native), "{text}");

    // 复制以后剪贴板被别的内容替换（这里由本程序写入一段文字）：不再当作复制的文件。
    app.copy_entry(&moved);
    app.set_clipboard("other".into(), false);
    assert!(app.clipboard_files().is_empty());
    assert!(app.link.shared.remote_copy.borrow().is_none());

    // 本程序写入的文字与复制时写入的路径相同（例如「复制路径」）：同样不再当作复制的文件。
    app.copy_entry(&moved);
    let path = app.clipboard_text().unwrap();
    app.set_clipboard(path, false);
    assert!(app.clipboard_files().is_empty());

    // 写不进剪贴板：说明原因，上一次的剪切仍然有效。
    app.cut_entries(std::slice::from_ref(&moved));
    app.clipboard.unavailable = true;
    app.copy_entry(&root.join("src/main.rs"));
    let notice = app.notices.take_text().unwrap();
    assert!(notice.contains("无法写入系统剪贴板"), "{notice}");
    app.clipboard.unavailable = false;
    assert_eq!(app.clipboard_files(), std::slice::from_ref(&moved));
    assert_eq!(
        *app.link.shared.cut_files.borrow(),
        std::slice::from_ref(&moved)
    );

    // 剪切的远端文件粘贴到另一个窗口里本机的目录：不同主机之间不能移动，改为复制，原处的保留。
    // 两个窗口共用各窗口间的状态和系统剪贴板。
    let local = sample_folder("remote-tree-local").canonicalize().unwrap();
    let mut other = app_with(&local, false);
    other.link.shared = std::rc::Rc::clone(&app.link.shared);
    other.clipboard.copied = app.clipboard.copied.clone();
    other.paste_into_tree();
    let notice = other.notices.take_text().unwrap();
    assert!(notice.contains("不同主机之间不能移动"), "{notice}");
    assert!(local.join("notes.txt").exists() && dir.join("into-cut/notes.txt").exists());
    assert!(app.link.shared.cut_files.borrow().is_empty());
    let _ = std::fs::remove_dir_all(&local);

    remote::disconnect(&target);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(stale.parent().unwrap());
}

#[test]
fn remote_ssh_host_is_shown_in_status_bar_left_pill() {
    let _connections = remote_test();
    let base = search_folder("remote-status-ip");
    let dir = base.join("root");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.rs"), "fn main() {}\n").unwrap();
    let dir = dir.canonicalize().unwrap();
    let target = loopback("root@124.221.42.97");
    let root = winc_backend::virtual_path(&target, dir.as_os_str().as_bytes());
    let mut app = blank_app(false);
    app.config.remote_enabled = Some(true);
    app.open_folder(&root);
    app.open_path(&root.join("main.rs"));
    paint(&mut app);

    let (badge, troubled) = app.remote_status_badge().expect("remote status badge");
    assert_eq!(badge, "SSH: root@124.221.42.97");
    assert!(!troubled);
    assert_eq!(app.project_name().as_deref(), Some("root"));
    assert_eq!(
        crate::app::git::worktree::remote_kind_tag(&root),
        Some("[SSH]")
    );
    assert_eq!(app.crumbs()[0].name, "root");

    let (rect, _) = app
        .hits
        .status
        .iter()
        .find(|(_, item)| *item == crate::app::StatusItem::Remote)
        .expect("remote pill hit rect");
    assert!(
        rect.x < app.layout.status.x + 40.0,
        "pill at left: {rect:?}"
    );
    assert!(rect.w > 120.0, "pill wide enough for full IP: {rect:?}");

    remote::disconnect(&target);
    let _ = std::fs::remove_dir_all(&base);
}
