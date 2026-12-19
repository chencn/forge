//! 忽略规则的写法：路径锚定到仓库根目录，通配符按字面匹配。

use super::*;

#[test]
fn lines_anchor_paths_and_escape_wildcards() {
    let line = |path: &str, kind| ignore_line(Path::new(path), kind);
    assert_eq!(line("src/a b.rs", IgnoreKind::File).unwrap(), "/src/a b.rs");
    assert_eq!(line("src/a.rs", IgnoreKind::Extension).unwrap(), "*.rs");
    assert_eq!(line("src/x/a.rs", IgnoreKind::Folder).unwrap(), "/src/x/");
    assert_eq!(line("out", IgnoreKind::Directory).unwrap(), "/out/");
    // 根目录下的文件没有所在目录，没有扩展名的文件没有扩展名的写法。
    assert_eq!(line("a.rs", IgnoreKind::Folder), None);
    assert_eq!(line("Makefile", IgnoreKind::Extension), None);
    // 通配符按字面匹配；末尾的空格不被忽略；含换行符的名称无法写成一行。
    assert_eq!(line("[x]*.md", IgnoreKind::File).unwrap(), "/\\[x\\]\\*.md");
    assert_eq!(line("note ", IgnoreKind::File).unwrap(), "/note\\ ");
    assert_eq!(line("a\nb", IgnoreKind::File), None);
}
