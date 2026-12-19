//! SVG 解析与绘制的测试：属性值、形状、裁剪与蒙版、滤镜、图案、文字排版、资源上限。

use super::*;

/// 按 `w` × `h` 绘制，取坐标 (x, y) 处的像素。
fn pixel(svg: &str, w: u32, h: u32, x: u32, y: u32) -> [u8; 4] {
    let drawing = Drawing::parse(svg, None, Some(Arc::new(BoxGlyphs))).unwrap();
    let pixels = drawing.render(w, h);
    let i = ((y * w + x) * 4) as usize;
    pixels.rgba[i..i + 4].try_into().unwrap()
}

#[test]
fn extreme_filters_finish_quickly() {
    // 标准差比图还大时按图的尺寸封顶，否则 1e9 的标准差要遍历数十亿格。
    // 系数会算成 NaN，而 `clamp` 的上界是 NaN 时会 panic。
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
            <defs><filter id="f"><feGaussianBlur stdDeviation="1e9"/></filter></defs>
            <rect width="8" height="8" fill="red" filter="url(#f)"/>
        </svg>"##;
    let start = std::time::Instant::now();
    let center = pixel(svg, 8, 8, 4, 4);
    assert!(center[0] > 200 && center[3] > 0, "{center:?}");
    assert!(start.elapsed().as_secs() < 5, "模糊画得太慢");

    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
            <defs><filter id="f"><feComposite in="SourceGraphic" in2="SourceGraphic" operator="arithmetic" k1="NaN"/></filter></defs>
            <rect width="8" height="8" fill="red" filter="url(#f)"/>
        </svg>"##;
    let _ = pixel(svg, 8, 8, 4, 4);
}

#[test]
fn deep_nesting_is_rejected_before_parsing() {
    // 几千层 `<g>` 会让 XML 解析把后台线程（2 MB 栈）的栈用完，整个程序退出。
    let deep = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg">{}{}</svg>"#,
        "<g>".repeat(5000),
        "</g>".repeat(5000)
    );
    let parsed = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || Drawing::parse(&deep, None, None).map(|_| ()))
        .unwrap()
        .join()
        .unwrap();
    assert!(parsed.unwrap_err().contains("嵌套"));
}

#[test]
fn doctype_entities_cannot_nest_deeply_or_blow_up() {
    let parse = |svg: String| {
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || Drawing::parse(&svg, None, None).map(|_| ()))
            .unwrap()
            .join()
            .unwrap()
    };
    // 回归：实体中带标签，嵌套层数在展开后相乘，使后台线程栈溢出。
    let mut entities = String::from("<!ENTITY e0 \"\">");
    for i in 1..=8 {
        let g = 1500;
        entities += &format!(
            "<!ENTITY e{i} \"{}&e{};{}\">",
            "<g>".repeat(g),
            i - 1,
            "</g>".repeat(g)
        );
    }
    let svg = |entities: &str, body: &str| {
        format!(
            r#"<!DOCTYPE svg [{entities}]><svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#
        )
    };
    assert!(parse(svg(&entities, "&e8;")).is_err());
    // 实体引用其他实体：每层放大 100 倍。
    let laughs = format!(
        "<!ENTITY a \"{}\"><!ENTITY b \"{}\"><!ENTITY c \"{}\">",
        "x".repeat(100),
        "&a;".repeat(100),
        "&b;".repeat(100)
    );
    assert!(parse(svg(&laughs, "<text>&c;</text>")).is_err());
    // 纯文本实体被引用多次：展开的总量受上限约束。
    let many = format!("<!ENTITY a \"{}\">", "x".repeat(10_000));
    assert_eq!(
        parse(svg(&many, &format!("<text>{}</text>", "&a;".repeat(1_000)))).unwrap_err(),
        winc_i18n::t!("preview-svg-entities-too-large")
    );
    assert!(parse(svg(&many, &format!("<text>{}</text>", "&a;".repeat(50)))).is_ok());
}

