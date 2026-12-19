//! `synctex` 的测试：解析、单位换算、源码到 PDF 和 PDF 到源码的对照，以及 gzip。

use super::*;

/// 两页、两个输入文件的样本；坐标按 `Unit:1` 写成 sp，65781.76 sp 是 1 bp。
const SAMPLE: &str = "SyncTeX Version:1
Input:1:./main.tex
Input:3:
Output:pdf
Magnification:1000
Unit:1
X Offset:0
Y Offset:0
Content:
{1
[1,10:0,0:100,100,0
h1,10:657818,1315635:10,10,0
x1,12:657818,2631270
Input:2:./chapters/intro.tex
k2,3:1315635,3946906
$2,3:1973453,3946906
]
}1
{2
[1,12:0,0:100,100,0
x2,8:657818,657818
}2
Postamble:
";

fn sample() -> Synctex {
    Synctex::parse(SAMPLE, Path::new("/p"))
}

#[test]
fn places_on_a_page_lead_back_to_the_source() {
    let s = sample();
    // 第 1 页纵 40 bp 附近是 main.tex 的第 12 行；更低处是 intro.tex 的第 3 行。
    assert_eq!(s.inverse(0, 10.0, 41.0), Some(("/p/main.tex".into(), 12)));
    assert_eq!(
        s.inverse(0, 28.0, 60.0),
        Some(("/p/chapters/intro.tex".into(), 3))
    );
    assert_eq!(
        s.inverse(1, 0.0, 0.0),
        Some(("/p/chapters/intro.tex".into(), 8))
    );
    assert_eq!(s.inverse(5, 0.0, 0.0), None);
}

fn gzip_pack(raw: &[u8], filename: Option<&[u8]>) -> Vec<u8> {
    let deflated = miniz_oxide::deflate::compress_to_vec(raw, 6);
    let mut gz = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
    if let Some(filename) = filename {
        gz[3] = 8;
        gz.extend_from_slice(filename);
        gz.push(0);
    }
    gz.extend_from_slice(&deflated);
    // 读取时不检查末尾的校验值和原始长度。
    gz.extend_from_slice(&[0; 8]);
    gz
}

#[test]
fn non_utf8_paths_in_synctex_are_decoded_and_normalized() {
    // TeX Live 在简体中文 Windows 上使用 GBK 写入包含 `/./` 的路径。
    let dir = Path::new("/p/桌面/综述文章/tex");
    let text = SAMPLE
        .replace("./main.tex", "/p/桌面/综述文章/tex/./main.tex")
        .replace(
            "./chapters/intro.tex",
            "/p/桌面/综述文章/tex/./chapters/第一章.tex",
        );
    let (gbk, _, errors) = encoding_rs::GBK.encode(&text);
    assert!(!errors);
    assert!(std::str::from_utf8(&gbk).is_err());

    // 通过工作目录识别编码，并规范化路径中的 `/./`。
    let s = Synctex::read(&gzip_pack(&gbk, None), dir, None).unwrap();
    let main = dir.join("main.tex");
    let chapter = dir.join("chapters/第一章.tex");
    assert_eq!(s.forward(&main, 12).map(|f| f.0), Some(0));
    assert_eq!(s.forward(&chapter, 8).map(|f| f.0), Some(1));
    assert_eq!(s.inverse(0, 10.0, 41.0), Some((normalize(&main), 12)));
    assert_eq!(s.inverse(0, 28.0, 60.0), Some((normalize(&chapter), 3)));

    let folder = "/p/桌面/論文/tex";
    let dir = Path::new(folder);
    let src = SAMPLE.replace("./main.tex", &format!("{folder}/./main.tex"));
    let (encoded, _, errors) = encoding_rs::BIG5.encode(&src);
    assert!(!errors);
    let parsed = Synctex::read(&encoded, dir, None).unwrap();
    assert_eq!(
        parsed.forward(&dir.join("main.tex"), 12).map(|f| f.0),
        Some(0)
    );
}
