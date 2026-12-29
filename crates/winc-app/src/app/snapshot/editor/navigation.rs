//! 导航与键位的测试：命令面板（⇧⌘P）、转到定义（F12）、查找引用（⇧F12）、转到符号（⌘F12、⇧⌘O）、
//! 后退与前进、快捷键、编辑命令，以及粘滞滚动。

use super::*;
use crate::app::editor::definition::PlacesKind;

/// 将光标放在当前文档中 `word` 第 `nth` 次出现（从 0 起）的位置，偏移为词首之后 1 个字符。
fn caret_on(app: &mut App, word: &str, nth: usize) {
    let text = app
        .editor
        .active()
        .unwrap()
        .text_range(0, usize::MAX)
        .unwrap();
    let at = text.match_indices(word).nth(nth).unwrap().0;
    let pos = text[..at].chars().count() + 1;
    app.select(pos, pos);
}

fn active_name(app: &App) -> String {
    app.editor.active().unwrap().name().into_owned()
}

#[test]
fn a_member_call_goes_to_the_receiver_type_not_the_same_name_here() {
    let dir = winc_config::files::canonicalize(sample_folder("definition-receiver")).unwrap();
    let controller = "class LoginController {
    private final LoginService loginService;
    private final AuditLog audit;
    private final Clock clock;

    public Result loginVerify(String token) {
        audit.record(token);
        clock.record(token);
        return Help.ok(loginService.loginVerify(token), this.loginVerify(token));
    }

    void record(String token) {
    }
}
";
    for (name, text) in [
        ("LoginController.java", controller),
        (
            "LoginService.java",
            "interface LoginService {\n    Token loginVerify(String token);\n}\n",
        ),
        (
            "LoginServiceImpl.java",
            "class LoginServiceImpl implements LoginService {\n    public Token loginVerify(String token) {\n        return null;\n    }\n}\n",
        ),
        (
            "Recorder.java",
            "class Recorder {\n    public void record(String token) {\n    }\n}\n",
        ),
    ] {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let mut app = app_with(&dir, false);
    let open = |app: &mut App| app.open_path(&dir.join("LoginController.java"));
    let listed = |app: &App| -> Vec<(String, usize)> {
        let places = app.overlays.picker.places().unwrap();
        assert_eq!(places.kind, PlacesKind::Definitions);
        places
            .items
            .iter()
            .map(|p| (p.relative.clone(), p.line))
            .collect()
    };

    // 接收者的类型是 `LoginService`：只列出以该类型命名的文件，接口中的声明在前；
    // 不列出本类中的同名方法。
    open(&mut app);
    caret_on(&mut app, "loginVerify", 1);
    app.go_to_definition();
    assert_eq!(
        listed(&app),
        [
            ("LoginService.java".to_owned(), 1),
            ("LoginServiceImpl.java".to_owned(), 1),
        ]
    );
    app.close_picker();

    // `this.` 之后的调用仍然跳到本类中的方法。
    caret_on(&mut app, "loginVerify", 2);
    app.go_to_definition();
    assert_eq!(active_name(&app), "LoginController.java");
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().pos_to_line_col(doc.selection.from()).0, 5);

    // 没有以接收者类型命名的文件：本类和其他文件中的同名方法一并列出，本类在前。
    caret_on(&mut app, "record", 0);
    app.go_to_definition();
    assert_eq!(
        listed(&app),
        [
            ("LoginController.java".to_owned(), 11),
            ("Recorder.java".to_owned(), 1),
        ]
    );
    app.close_picker();
    let _ = std::fs::remove_dir_all(&dir);
}

