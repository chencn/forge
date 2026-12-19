//! Forge 风格的项目头像（1:1 移植 `D:\app\code\forge\src\lib\projectAvatar.ts` 与
//! `ProjectAvatar.tsx`）：按路径哈希挑一档双色渐变底，圆角为边长的 0.2，中央是等宽粗体的两字
//! 首字母。

use super::*;

/// 头像渐变色档（共 9 档，与顶栏晕染同序号），与 Forge
/// `PROJECT_AVATAR_GRADIENTS` 逐项、同顺序一致：每项是 `[start, end]`。
/// Forge 的 CSS 是 `linear-gradient(to top right, end, start)`：左下是 end，右上是 start。
const AVATAR_GRADIENTS: [(u32, u32); 9] = [
    (0xE08855, 0xE9806F),
    (0xB08B14, 0xBB7F19),
    (0xA1A359, 0x87AA59),
    (0x3B92B8, 0x6183EC),
    (0x3574F0, 0x7A64F0),
    (0xC84D8F, 0xA956CF),
    (0x955AE0, 0xA84DE0),
    (0x24A394, 0x279CCD),
    (0x5FAD65, 0x3D968B),
];

/// 返回某路径头像的 `(end, start)` 颜色，与 Forge `getProjectAvatarBackground` 一致。
pub(in crate::view) fn gradient_colors(path: &str) -> (Color, Color) {
    let index = super::project_gradient_index(path);
    let (start, end) = AVATAR_GRADIENTS[index.min(AVATAR_GRADIENTS.len() - 1)];
    (Color::hex(end), Color::hex(start))
}

/// 绘制一个项目头像：渐变圆角方块 + 居中的两字首字母。
pub(in crate::view) fn draw_avatar(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    name: &str,
    path: &str,
    clip: Rect,
) {
    let (end, start) = gradient_colors(path);
    // Forge `linear-gradient(to top right, end, start)`：45° 从左上角量向右上，
    // 左下（t=0）是 end，右上（t=1）是 start。
    let stops = [
        ColorStop::new(end, 0.0),
        ColorStop::new(start, 1.0),
    ];
    frame.fill_gradient(
        rect,
        (rect.w * 0.2).round(),
        GradientShape::Linear(45.0),
        &stops,
        clip,
    );
    let initials = initials(name);
    if initials.is_empty() {
        return;
    }
    // Forge：`font-size: max(8, floor(13 * size / 20))`，等宽字体、白色。
    let size = ((13.0 * rect.w) / 20.0).floor().max(8.0);
    // Forge `.project-avatar`：`font-family: var(--font-mono); font-weight: 600`。
    let font = Font::mono(size).weight(cpui_render::FontWeight::SEMIBOLD);
    let w = frame.measure(font, &initials);
    let cap = app.metrics.ui.cap_height * size / app.fonts.ui;
    let x = (rect.x + (rect.w - w) / 2.0).round();
    let baseline = (rect.y + rect.h / 2.0 + cap / 2.0).round();
    frame.text(font, (x, baseline), &initials, Color::hex(0xFFFFFF), clip);
}

/// 项目头像的两字首字母，逐条移植 Forge `getProjectAvatarInitials`：
/// 先按驼峰取前两个大写起头的字母；否则依次用空格、逗号、连字符、下划线、点、反引号/引号
/// 分词，取首尾两词的首个字母；都没有时退回驼峰结果。
pub(in crate::view) fn initials(name: &str) -> String {
    let camel = camel_case_initials(name);
    if camel.chars().count() == 2 {
        return camel;
    }
    let text = name.trim();
    for delimiters in [" ", ",", "-", "_", ".", "`'\""] {
        let words: Vec<Vec<char>> = text
            .split(|c| delimiters.contains(c))
            .map(|word| word.chars().filter(|c| c.is_alphanumeric()).collect())
            .filter(|word: &Vec<char>| !word.is_empty())
            .collect();
        if words.len() >= 2 {
            let mut out = String::new();
            out.extend(words[0][0].to_uppercase());
            out.extend(words[words.len() - 1][0].to_uppercase());
            return out;
        }
    }
    camel
}

/// 从驼峰名里取前两个大写起头的字母；凑不齐两个返回空或单字。
fn camel_case_initials(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let Some(start) = chars.iter().position(|c| c.is_alphabetic()) else {
        return String::new();
    };
    let mut out = String::new();
    for (index, &character) in chars.iter().enumerate().skip(start) {
        if !character.is_alphanumeric() {
            break;
        }
        if index == start || character.is_uppercase() {
            out.extend(character.to_uppercase());
        }
        if out.chars().count() == 2 {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_match_forge_rules() {
        assert_eq!(initials("forge-native"), "FN");
        assert_eq!(initials("winc"), "W");
        assert_eq!(initials("myProject"), "MP");
        assert_eq!(initials("Winc App"), "WA");
        assert_eq!(initials("a_b_c"), "AC");
        assert_eq!(initials("nzygyt-vue-plus"), "NP");
        assert_eq!(initials("  "), "");
    }

    #[test]
    fn gradient_colors_match_forge_algorithm() {
        // FNV-1a 64：D:\app\code\nzygyt-vue-plus -> 第 7 档[start #955ae0, end #a84de0]。
        let (end, start) = gradient_colors(r"D:\app\code\nzygyt-vue-plus");
        assert_eq!(end, Color::hex(0xA84DE0));
        assert_eq!(start, Color::hex(0x955AE0));
        // D:\app\code\gyt-h5 -> 第 9 档[start #5fad65, end #3d968b]。
        let (end, start) = gradient_colors(r"D:\app\code\gyt-h5");
        assert_eq!(end, Color::hex(0x3D968B));
        assert_eq!(start, Color::hex(0x5FAD65));
    }
}