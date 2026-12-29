//! `markdown` 解析的测试：块与行内样式、表格与行内文字、HTML、脚注、数学与 mermaid 代码块。

use super::*;

fn paragraph(block: &Block) -> &Inline {
    match block {
        Block::Paragraph(inline) => inline,
        other => panic!("不是段落：{other:?}"),
    }
}

/// 各样式段的文字和样式标志。
fn spans(inline: &Inline) -> Vec<(&str, u16)> {
    inline
        .runs()
        .map(|(range, style)| (&inline.text[range], style.flags))
        .collect()
}

#[test]
fn cjk_emphasis_keeps_original_text_and_byte_offsets() {
    let text = "𠀀**«&amp;引号»**后";
    let doc = parse(text);
    let inline = paragraph(&doc.blocks[0]);
    assert_eq!(
        spans(inline),
        [("𠀀", 0), ("«&引号»", Style::STRONG), ("后", 0)]
    );
    for (at, c) in inline.text.char_indices() {
        let source = inline.char_source_of(at).unwrap() + doc.ranges[0].start;
        assert_eq!(source, text.find(c).unwrap(), "{c}");
        assert!(text[source..].starts_with(c), "{c}");
    }
}

#[test]
fn empty_table_cells_know_where_they_are() {
    // 引用中的表格：位置相对顶层块（引用）的起点。
    let text = "前\n\n> | a |  |\n> |---|---|\n> |  | b |\n";
    let doc = parse(text);
    let Block::Quote(_, blocks) = &doc.blocks[1] else {
        panic!("{:?}", doc.blocks[1]);
    };
    let Block::Table(_, rows, _) = &blocks[0] else {
        panic!("{:?}", blocks[0]);
    };
    let start = doc.ranges[1].start;
    // 空单元格位于左侧 `|` 之后一个空格处（规则同 `cells::cells`）。
    let at = |cell: &Inline| &text[start + cell.source - 2..start + cell.source];
    assert_eq!(at(&rows[0][1]), "| ");
    assert_eq!(at(&rows[1][0]), "| ");
    assert_eq!(text[start + rows[1][1].source..].chars().next(), Some('b'));
}

/// 表格里行内公式中的 `|` 不分隔单元格，Tab 跳过公式到下一格；与 GFM 相同，`\|` 仍是转义的
/// `|`。代码块中的示例、表格以外的公式不受影响。
#[test]
fn pipes_in_table_formulas_stay_in_the_cell() {
    let text = "| $|x|$ | Note |\n|---|---|\n| $2^{|W|}$ | end |\n| $\\|v\\|$ | x |\n";
    let doc = parse(text);
    let Block::Table(_, rows, _) = &doc.blocks[0] else {
        panic!("expected a table");
    };
    let expected = [("|x|", "Note"), ("2^{|W|}", "end"), ("|v|", "x")];
    assert_eq!(rows.len(), expected.len());
    for (row, (formula, neighbor)) in rows.iter().zip(expected) {
        assert_eq!(row.len(), 2);
        assert_eq!(row[0].text, formula);
        assert_ne!(row[0].runs[0].style.flags & Style::MATH, 0);
        assert_eq!(row[1].text, neighbor);
    }
    let target = cells::step(text, text.find('W').unwrap(), cells::Step::Next).unwrap();
    assert_eq!(&text[target.select], "end");

    let text = "```\n| $|x|$ |\n```\n\n$|y|$\n\n| h | note |\n|---|---|\n| $|z|$ | end |\n";
    let (masked, _) = table_math::mask(text);
    assert_eq!(masked.unwrap(), text.replace("|z|", ":z:"));
    assert!(table_math::formulas(r"| `$|x|$` | \$ | unmatched $ |").is_empty());
}

