//! 终端历史行与选区的测试：行号映射、按词与按行复制、折叠后的显示行。

use super::*;

fn tab_with(screen: &[&str], history: &[&str]) -> TermTab {
    let size = Size {
        cols: 20,
        rows: screen.len() as u16,
        width: 0,
        height: 0,
    };
    let mut tab = TermTab::new(1, size);
    let line = |s: &&str| Line {
        text: s.to_string(),
        ..Line::default()
    };
    tab.rows = screen.iter().map(line).collect();
    tab.history = (100, 100 + history.len() as u64);
    tab.store_history(100, history.iter().map(line).collect());
    tab
}

#[test]
fn a_wide_character_wrapped_to_the_next_row_copies_without_the_filler() {
    use winc_pty::protocol::{Run, Style};

    // 「界」在上一行放不下而换到下一行：上一行末尾是带 `FILLER` 的占位空格。
    let mut tab = tab_with(&["abc ", "界d"], &[]);
    let filler = Style {
        attrs: Attrs(Attrs::FILLER),
        ..Style::default()
    };
    tab.rows[0].wrapped = true;
    tab.rows[0].runs = vec![
        Run {
            start: 0,
            style: Style::default(),
        },
        Run {
            start: 3,
            style: filler,
        },
    ];
    tab.select_all();
    assert_eq!(tab.selected_text().unwrap().unwrap(), "abc界d");
}

#[test]
fn lines_gone_from_the_scrollback_are_not_asked_for_again() {
    let mut tab = tab_with(&["x"], &["a", "b"]);
    // 选区从已经移除的第 90 行开始：只算还在的行，不去要第 90 行。
    tab.selection = Some(Selection {
        anchor: Point { line: 90, col: 0 },
        head: Point {
            line: 102,
            col: usize::MAX,
        },
        unit: Unit::Char,
    });
    assert_eq!(tab.selected_text().unwrap().as_deref(), Some("a\nb\nx"));
    // 缺的行取过一次还没有：跳过它们复制，不再要。
    tab.cache.remove(&101);
    assert_eq!(tab.selected_text(), Err((101, 102)));
    assert_eq!(tab.selected_text_lossy().as_deref(), Some("a\nx"));
}

#[test]
fn pruning_keeps_the_selection_and_the_rows_near_the_view() {
    let lines = || -> Vec<Line> {
        let line = |i| Line {
            text: format!("h{i}"),
            ..Line::default()
        };
        (0..400).map(line).collect()
    };
    // 没有选区：取回的行只留网格附近的，远处的都移除。
    let mut tab = tab_with(&["a", "b"], &[]);
    tab.history = (100, 500);
    tab.store_history(100, lines());
    tab.prune();
    assert!(tab.cache.contains_key(&499) && !tab.cache.contains_key(&130));

    // 选区用到的行不移除，选区之外远离网格的行同样移除。
    let mut tab = tab_with(&["a", "b"], &[]);
    tab.history = (100, 500);
    let point = |line| Point { line, col: 0 };
    tab.selection = Some(Selection {
        anchor: point(150),
        head: point(120),
        unit: Unit::Char,
    });
    tab.store_history(100, lines());
    tab.prune();
    assert!((120..=150).all(|line| tab.cache.contains_key(&line)));
    assert!(!tab.cache.contains_key(&119) && !tab.cache.contains_key(&151));
    assert!(tab.cache.contains_key(&499));
}

#[test]
fn busy_treats_windows_shells_and_paths_as_idle() {
    let mut tab = tab_with(&["hi"], &[]);
    for shell in [
        "cmd",
        "cmd.exe",
        "CMD.EXE",
        r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
        r"C:\Program Files\PowerShell\7\pwsh.exe",
        "PowerShell_ISE.exe",
    ] {
        tab.process = shell.to_string();
        assert_eq!(tab.busy(), None, "{shell} should count as an idle shell");
    }
    for process in [
        "node.exe",
        r"C:\Program Files\nodejs\node.exe",
        "spring-boot",
    ] {
        tab.process = process.to_string();
        assert_eq!(tab.busy(), Some(process), "{process} should count as busy");
    }
}
