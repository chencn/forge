//! `diff_view` 模块的测试：两侧各自排列的显示行、滚动位置与显示行的换算、长段折叠与展开、
//! 逐词标记，以及重新比较后沿用的状态。

use super::*;

fn view(old: &str, new: &str) -> DiffView {
    let language = winc_syntax::detect("a.rs");
    DiffView::new(
        DiffSide::new("old", old, None, language),
        DiffSide::new("new", new, None, language),
    )
}

fn numbered(n: usize) -> String {
    (0..n).map(|i| format!("line {i}\n")).collect()
}

#[test]
fn editing_the_right_side_rediffs_and_maps_lines() {
    let old = numbered(40);
    let mut v = view(&old, &old.replace("line 20\n", "line twenty\n"));
    assert_eq!(v.hunks.len(), 1);
    // 右侧第 2 行位于开头的折叠内，展开后才显示。
    assert!(matches!(
        v.rows[RIGHT][v.row_of_new(2)],
        SideRow::Fold { .. }
    ));
    v.reveal_line(RIGHT, 2);
    assert_eq!(v.line_at(RIGHT, v.row_of_new(2)), Some(2));

    // 还原后两侧相同。
    v.set_new_text(Rope::from_str(&old));
    assert!(v.is_identical());
    // 修改另一处。
    v.set_new_text(Rope::from_str(&old.replace("line 3\n", "line three\n")));
    assert_eq!(v.hunks.len(), 1);
    assert_eq!(v.hunks[0].new, 3..4);
    assert_eq!(v.old_lines(0), "line 3\n");
}

#[test]
fn comparing_elsewhere_then_applying_matches_comparing_in_place() {
    let old = numbered(50);
    let new = old.replace("line 3\n", "three\n").replace("line 40\n", "");
    let mut a = view(&old, &old);
    let mut b = view(&old, &old);
    a.set_new_text(Rope::from_str(&new));
    let compared = Compared::new(&b.old.text, &Rope::from_str(&new));
    b.apply(Rope::from_str(&new), compared);
    assert_eq!(
        (a.hunks.clone(), a.keys.clone()),
        (b.hunks.clone(), b.keys.clone())
    );
    assert_eq!(a.rows, b.rows);
    // 只读一侧的选区：读取选中的文本。
    let range = (b.old.text.line_to_char(2), b.old.text.line_to_char(4));
    b.read_selection = Some(ReadSelection { side: LEFT, range });
    assert_eq!(b.read_selected().as_deref(), Some("line 2\nline 3\n"));
    let range = (b.new.text.line_to_char(0), b.new.text.line_to_char(1));
    b.read_selection = Some(ReadSelection { side: RIGHT, range });
    assert_eq!(b.read_selected(), Some(b.new.text.line(0).to_string()));
    // 光标位于选区的终点；没有选中内容时同样有光标。
    assert_eq!(b.read_caret(), Some((RIGHT, range.1)));
    b.read_selection = Some(ReadSelection {
        side: RIGHT,
        range: (range.0, range.0),
    });
    assert_eq!(b.read_selected(), None);
    assert_eq!(b.read_caret(), Some((RIGHT, range.0)));
}

mod measure {
    //! 重新比较的耗时测量：右侧每修改一个字符即重新比较一次。

    use super::*;

    /// 测量右侧修改一个字符后重新比较的耗时。
    ///
    /// `cargo test -p winc-editor measure_rediff -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn measure_rediff() {
        let language = winc_syntax::detect("a.rs");
        for n in [2_000, 10_000, 50_000] {
            let old: String = (0..n)
                .map(|i| format!("    let value_{i} = compute(value_{i}, \"text {i}\");\n"))
                .collect();
            let mut new = old.replace("value_7 ", "value_seven ");
            new = new.replace("value_1500 ", "value_x ");
            let mut v = DiffView::new(
                DiffSide::new("a", &old, None, language),
                DiffSide::new("b", &new, None, language),
            );
            let mut rope = Rope::from_str(&new);
            let start = std::time::Instant::now();
            for i in 0..20 {
                rope.insert(
                    rope.line_to_char(n / 2) + 4,
                    if i % 2 == 0 { "x" } else { "y" },
                );
                v.set_new_text(rope.clone());
            }
            eprintln!("{n} 行：{:?} / 次", start.elapsed() / 20);
        }
    }
}

#[test]
fn continuous_inline_changes_keep_full_lines_between_partial_endpoints() {
    let marks = |old: &str, new: &str| {
        let old = Rope::from_str(old);
        let new = Rope::from_str(new);
        inline_marks(
            &old,
            &new,
            &LineHunk {
                old: 0..line_total(&old),
                new: 0..line_total(&new),
            },
        )
        .unwrap()
    };
    let old = "prefix deleted\nwhole line\nanother line\ndeleted suffix\n";
    let new = "prefix suffix\n";
    let removed = marks(old, new);
    assert_eq!(removed.continuous[LEFT], [false, true, true, false]);
    let added = marks(new, old);
    assert_eq!(added.continuous[RIGHT], [false, true, true, false]);
    let replaced = marks("old\ntext\n", "new\ncode\n");
    assert!(replaced.continuous.iter().flatten().all(|keep| !keep));
}
