//! `poppler` 的测试：解析 `pdfinfo` 的输出和 `pdftoppm` 的位图，不运行 poppler-utils。

use super::*;

/// 位图居中放进白色底；舍入多出的边裁掉；文件头的注释被跳过；头不合格或超出请求的大小时不读。
#[test]
fn a_ppm_is_placed_on_white_and_checked_against_the_request() {
    let ppm = |header: &str, body: &[u8]| [header.as_bytes(), body].concat();
    let rgba = |pixels: &Pixels, x: usize, y: usize| {
        let at = (y * pixels.width as usize + x) * 4;
        pixels.rgba[at..at + 4].to_vec()
    };
    let small = ppm("P6\n# comment\n2 1\n255\n", &[1, 2, 3, 4, 5, 6]);
    let pixels = read_ppm(&mut small.as_slice(), 4, 3).unwrap();
    assert_eq!(rgba(&pixels, 1, 1), [1, 2, 3, 255]);
    assert_eq!(rgba(&pixels, 2, 1), [4, 5, 6, 255]);
    assert_eq!(rgba(&pixels, 0, 0), [255; 4]);

    let wide = ppm("P6\n5 1\n255\n", &[9; 15]);
    let pixels = read_ppm(&mut wide.as_slice(), 4, 1).unwrap();
    assert_eq!(rgba(&pixels, 3, 0), [9, 9, 9, 255]);

    for (name, bad) in [
        ("larger than requested", ppm("P6\n7 1\n255\n", &[0; 21])),
        ("not P6", ppm("P5\n1 1\n255\n", &[0; 3])),
        ("not 8 bits", ppm("P6\n1 1\n65535\n", &[0; 3])),
        ("truncated", ppm("P6\n2 1\n255\n", &[0; 3])),
    ] {
        assert!(read_ppm(&mut bad.as_slice(), 4, 3).is_none(), "{name}");
    }
}