/// 在旁边窗格转到定义：未分栏时向右拆分并在右窗格打开定义，原窗格保持调用处不动；
/// 切回左窗格再对另一符号调用时，更新右窗格而不影响左窗格。
#[test]
fn go_to_definition_beside_keeps_call_site_pane_and_updates_side_pane() {
    let dir = sample_folder("def-beside");
    let caller = dir.join("caller.rs");
    let first = dir.join("first.rs");
    let second = dir.join("second.rs");
    std::fs::write(
        &caller,
        "fn helper() {}\nfn run() {\n    alpha();\n    beta();\n    helper();\n}\n",
    )
    .unwrap();
    std::fs::write(&first, "pub fn alpha() {}\n").unwrap();
    std::fs::write(&second, "pub fn beta() {}\n").unwrap();

    let mut app = app_with(&dir, false);
    app.open_path(&caller);
    assert!(!app.editor.panes.is_split());

    // 光标放到 alpha，调用在旁边窗格转到定义。
    let text = app
        .editor
        .active()
        .unwrap()
        .text_range(0, usize::MAX)
        .unwrap();
    let alpha_pos = text.find("alpha").unwrap();
    app.select(alpha_pos, alpha_pos);
    app.go_to_definition_beside();
    app.poll_definitions();
    assert!(app.editor.panes.is_split());
    assert_eq!(
        app.editor.active().and_then(|d| d.path.as_deref()),
        Some(first.as_path())
    );

    // 切回左窗格，确认调用文件与光标位置均未改变，再对 beta 调用。
    app.cycle_pane(false);
    assert_eq!(
        app.editor.active().and_then(|d| d.path.as_deref()),
        Some(caller.as_path())
    );
    assert_eq!(app.editor.active().unwrap().selection.head, alpha_pos);

    let beta_pos = text.find("beta").unwrap();
    app.select(beta_pos, beta_pos);
    app.go_to_definition_beside();
    app.poll_definitions();
    assert_eq!(
        app.editor.active().and_then(|d| d.path.as_deref()),
        Some(second.as_path())
    );
    app.cycle_pane(false);
    assert_eq!(
        app.editor.active().and_then(|d| d.path.as_deref()),
        Some(caller.as_path())
    );
    assert_eq!(app.editor.active().unwrap().selection.head, beta_pos);

    // 已分栏（右窗格为 second.rs）时，对同文件内的 helper 调用在旁边窗格转到定义：
    // 右窗格应打开 caller.rs 并跳到 helper 定义，而不是跳进 second.rs。
    let helper_call = text.rfind("helper").unwrap();
    app.select(helper_call, helper_call);
    app.go_to_definition_beside();
    assert_eq!(
        app.editor.active().and_then(|d| d.path.as_deref()),
        Some(caller.as_path())
    );
    assert_eq!(
        app.editor
            .active()
            .unwrap()
            .text()
            .pos_to_line_col(app.editor.active().unwrap().selection.from())
            .0,
        0
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 无 LSP 时按关联语言收敛项目定义搜索，跳过游戏场景等无关文本资产文件（#2864）。
#[test]
fn definition_search_scopes_to_related_languages_and_skips_unrelated_assets() {
    let dir = sample_folder("def-csharp-scope");
    let player = dir.join("Player.cs");
    let enemy = dir.join("Enemy.cs");
    let scene = dir.join("Main.unity");
    std::fs::write(
        &player,
        "class Player {\n    Enemy target;\n    MonoBehaviour owner;\n}\n",
    )
    .unwrap();
    std::fs::write(&enemy, "class Enemy {}\n").unwrap();
    std::fs::write(&scene, "class Enemy {}\nclass MonoBehaviour {}\n").unwrap();

    let mut app = app_with(&dir, false);
    app.open_path(&player);

    // 1. 项目内有 C# 定义时直接跳到 `.cs`，不列出 `.unity` 资产文件中的同名文本。
    caret_on(&mut app, "Enemy", 0);
    app.go_to_definition();
    app.poll_definitions();
    assert_eq!(active_name(&app), "Enemy.cs");

    // 2. 引擎外部类在 `.cs` 中无定义时，同样跳过 `.unity` 资产文件，不会误跳到场景文件。
    app.open_path(&player);
    caret_on(&mut app, "MonoBehaviour", 0);
    app.go_to_definition();
    app.poll_definitions();
    assert_eq!(active_name(&app), "Player.cs");
    assert!(app.overlays.picker.places().is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

/// `editor.openPlacesBeside` 控制单击位置浮窗中的结果是否拆屏到旁边窗格，Alt 单击始终在旁边打开。
#[test]
fn open_places_beside_controls_clicking_a_places_row() {
    let dir = sample_folder("places-click-beside");
    let main = dir.join("main.rs");
    let first = dir.join("first.rs");
    let second = dir.join("second.rs");
    std::fs::write(&main, "fn run() {\n    target();\n}\n").unwrap();
    std::fs::write(&first, "pub fn target() {}\n").unwrap();
    std::fs::write(&second, "pub fn target() {}\n").unwrap();

    let click_first_row = |app: &mut App, alt: bool| {
        caret_on(app, "target", 0);
        app.go_to_definition();
        app.poll_definitions();
        assert!(app.overlays.picker.places().is_some());
        paint(app);
        let parts = crate::app::workspace::picker::picker_parts(app, app.layout.picker);
        let row = parts.row(0, app.overlays.picker.scroll);
        app.pointer.modifiers = if alt {
            ModifiersState::ALT
        } else {
            ModifiersState::empty()
        };
        click(app, (row.x + 12.0, row.y + row.h / 2.0));
        app.pointer.modifiers = ModifiersState::empty();
    };

    // 关闭开关后：普通单击留在当前窗格，不拆屏；Alt 单击仍在旁边窗格打开。
    let mut app = app_with(&dir, false);
    app.config.open_places_beside = Some(false);
    app.open_path(&main);
    click_first_row(&mut app, false);
    assert!(!app.editor.panes.is_split());
    assert!(matches!(
        active_name(&app).as_str(),
        "first.rs" | "second.rs"
    ));

    app.open_path(&main);
    click_first_row(&mut app, true);
    assert!(app.editor.panes.is_split());

    // 恢复默认（开启）：回到单窗格后，普通单击拆屏到旁边窗格。
    app.close_tab(app.editor.active.unwrap());
    assert!(!app.editor.panes.is_split());
    app.config.open_places_beside = None;
    app.open_path(&main);
    click_first_row(&mut app, false);
    assert!(app.editor.panes.is_split());

    let _ = std::fs::remove_dir_all(&dir);
}