/// 回归：不同单元格中的 `$` 不应跨列配对并吞掉列分隔符 `|`。后紧跟数字的闭合 `$`（货币写法，
/// 如 `+$20`、`$10~$20`）在表格和正文中都不应误判为行内公式。
#[test]
fn currency_and_cross_cell_dollars_do_not_merge_cells_or_form_math() {
    // 货币 `$` 跨列：相邻两格分别含 `$80` 与 `+$20` 时不应合并，格内代码保持完整。
    let text = "| Item | Base | Discount | Note |\n\
                | :--- | :---: | :---: | :--- |\n\
                | A | $100 | $80 | use `opt` (+$20) |\n";
    let doc = parse(text);
    let Block::Table(_, rows, _) = &doc.blocks[0] else {
        panic!("expected a table");
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].len(), 4);
    assert_eq!(rows[1][1].text, "$100");
    assert_eq!(rows[1][2].text, "$80");
    assert_eq!(rows[1][3].text, "use opt (+$20)");
    assert!(
        rows[1]
            .iter()
            .flat_map(|cell| &cell.runs)
            .all(|run| run.style.flags & Style::MATH == 0)
    );
    assert!(
        rows[1][3]
            .runs
            .iter()
            .any(|run| run.style.flags & Style::CODE != 0)
    );
    let next = cells::step(text, text.find("80").unwrap(), cells::Step::Next).unwrap();
    assert_eq!(&text[next.select], "use `opt` (+$20)");

    // 非数字结尾的 `$` 跨列：受表格列数约束，同样不吞掉列分隔符，Tab 正常切到下一格。
    let cross = "| A | B |\n| --- | --- |\n| $10 | 20$ |\n";
    let doc = parse(cross);
    let Block::Table(_, rows, _) = &doc.blocks[0] else {
        panic!("expected a table");
    };
    assert_eq!(rows[1].len(), 2);
    assert_eq!(rows[1][0].text, "$10");
    assert_eq!(rows[1][1].text, "20$");
    assert!(
        rows[1]
            .iter()
            .flat_map(|cell| &cell.runs)
            .all(|run| run.style.flags & Style::MATH == 0)
    );
    let next = cells::step(cross, cross.find("10").unwrap(), cells::Step::Next).unwrap();
    assert_eq!(&cross[next.select], "20$");

    // 单元格少于表头的行：公式中的 `|` 仍不分隔单元格，Tab 在公式之后补齐缺少的一格。
    let short = "| A | B |\n| --- | --- |\n| $|x|$ |\n";
    let doc = parse(short);
    let Block::Table(_, rows, _) = &doc.blocks[0] else {
        panic!("expected a table");
    };
    assert_eq!(rows[1][0].text, "|x|");
    assert_ne!(rows[1][0].runs[0].style.flags & Style::MATH, 0);
    let next = cells::step(short, short.find('x').unwrap(), cells::Step::Next).unwrap();
    assert_eq!(next.insert, Some((short.len() - 1, "  |".to_owned())));

    // 同一段落里的货币写法不形成公式，且不干扰同行内代码和真正的行内公式。
    let prose = "Range $10~$20, code `foo +$20`, math $x + 1$, and +$20$.\n";
    let doc = parse(prose);
    let p = paragraph(&doc.blocks[0]);
    assert_eq!(p.text, "Range $10~$20, code foo +$20, math x + 1, and +20.");
    let spans = |flag: u16| -> Vec<&str> {
        let mut start = 0;
        let mut out = Vec::new();
        for run in &p.runs {
            if run.style.flags & flag != 0 {
                out.push(&p.text[start..run.end]);
            }
            start = run.end;
        }
        out
    };
    assert_eq!(spans(Style::MATH), ["x + 1", "20"]);
    assert_eq!(spans(Style::CODE), ["foo +$20"]);
}

/// 回归：自动链接对每个候选都从头扫到这一段文字的末尾，去末尾的 `)` 时每去一个都重数括号，
/// `(www.(www.…` 和一长串 `)` 都是平方级，数十 KB 的一段文字能让预览长时间无响应。
#[test]
fn autolinking_long_runs_stays_linear() {
    let nested = format!("{}x.com\n", "(www.".repeat(20_000));
    let doc = parse(&nested);
    assert_eq!(paragraph(&doc.blocks[0]).links, ["http://www.x.com"]);
    let closes = format!("www.a.com{}\n", ")".repeat(50_000));
    let doc = parse(&closes);
    assert_eq!(paragraph(&doc.blocks[0]).links, ["http://www.a.com"]);
}

/// 第 `block` 个顶层块的行内文字 `inline` 中，`shown` 第一次出现处在原文中的字节偏移。
fn source_of(doc: &Markdown, block: usize, inline: &Inline, shown: &str) -> usize {
    let at = inline.text.find(shown).expect("文字中没有");
    doc.ranges[block].start + inline.source_of(at).expect("没有对照")
}

#[test]
fn inline_text_maps_back_to_the_source() {
    let cases = [
        // 跳过样式标记、链接地址和转义；中文之间的软换行不生成空格，其后的文字仍能对应到原文。
        ("# 标题\n\n第一段 **粗体** 文字", 1, "文字"),
        ("第一段\n第二行", 0, "第二行"),
        ("> 引用\n> 第二行", 0, "第二行"),
        ("[链接](https://example.com/a) 之后", 0, "之后"),
        ("a\\*b* 星号之后", 0, "星号之后"),
        ("前 :tada: 后", 0, "后"),
        ("`code` 与 $x^2$ 之后", 0, "之后"),
        ("前面\n\n- 一\n- 二\n  续行", 1, "续行"),
    ];
    for (text, block, shown) in cases {
        let doc = parse(text);
        let inline = match &doc.blocks[block] {
            Block::Paragraph(inline) | Block::Heading(_, inline) => inline,
            Block::Quote(_, blocks) => paragraph(&blocks[0]),
            Block::List(_, items) => paragraph(items.last().unwrap().blocks.last().unwrap()),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            source_of(&doc, block, inline, shown),
            text.find(shown).unwrap(),
            "{text}"
        );
    }
}

