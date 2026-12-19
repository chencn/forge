use super::*;

#[test]
fn registered_rules_follow_gitignore_and_default_to_the_built_in_list() {
    let root = std::env::temp_dir().join(format!("winc-exclude-{}", std::process::id()));
    let path = |rel: &str| root.join(rel);
    // 没有登记：按默认的名单，只看名字。
    let cases = [
        (".git", true, true),
        ("src/.idea", true, true),
        (".github", true, false),
    ];
    for (rel, dir, expected) in cases {
        assert_eq!(excluded(&path(rel), dir), expected, "{rel}");
    }

    let patterns = [
        "**/.idea",
        "*.exe~",
        "/build",
        "logs/",
        "!keep.exe~",
        "[z-a]",
    ];
    let patterns = patterns.map(str::to_owned);
    assert_eq!(set_exclude(&root, Some(&patterns)), ["[z-a]"]);
    let cases = [
        // 不再按默认的名单：`.git` 显示出来。
        (".git", true, false),
        ("a/b/.idea", true, true),
        ("app.exe~", false, true),
        ("keep.exe~", false, false),
        ("build", true, true),
        ("src/build", true, false),
        ("logs", true, true),
        ("logs", false, false),
    ];
    for (rel, dir, expected) in cases {
        assert_eq!(excluded(&path(rel), dir), expected, "{rel}");
    }
    let (found, rules) = rules_for(&path("a/b"));
    assert_eq!(
        (found, rules.patterns().map(<[_]>::len)),
        (root.clone(), Some(6))
    );
    assert!(rules.excludes_any(&root, &path("a/.idea/workspace.xml")));
    assert!(!rules.excludes_any(&root, &path("a/src/main.rs")));

    set_exclude(&root, None);
    assert!(excluded(&path(".git"), true));
}
