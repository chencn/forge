//! 更新日志的测试：按版本取舍，以及图片和 HTML 的失效。

use super::*;

/// 三个版本的更新日志，从新到旧。
#[test]
fn images_and_html_are_made_inert_outside_code() {
    let made = |text: &str| inert(text);
    assert_eq!(
        made("- ![图](https://a.example/x.png)\n"),
        "- \\![图](https://a.example/x.png)\n"
    );
    assert_eq!(
        made("<img src=\"https://a.example/x\">\n"),
        "&lt;img src=\"https://a.example/x\">\n"
    );
    // 行内代码和围栏代码块中的内容不变。
    assert_eq!(
        made("输入 `- [ ` 和 `<kbd>`！\n"),
        "输入 `- [ ` 和 `<kbd>`！\n"
    );
    assert_eq!(made("``a ` <b>`` <i>\n"), "``a ` <b>`` &lt;i>\n");
    assert_eq!(
        made("```\n<b> ![x](y)\n```\n<b>\n"),
        "```\n<b> ![x](y)\n```\n&lt;b>\n"
    );
    // 没有结束的反引号是普通文字，其后的内容仍然处理。
    assert_eq!(made("a ` <b>\n"), "a ` &lt;b>\n");
    // 链接、加粗和感叹号不受影响。
    let plain = "- **加粗**、[链接](https://winc.si)，完成！\n";
    assert_eq!(made(plain), plain);
}