#[test]
fn use_bombs_and_self_references_stay_bounded() {
    // 每一层引用上一层十次，最内层是空的：展开后有 10 亿个元素，形状数却达不到上限。
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="red"/><defs><g id="l0"/>"#,
    );
    for i in 1..=9 {
        svg.push_str(&format!(r#"<g id="l{i}">"#));
        for _ in 0..10 {
            svg.push_str(&format!(r##"<use href="#l{}"/>"##, i - 1));
        }
        svg.push_str("</g>");
    }
    svg.push_str(r##"</defs><use href="#l9"/></svg>"##);
    let start = std::time::Instant::now();
    assert_eq!(pixel(&svg, 4, 4, 1, 1), [255, 0, 0, 255]);
    assert!(start.elapsed().as_secs() < 30, "展开得太久");

    // 引用自己所在的组：不绘制，也不会多出一个向右偏移的副本。
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4">
            <g id="a"><rect width="2" height="4"/><use href="#a" x="2"/></g></svg>"##;
    assert_eq!((alpha(svg, 4, 4, 1, 1), alpha(svg, 4, 4, 3, 1)), (255, 0));

    // 同一张图被多次引用：只解码一次，各处共用同一份像素。
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image id="i" width="2" height="2" href="data:image/png;base64,{png}"/><use href="#i" x="2"/></svg>"##
    );
    let drawing = Drawing::parse(&svg, None, None).unwrap();
    let images: Vec<&Arc<Pixels>> = drawing
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Image(image) => Some(&image.pixels),
            _ => None,
        })
        .collect();
    assert_eq!(images.len(), 2);
    assert!(Arc::ptr_eq(images[0], images[1]));
}

#[test]
fn malformed_numbers_and_colors_do_not_panic() {
    // 含非 ASCII 字符时按字节扫描可能停在字符中间：切分字符串、按字节切十六进制数字都不能
    // 落在非字符边界上。
    assert_eq!(numbers("0 0 24 24\u{a0}"), vec![0.0, 0.0, 24.0, 24.0]);
    assert_eq!(numbers("中 1"), vec![1.0]);
    assert_eq!(numbers("1，2"), vec![1.0, 2.0]);
    assert_eq!(color("#éa"), None);
    assert_eq!(color("#中文"), None);
    // `preserveAspectRatio` 的对齐方式按前 4 个字节分成横、竖两半，第 4 个字节可能落在字符
    // 中间（`é` 占第 3、4 个字节）：认不出时居中。
    for value in ["xMié", "中文字"] {
        assert_eq!(aspect(Some(value)).align, (0.5, 0.5), "{value}");
    }
    assert_eq!(aspect(Some("xMinYMié")).align, (0.0, 0.5));
    assert_eq!(aspect(Some("xMaxYMin slice")).align, (1.0, 0.0));
    // `e` 后面没有数字时不是指数：`1em` 读出 1，与 `length` 的规则相同。
    assert_eq!(numbers("1em 2"), vec![1.0, 2.0]);
    assert_eq!(numbers("3e,4"), vec![3.0, 4.0]);
}

/// 测试用的字形提供者：每个字符是一个宽 0.5 em（粗体 0.6 em）、从基线向上高 0.7 em 的方块。
///
/// 使排版测试不依赖系统字体。
struct BoxGlyphs;

impl Glyphs for BoxGlyphs {
    fn glyph(&self, _: &[String], weight: u16, _: bool, c: char) -> Option<Glyph> {
        let p = |x: f32, y: f32| zeno::Point::new(x, y);
        let w = if weight >= 600 { 0.6 } else { 0.5 };
        let outline = if c == ' ' {
            Vec::new()
        } else {
            vec![
                Command::MoveTo(p(0.0, -0.7)),
                Command::LineTo(p(w, -0.7)),
                Command::LineTo(p(w, 0.0)),
                Command::LineTo(p(0.0, 0.0)),
                Command::Close,
            ]
        };
        Some(Glyph {
            outline: outline.into(),
            advance: w,
        })
    }

    fn metrics(&self, _: &[String], _: u16, _: bool) -> FontMetrics {
        FontMetrics {
            ascent: 0.8,
            descent: 0.2,
            x_height: 0.5,
        }
    }
}

fn alpha(svg: &str, w: u32, h: u32, x: u32, y: u32) -> u8 {
    pixel(svg, w, h, x, y)[3]
}

#[test]
fn embedded_images_share_one_memory_budget() {
    // 画布 2560 × 2560 的 GIF：解码后约 26 MB。各张的帧位置不同，内容不同、不共用缓存；前 15 张
    // 合计不超过上限，之后的不再解码。
    let gif = |left: u16| {
        let mut bytes = Vec::new();
        let palette = [0, 0, 0, 255, 255, 255];
        let mut encoder = gif::Encoder::new(&mut bytes, 2560, 2560, &palette).unwrap();
        let mut frame = gif::Frame::default();
        (frame.left, frame.width, frame.height) = (left, 1, 1);
        frame.buffer = std::borrow::Cow::Owned(vec![1]);
        encoder.write_frame(&frame).unwrap();
        drop(encoder);
        bytes
    };
    let images: String = (0..20)
        .map(|i| {
            let data: String = gif(i).iter().map(|b| format!("%{b:02X}")).collect();
            format!(r#"<image href="data:image/gif,{data}" width="10" height="10"/>"#)
        })
        .collect();
    let svg =
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{images}</svg>"#);
    let drawing = Drawing::parse(&svg, None, None).unwrap();
    assert!(
        drawing.missing.iter().any(|m| m.contains("内嵌图片")),
        "{:?}",
        drawing.missing
    );
}
