use super::*;

#[test]
fn a_report_is_not_mistaken_for_the_formatted_text() {
    let report = "Formatted 1 file (0 changed) in 0.01 seconds.\n";
    for (input, output, kept) in [
        ("select a from t", "SELECT a\nFROM t\n", true),
        ("void main() {}\n", report, false),
        ("a = 1\n", "Formatted 1 file\n", false),
        ("{}\n", "{ }\n", true),
        ("{}\n", "done\n", false),
        ("中文abc说明\n", "中文 abc 说明\n", true),
    ] {
        assert_eq!(keeps_words(input, output), kept, "{input:?} {output:?}");
    }
}
