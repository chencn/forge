//! `output` 的测试：命令的排版、输出的截断和地址中凭据的替换。

use std::path::Path;

use super::*;

#[test]
fn credentials_in_urls_are_replaced() {
    assert_eq!(
        redact("fatal: https://me:secret@host/a.git and http://token@h/b"),
        "fatal: https://***@host/a.git and http://***@h/b",
    );
}

/// 回归：截断点落在地址中间时，开头剩下的凭据没有 `://`，必须在截断之前替换。
#[test]
fn truncation_never_exposes_credentials() {
    let url = "https://me:secret@host/a.git\n";
    let cut = url.find("secret").unwrap() + 2;
    let output = format!("{url}{}", "x".repeat(TEXT_LIMIT - (url.len() - cut)));
    let text = entry(Path::new("/r"), &["push"], Some(1), &output);
    assert!(!text.contains("cret"), "{}", &text[..80]);
}

/// 边运行边记录：命令一开始就写下仓库和命令两行；输出按整行写入，没凑成一行的部分等后面的
/// 输出；结束时补上剩下的输出和退出码。记录是全局的，别的测试同时在写，这里只按包含判断。
#[test]
fn a_running_command_is_recorded_line_by_line() {
    let root = Path::new("/live-record-test");
    let live = begin(root, &["push", "https://me:secret@host/a.git"]);
    let header = "/live-record-test\n$ git push https://***@host/a.git\n";
    assert!(output_text().contains(header));

    // 半行不写入；凑成整行后一起写入，其中的凭据已经替换。
    feed(&live, b"remote: live-record https://me:se");
    assert!(!output_text().contains("remote: live-record"));
    feed(&live, b"cret@host/a.git\nlive-record-tail");
    assert!(output_text().contains("remote: live-record https://***@host/a.git\n"));
    assert!(!output_text().contains("live-record-tail"));

    // 结束：剩下的半行和退出码一次写入。
    finish(&live, Some(0), b"ignored when lines were streamed");
    let status = winc_i18n::t!("git-output-exit-code", code = "0");
    assert!(output_text().contains(&format!("live-record-tail\n{status}\n")));
    assert!(!output_text().contains("ignored when lines were streamed"));
    assert!(!output_text().contains("me:secret"));
}
