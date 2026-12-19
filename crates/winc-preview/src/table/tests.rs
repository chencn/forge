//! 表格读取的测试：csv 的引号和分隔符、列名、zip 压缩包、xlsx 的共享字符串、内联文字、空单元格、
//! 日期和百分比、隐藏的工作表，以及损坏的文件。

use super::xlsx::{NumberFormat, classify, date_time, general};
use super::*;

#[test]
fn number_formats_follow_the_format_code() {
    let date = |date, time, seconds| NumberFormat::Date {
        date,
        time,
        seconds,
    };
    assert_eq!(classify("yyyy/mm/dd"), date(true, false, false));
    assert_eq!(classify("h:mm:ss"), date(false, true, true));
    assert_eq!(classify("yyyy-mm-dd hh:mm"), date(true, true, false));
    assert_eq!(classify("0.0%"), NumberFormat::Percent(1));
    // 小数位数取自文件：位数极大的格式代码按上限处理，能正常写出。
    let wide = classify(&format!("0.{}%", "0".repeat(100_000)));
    assert_eq!(wide, NumberFormat::Percent(30));
    assert!(super::xlsx::format_number(0.5, wide, false).starts_with("50.000"));
    assert_eq!(classify("#,##0.00"), NumberFormat::General);
    // 引号中的文字、方括号中的颜色和币种不算。
    assert_eq!(classify("0 \"days\""), NumberFormat::General);
    assert_eq!(classify("[Red][$¥-804]#,##0"), NumberFormat::General);

    assert_eq!(general(0.1 + 0.2), "0.3");
    assert_eq!(general(42.0), "42");
    assert_eq!(general(-1.5), "-1.5");
    assert_eq!(general(1e20), "100000000000000000000");

    // 1900 年起算：1 是 1900-01-01，61 是 1900-03-01；1904 年起算：0 是 1904-01-01。
    let day = |serial, date1904| date_time(serial, date1904, true, false, false).unwrap();
    assert_eq!(day(1.0, false), "1900-01-01");
    assert_eq!(day(61.0, false), "1900-03-01");
    assert_eq!(day(45658.0, false), "2025-01-01");
    assert_eq!(day(0.0, true), "1904-01-01");
    assert_eq!(
        date_time(0.75, false, false, true, true).as_deref(),
        Some("18:00:00")
    );
    assert_eq!(date_time(-1.0, false, true, false, false), None);
}

#[test]
fn delimited_text_handles_quotes_and_delimiters() {
    let sheet = read_delimited(
        "\u{feff}名称,备注\r\n\"a,b\",\"第一行\n第二行\"\n\"说\"\"好\"\"\",\n\n",
        false,
    );
    assert_eq!(sheet.row_count(), 3);
    assert_eq!(sheet.row(0).collect::<Vec<_>>(), ["名称", "备注"]);
    assert_eq!(sheet.row(1).collect::<Vec<_>>(), ["a,b", "第一行\n第二行"]);
    // 行末的空单元格和文件末尾的空行不计入。
    assert_eq!(sheet.row(2).collect::<Vec<_>>(), ["说\"好\""]);
    assert_eq!(sheet.columns, 2);

    // 按第一行判断分隔符，逗号是小数点时用分号；扩展名为 tsv 时总是用制表符。
    let semicolons = read_delimited("a;b;c\n1,5;2;3", false);
    assert_eq!(semicolons.row(1).collect::<Vec<_>>(), ["1,5", "2", "3"]);
    let tabs = read_delimited("a,b\tc", true);
    assert_eq!(tabs.row(0).collect::<Vec<_>>(), ["a,b", "c"]);
    assert_eq!(read_delimited("", false).row_count(), 0);
}

/// 只在最后一列有内容的行：空单元格的数量有上限，超出后不再读，工作表记为没有读完；有内容的
/// 单元格再多也完整读取。
#[test]
fn rows_with_one_distant_cell_are_read_up_to_the_padding_limit() {
    let sheet = |rows: usize, cell: &str| {
        let row = format!("<row>{cell}</row>");
        let xml = format!(
            "<worksheet><sheetData>{}</sheetData></worksheet>",
            row.repeat(rows)
        );
        let context = xlsx::Context::default();
        xlsx::worksheet(&xml, String::new(), &context).unwrap()
    };
    // 每行 16383 个空单元格：一千多行就超过上限。
    let sparse = sheet(2000, "<c r=\"XFD1\"><v>1</v></c>");
    assert!(sparse.truncated);
    assert!(sparse.row_count() < 1100, "{}", sparse.row_count());
    // 每行 20 个有内容的单元格，一共 100 万个：不受空单元格的上限影响。
    let cells = "<c><v>1</v></c>".repeat(20);
    let dense = sheet(50_000, &cells);
    assert!(!dense.truncated);
    assert_eq!((dense.row_count(), dense.columns), (50_000, 20));
}

/// 包里各个文件各自不大，逐个读下去累计解压量超过上限时不再解压，并记下被拒绝过；上限按
/// 包的大小成比例，不低于单个文件允许的量。
#[test]
fn an_archive_stops_inflating_past_its_budget() {
    let part = vec![b'a'; 64 << 10];
    let files: Vec<(&str, &[u8])> = vec![("a", &part), ("b", &part), ("c", &part)];
    let bytes = crate::zip::build(&files, true);
    // 三个文件各 64 KiB，压缩后整个包不到 1 KiB：比例远超正常文档。
    assert!(bytes.len() < 1024, "{}", bytes.len());

    // 默认的上限不低于 1 GiB：小的包仍能全部读出。
    let roomy = crate::zip::Archive::open(&bytes).unwrap();
    for name in ["a", "b", "c"] {
        assert_eq!(roomy.read(name).unwrap().unwrap().len(), part.len());
    }
    assert!(!roomy.exceeded());

    // 上限 150 KiB：前两个读得出，第三个被拒绝；没有的文件不算被拒绝。
    let tight = crate::zip::Archive::open(&bytes)
        .unwrap()
        .with_budget(150 << 10);
    assert!(tight.read("a").unwrap().is_ok() && tight.read("b").unwrap().is_ok());
    assert!(tight.read("missing").is_none() && !tight.exceeded());
    assert_eq!(tight.read("c").unwrap(), Err(crate::zip::Error::TooLarge));
    assert!(tight.exceeded());
}
