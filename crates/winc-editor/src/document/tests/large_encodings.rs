//! 跨越大文件界限时的字符编码，以及文件变化后的重新读取。

use super::*;

fn large_sample(encoding: Encoding, line: &str) -> Vec<u8> {
    let bom = encoding.encode("").unwrap();
    let bytes = encoding.encode(line).unwrap();
    let row = &bytes[bom.len()..];
    let rows = LARGE_FILE as usize / row.len() + 1;
    [bom, row.repeat(rows)].concat()
}

#[test]
fn stateful_encoding_keeps_its_shift_state_across_output_chunks() {
    let dir = scratch("large-iso-2022-jp");
    let path = dir.join("jp.txt");
    let jp = Encoding::Legacy(encoding_rs::ISO_2022_JP);
    let japanese = "日本語".repeat(40_000);
    let mut bytes = jp.encode(&japanese).unwrap();
    bytes.push(b'\n');
    bytes.extend(b"ASCII\n".repeat(LARGE_FILE as usize / 6));
    fs::write(&path, &bytes).unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    doc.reopen_with_encoding(jp).unwrap();
    assert_eq!(doc.text().line_content(0).slice(), japanese.as_str());
    doc.save().unwrap();
    assert!(fs::read(&path).unwrap() == bytes);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn explicit_encoding_survives_growth_damage_and_replacement() {
    let dir = scratch("large-explicit");
    let path = dir.join("manual.txt");
    let big5 = Encoding::Legacy(encoding_rs::BIG5);
    let mut bytes = big5.encode("繁體中文\n").unwrap();
    fs::write(&path, &bytes).unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    doc.reopen_with_encoding(big5).unwrap();
    bytes.resize(LARGE_FILE as usize, b' ');
    bytes.extend_from_slice(b"\n");
    fs::write(&path, &bytes).unwrap();
    doc.sync_with_disk().unwrap();
    assert!(doc.is_large());
    assert_eq!((doc.encoding, doc.chosen_encoding()), (big5, Some(big5)));
    bytes.push(0xff);
    fs::write(&path, bytes).unwrap();
    doc.sync_with_disk().unwrap();
    assert!(doc.readonly && doc.chosen_encoding() == Some(big5));
    fs::write(&path, "ASCII").unwrap();
    doc.sync_with_disk().unwrap();
    assert_eq!((doc.encoding, doc.chosen_encoding()), (big5, Some(big5)));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_detected_encoding_is_kept_when_the_file_grows_past_the_large_limit() {
    let dir = scratch("large-redetect");
    let path = dir.join("auto.txt");
    let original = "Ceci est un texte français avec des accents : é, è, à, ç.\n";
    let latin = Encoding::Legacy(encoding_rs::WINDOWS_1252);
    let mut bytes = latin.encode(original).unwrap();
    fs::write(&path, &bytes).unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    assert_eq!(doc.encoding, latin);
    // 后续的字节强烈偏向 Shift JIS，重读时仍按上次识别出的 Windows-1252 读，与普通文件相同。
    let jp = Encoding::Legacy(encoding_rs::SHIFT_JIS);
    let row = "これは日本語の文章です。エンコーディングを推測します。\n";
    bytes.extend_from_slice(&large_sample(jp, row));
    fs::write(&path, &bytes).unwrap();
    doc.sync_with_disk().unwrap();
    assert!(doc.is_large());
    assert_eq!((doc.encoding, doc.chosen_encoding()), (latin, None));
    assert_eq!(doc.text().line_content(0).slice(), original.trim_end());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn large_gb18030_opens_edits_and_saves_in_its_original_encoding() {
    let dir = scratch("large-gb18030");
    let path = dir.join("alltable.tab");
    let header = "<!Entity=sldscal type=模型表文件>\r\n";
    let row = "标识\t中文名称\t最高电压类型\t区域编号\t😀\r\n";
    let gb = Encoding::Legacy(encoding_rs::GB18030);
    let mut bytes = gb.encode(header).unwrap();
    let encoded_row = gb.encode(row).unwrap();
    let rows = (LARGE_FILE as usize - bytes.len()) / encoded_row.len();
    bytes.extend(encoded_row.repeat(rows));
    let last_row = bytes.len() - encoded_row.len();
    bytes.resize(LARGE_FILE as usize, b' ');
    fs::write(&path, &bytes).unwrap();
    let small = Document::open(DocumentId(1), path.clone()).unwrap();
    assert!(!small.is_large());
    assert_eq!(small.encoding, gb);
    assert_eq!(small.text().line_content(rows).slice(), row.trim_end());
    drop(small);
    bytes.push(b'!');
    fs::write(&path, &bytes).unwrap();

    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    assert!(doc.is_large());
    assert_eq!(doc.encoding, gb);
    assert_eq!(doc.text().line_content(0).slice(), header.trim_end());
    assert_eq!(doc.text().line_content(rows).slice(), row.trim_end());
    doc.selection = Selection::point(doc.text().line_start(rows));
    doc.execute(Command::Insert("改😀".into()), 10, 4);
    let job = doc.begin_save().unwrap().unwrap();
    doc.finish_save(job.run()).unwrap();
    bytes.splice(last_row..last_row, gb.encode("改😀").unwrap());
    assert!(fs::read(&path).unwrap() == bytes);
    assert_eq!(
        doc.text().line_content(rows).slice(),
        format!("改😀{}", row.trim_end()).as_str()
    );
    // 手动重开时，选 UTF-8 会显示坏字节；改回 GB18030 后恢复中文。
    doc.reopen_with_encoding(Encoding::Utf8).unwrap();
    assert_eq!(doc.encoding, Encoding::Lossy);
    doc.reopen_with_encoding(gb).unwrap();
    assert_eq!(
        doc.text().line_content(rows).slice(),
        format!("改😀{}", row.trim_end()).as_str()
    );

    // 末尾只写了四字节字符的一半。自动识别与手选编码都不能把损坏的文件作为可写文本。
    bytes.extend_from_slice(&[0x94, 0x39]);
    fs::write(&path, &bytes).unwrap();
    let mut damaged = Document::open(DocumentId(2), path.clone()).unwrap();
    assert_eq!(damaged.encoding, Encoding::Lossy);
    damaged.reopen_with_encoding(gb).unwrap();
    assert!(damaged.readonly && damaged.save().is_err());
    assert_eq!(damaged.text().line_content(0).slice(), header.trim_end());
    assert!(
        damaged
            .text()
            .line_content(rows + 1)
            .slice()
            .to_string()
            .ends_with("!�")
    );
    assert!(fs::read(&path).unwrap() == bytes);
    // 转码副本仍然完整，但用户改写了原文件，不能把编辑器的旧内容覆盖回去。
    fs::write(&path, b"external").unwrap();
    assert!(doc.save().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"external");
    fs::remove_dir_all(&dir).unwrap();
}