#[test]
fn code_lines_map_back_to_the_source() {
    let text = "段落\n\n> ```rust\n> let a = 1;\n> let b = 2;\n> ```\n";
    let doc = parse(text);
    let Block::Quote(_, blocks) = &doc.blocks[1] else {
        panic!("{:?}", doc.blocks);
    };
    let Block::Code {
        text: code, map, ..
    } = &blocks[0]
    else {
        panic!("{blocks:?}");
    };
    let at = code.find("let b").unwrap();
    let source = doc.ranges[1].start + map.source(at).unwrap();
    assert_eq!(source, text.find("let b").unwrap());
}

#[test]
fn deep_containers_are_flattened() {
    fn depth(blocks: &[Block]) -> usize {
        let inner = |b: &Block| match b {
            Block::Quote(_, blocks)
            | Block::Footnote(_, blocks)
            | Block::Details { blocks, .. } => 1 + depth(blocks),
            Block::List(_, items) => 1 + items.iter().map(|i| depth(&i.blocks)).max().unwrap_or(0),
            _ => 0,
        };
        blocks.iter().map(inner).max().unwrap_or(0)
    }
    // 回归：两万层 `>`、数百层缩进的列表、两万层 HTML 的 `<blockquote>`，在收缩容量、
    // 调整原文位置、比较和释放时使后台线程（2 MB）栈溢出。超过上限的部分不再嵌套，文字仍然保留。
    let lists: String = (0..300)
        .map(|i| format!("{}- x{i}\n", "  ".repeat(i)))
        .collect();
    for text in [
        format!("{} deep\n", ">".repeat(20_000)),
        lists,
        format!("{}\n\ndeep\n", "<blockquote>".repeat(20_000)),
    ] {
        let (depth, same) = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || {
                let doc = parse(&text);
                (depth(&doc.blocks), doc.blocks.clone() == doc.blocks)
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(depth <= MAX_NESTING && same, "{depth}");
    }
    let doc = parse(&format!("{} deep\n", ">".repeat(200)));
    let mut blocks = &doc.blocks;
    while let [Block::Quote(_, inner)] = blocks.as_slice() {
        blocks = inner;
    }
    assert_eq!(paragraph(&blocks[0]).text, "deep");
}

#[test]
fn inline_html_colors_support_font_span_nesting_and_do_not_leak() {
    let doc = parse(
        "<font color=\"red\">R<span style=\"color: #00ff00; background-color: rgba(0,0,255,0.5)\">G</span>R</font>\n\n\
         <font color=\"123456\">unclosed\n\n\
         plain",
    );
    let p0 = paragraph(&doc.blocks[0]);
    assert_eq!(p0.text, "RGR");
    let color_of = |p: &Inline, idx: u16| idx.checked_sub(1).map(|i| p.colors[i as usize]);
    let runs: Vec<_> = p0
        .runs()
        .map(|(r, s)| {
            (
                &p0.text[r],
                color_of(p0, s.color),
                color_of(p0, s.background),
            )
        })
        .collect();
    assert_eq!(
        runs,
        vec![
            ("R", Some([255, 0, 0, 255]), None),
            ("G", Some([0, 255, 0, 255]), Some([0, 0, 255, 128])),
            ("R", Some([255, 0, 0, 255]), None),
        ]
    );
    // 未闭合的 `<font>` 不得泄漏到下一段落。
    let p1 = paragraph(&doc.blocks[1]);
    assert_eq!(
        color_of(p1, p1.runs[0].style.color),
        Some([0x12, 0x34, 0x56, 255])
    );
    let p2 = paragraph(&doc.blocks[2]);
    assert!(p2.colors.is_empty());
    assert_eq!(p2.runs[0].style.color, 0);
}

#[test]
fn html_table_cells_keep_mermaid_blocks_and_code_runs() {
    let doc = parse(
        "<table><tr><th><h3>Head\n\n```mermaid\ngraph LR\n  A --> B\n```\n\nAfter\n\n</th><td><code> </code></td><td>Plain</td></tr></table>",
    );
    assert_eq!(doc.blocks.len(), 2, "{:?}", doc.blocks);
    assert!(matches!(&doc.blocks[0], Block::Code { lang, .. } if lang == "mermaid"));
    let Block::Table(_, rows, head) = &doc.blocks[1] else {
        panic!("{:?}", doc.blocks[1]);
    };
    assert!(head);
    assert_eq!(rows[0][0].text, "Head \nAfter");
    assert_eq!(rows[0][0].ids, vec!["head"]);
    assert_eq!(rows[0][1].text, " ");
    assert!(rows[0][1].runs.iter().any(|r| r.style.has(Style::CODE)));
    assert_eq!(rows[0][2].text, "Plain");
    assert!(rows[0][2].runs.iter().all(|r| !r.style.has(Style::STRONG)));
    assert!(
        doc.leaves
            .windows(2)
            .all(|w| w[0].range.end <= w[1].range.start)
    );
}
