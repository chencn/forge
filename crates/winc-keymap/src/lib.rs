//! 键位表：每个命令在三个系统上的快捷键。
//!
//! 当前的键位表由选用的方案（[`Preset`]）和用户改过的键（[`Custom`]）合成，见 [`install`]。
//! 按键处理、命令面板、右键菜单、欢迎页和设置中的「快捷键」页都从当前的键位表读取快捷键。
//!
//! 一个命令可以对应多个键，每个键在表中占一条 [`Binding`]。
//! 两段组合键（如 `⌘K ⌘S`）在按下第一段后返回 [`Lookup::Chord`]。

use winc_i18n::t;
use winit::keyboard::{Key, KeyLocation, ModifiersState, NamedKey, PhysicalKey};

mod action;
mod custom;
#[allow(clippy::disallowed_methods, reason = "只访问本机：其他编辑器的配置")]
pub mod import;
mod page;
mod presets;
mod spec;
mod table;
mod target;
#[cfg(test)]
mod tests;

pub use action::*;
pub use custom::*;
pub use page::*;
pub use presets::Preset;
pub use spec::*;
pub use table::*;
pub use target::*;

/// 操作系统，决定快捷键的默认键位和显示写法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    /// macOS。
    Mac,
    /// Windows。
    Windows,
    /// Linux 及其他类 Unix 系统。
    Linux,
}

impl Os {
    /// 当前编译目标对应的系统。
    pub const CURRENT: Os = if cfg!(target_os = "macos") {
        Os::Mac
    } else if cfg!(windows) {
        Os::Windows
    } else {
        Os::Linux
    };
}

/// 修饰键的位集合。
///
/// `META` 在 macOS 上是 ⌘，在其他系统上是 Win / Super 键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Mods(u8);

impl Mods {
    /// 没有修饰键。
    pub const NONE: Mods = Mods(0);
    /// Ctrl 键（macOS 上的 ⌃）。
    pub const CTRL: Mods = Mods(1);
    /// Shift 键。
    pub const SHIFT: Mods = Mods(2);
    /// Alt 键（macOS 上的 ⌥）。
    pub const ALT: Mods = Mods(4);
    /// macOS 上的 ⌘，其他系统上的 Win / Super 键。
    ///
    /// 置位为 `8`（`1 << 3`），与其余修饰键的位互不重叠。
    pub const META: Mods = Mods(8);

    /// 将 `winit` 的修饰键状态转换为 [`Mods`]。
    pub fn from_winit(m: ModifiersState) -> Mods {
        let mut mods = Mods::NONE;
        for (on, bit) in [
            (m.control_key(), Mods::CTRL),
            (m.shift_key(), Mods::SHIFT),
            (m.alt_key(), Mods::ALT),
            (m.super_key(), Mods::META),
        ] {
            if on {
                mods = mods | bit;
            }
        }
        mods
    }

    /// 是否包含 `other` 中的全部修饰键。
    pub fn has(self, other: Mods) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for Mods {
    type Output = Mods;
    fn bitor(self, other: Mods) -> Mods {
        Mods(self.0 | other.0)
    }
}

/// 不含修饰键的键。
///
/// 字面字母为小写，符号取不按 Shift 时的字符
/// （如 `=` 表示 Shift 加 `=`，而不是 `+`）。
///
/// 没有参数的变体对应同名的非字符键（回车、退格、方向键等）。
#[allow(missing_docs)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyCode {
    /// 字符键，字母为小写。
    Char(char),
    /// 小键盘上的键。
    Numpad(char),
    /// 功能键，参数为 1 到 12。
    F(u8),
    Enter,
    Backspace,
    Delete,
    Tab,
    Space,
    Escape,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Insert,
    /// 单按修饰键后松开，修饰键记在 [`Stroke::mods`] 中；连按两下构成组合键（如连按两下 Shift）。
    Tap,
    /// 鼠标中键。
    MouseMiddle,
    /// 鼠标侧面的后退键。
    MouseBack,
    /// 鼠标侧面的前进键。
    MouseForward,
}

impl KeyCode {
    /// 是否是鼠标的键（见 [`Stroke::from_mouse`]）。
    pub fn is_mouse(self) -> bool {
        matches!(
            self,
            KeyCode::MouseMiddle | KeyCode::MouseBack | KeyCode::MouseForward
        )
    }
}

fn is_shortcut_mods(m: ModifiersState) -> bool {
    let altgr = cfg!(windows) && m.control_key() && m.alt_key();
    (m.control_key() || m.alt_key() || m.super_key()) && !altgr
}

fn ctrl_alt_letter(physical: PhysicalKey, m: ModifiersState) -> Option<char> {
    (m.control_key() && m.alt_key())
        .then(|| us_char(physical))
        .flatten()
        .filter(char::is_ascii_alphabetic)
}

/// 输入法接管按键（`NamedKey::Process`）时按物理键位取快捷键字符：常规快捷键修饰键取任意美式键位字符，
/// Windows 的 `Ctrl+Alt` 与 [`base_of`] 一致只取字母键。
fn ime_shortcut_char(physical: PhysicalKey, m: ModifiersState) -> Option<char> {
    if is_shortcut_mods(m) {
        us_char(physical)
    } else {
        ctrl_alt_letter(physical, m)
    }
}

/// 返回按键不含修饰键时输入的字符 `plain`（小写），快捷键按它识别：按住 Ctrl、Alt 或 ⌘ 时
/// 按物理键位 `physical` 换成美式键盘上的字符（见 [`latin`]），俄文、希腊文等键盘上 Ctrl+A
/// 所在的键输入的是「ф」，按住修饰键时仍是 Ctrl+A。
///
/// Windows 上同时按住 Ctrl 和 Alt 时只换字母键：其他键上这两个修饰键与 `AltGr` 一样，用来输入
/// 键上的另一个字符。Windows 与 Linux 上数字键不按 Shift 时输入符号的键盘（如法文键盘），按住
/// 快捷键修饰键时数字键按数字识别。死键（如美式国际键盘上的 `` ` ``）或无法识别的逻辑键在按住
/// 快捷键修饰键时同样按物理键位回退。
pub fn base_of(plain: &Key, physical: PhysicalKey, m: ModifiersState) -> String {
    let shortcut = is_shortcut_mods(m);
    match plain {
        Key::Character(text) => {
            let text = text.to_lowercase();
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if shortcut => digit_key(c, physical)
                    .unwrap_or_else(|| latin(c, physical))
                    .to_string(),
                (Some(c), None) if !c.is_ascii() => {
                    ctrl_alt_letter(physical, m).unwrap_or(c).to_string()
                }
                _ => text,
            }
        }
        Key::Dead(ch) if shortcut => ch
            .filter(|c| c.is_ascii())
            .or_else(|| us_char(physical))
            .map_or_else(String::new, |c| c.to_string()),
        Key::Unidentified(_) if shortcut => {
            us_char(physical).map_or_else(String::new, |c| c.to_string())
        }
        _ => String::new(),
    }
}

/// 数字键 `key` 不按 Shift 时输入符号 `c` 的键盘上，返回该键的数字，其他情况返回 `None`。
///
/// 不含 `-`：它在这些键盘上就是减号键。macOS 上一律返回 `None`。
fn digit_key(c: char, key: PhysicalKey) -> Option<char> {
    if cfg!(target_os = "macos") || !matches!(c, '&' | '"' | '\'' | '(' | '!' | '_') {
        return None;
    }
    us_char(key).filter(char::is_ascii_digit)
}

/// 返回按住修饰键时键上的字符：键面不是 ASCII 时（俄文、希腊文等键盘，⌃C 所在的键印的是
/// 「С」）按物理键位 `key` 换成美式键盘上的字符，字母、数字与标点同理；键面已经是 ASCII 或
/// 键位没有对应的字符时原样返回。
pub fn latin(c: char, key: PhysicalKey) -> char {
    if c.is_ascii() {
        return c;
    }
    us_char(key).unwrap_or(c)
}

/// 返回物理键 `key` 在美式键盘上的字符（字母为小写）；不是字母、数字或标点键时返回 `None`。
pub fn us_char(key: PhysicalKey) -> Option<char> {
    use winit::keyboard::KeyCode as K;
    let PhysicalKey::Code(code) = key else {
        return None;
    };
    const LETTERS: [K; 26] = [
        K::KeyA,
        K::KeyB,
        K::KeyC,
        K::KeyD,
        K::KeyE,
        K::KeyF,
        K::KeyG,
        K::KeyH,
        K::KeyI,
        K::KeyJ,
        K::KeyK,
        K::KeyL,
        K::KeyM,
        K::KeyN,
        K::KeyO,
        K::KeyP,
        K::KeyQ,
        K::KeyR,
        K::KeyS,
        K::KeyT,
        K::KeyU,
        K::KeyV,
        K::KeyW,
        K::KeyX,
        K::KeyY,
        K::KeyZ,
    ];
    const DIGITS: [K; 10] = [
        K::Digit0,
        K::Digit1,
        K::Digit2,
        K::Digit3,
        K::Digit4,
        K::Digit5,
        K::Digit6,
        K::Digit7,
        K::Digit8,
        K::Digit9,
    ];
    if let Some(i) = LETTERS.iter().position(|&k| k == code) {
        return Some(char::from(b'a' + i as u8));
    }
    if let Some(i) = DIGITS.iter().position(|&k| k == code) {
        return Some(char::from(b'0' + i as u8));
    }
    Some(match code {
        K::Minus => '-',
        K::Equal => '=',
        K::BracketLeft => '[',
        K::BracketRight => ']',
        K::Backslash => '\\',
        K::Semicolon => ';',
        K::Quote => '\'',
        K::Comma => ',',
        K::Period => '.',
        K::Slash => '/',
        K::Backquote => '`',
        _ => return None,
    })
}

/// 一次按键：一个键加上修饰键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stroke {
    /// 不含修饰键的键。
    pub key: KeyCode,
    /// 按下的修饰键。
    pub mods: Mods,
}

impl Stroke {
    /// 返回按住修饰键 `m` 按下鼠标键 `button` 对应的按键；只有中键和两个侧键可以绑定，其余返回
    /// `None`：左键、右键的点击各有固定的用途。
    pub fn from_mouse(button: winit::event::MouseButton, m: ModifiersState) -> Option<Stroke> {
        use winit::event::MouseButton;
        let key = match button {
            MouseButton::Middle => KeyCode::MouseMiddle,
            MouseButton::Back => KeyCode::MouseBack,
            MouseButton::Forward => KeyCode::MouseForward,
            _ => return None,
        };
        Some(Stroke {
            key,
            mods: Mods::from_winit(m),
        })
    }

    /// 将一次按键事件转换为 `Stroke`。
    ///
    /// `base` 是按下该键时输入的字符，已按 [`base_of`] 换算。单独按修饰键、`base` 含多个字符
    /// 或键无法识别时返回 `None`。
    ///
    /// 输入法接管的按键不携带字符，按住 Ctrl 时按物理键 `physical` 取字符，使快捷键仍然生效；
    /// 没按 Ctrl 时是在打字，返回 `None`。
    pub fn from_event(
        key: &Key,
        base: &str,
        physical: PhysicalKey,
        location: KeyLocation,
        m: ModifiersState,
    ) -> Option<Stroke> {
        let code = match key {
            Key::Named(named) => match named {
                NamedKey::Enter => KeyCode::Enter,
                NamedKey::Backspace => KeyCode::Backspace,
                NamedKey::Delete => KeyCode::Delete,
                NamedKey::Tab => KeyCode::Tab,
                NamedKey::Space => KeyCode::Space,
                NamedKey::Escape => KeyCode::Escape,
                NamedKey::ArrowUp => KeyCode::Up,
                NamedKey::ArrowDown => KeyCode::Down,
                NamedKey::ArrowLeft => KeyCode::Left,
                NamedKey::ArrowRight => KeyCode::Right,
                NamedKey::PageUp => KeyCode::PageUp,
                NamedKey::PageDown => KeyCode::PageDown,
                NamedKey::Home => KeyCode::Home,
                NamedKey::End => KeyCode::End,
                NamedKey::Insert => KeyCode::Insert,
                NamedKey::Process => KeyCode::Char(ime_shortcut_char(physical, m)?),
                named => {
                    let n = function_key(named)?;
                    KeyCode::F(n)
                }
            },
            _ => {
                let mut chars = base.chars();
                let c = match (chars.next(), chars.next()) {
                    (Some(c), None) => c,
                    (None, None) if is_shortcut_mods(m) => us_char(physical)?,
                    _ => return None,
                };
                match c {
                    ' ' => KeyCode::Space,
                    c if location == KeyLocation::Numpad => KeyCode::Numpad(c),
                    c => KeyCode::Char(c.to_ascii_lowercase()),
                }
            }
        };
        Some(Stroke {
            key: code,
            mods: Mods::from_winit(m),
        })
    }

    /// 返回按键的显示文字。
    ///
    /// macOS 上是 `⌥⇧⌘F`，其他系统上是 `Shift+Alt+F`。
    pub fn label(self, os: Os) -> String {
        let key = match self.key {
            KeyCode::Char(c) => c.to_uppercase().collect(),
            KeyCode::Numpad(c) => format!("NumPad{c}"),
            KeyCode::F(n) => format!("F{n}"),
            KeyCode::Enter if os == Os::Mac => "↩".into(),
            KeyCode::Enter => "Enter".into(),
            KeyCode::Backspace if os == Os::Mac => "⌫".into(),
            KeyCode::Backspace => "Backspace".into(),
            KeyCode::Delete if os == Os::Mac => "⌦".into(),
            KeyCode::Delete => "Delete".into(),
            KeyCode::Tab if os == Os::Mac => "⇥".into(),
            KeyCode::Tab => "Tab".into(),
            KeyCode::Space => "Space".into(),
            KeyCode::Escape if os == Os::Mac => "⎋".into(),
            KeyCode::Escape => "Esc".into(),
            KeyCode::Up => "↑".into(),
            KeyCode::Down => "↓".into(),
            KeyCode::Left => "←".into(),
            KeyCode::Right => "→".into(),
            KeyCode::PageUp => "PageUp".into(),
            KeyCode::PageDown => "PageDown".into(),
            KeyCode::Home => "Home".into(),
            KeyCode::End => "End".into(),
            KeyCode::Insert => "Insert".into(),
            KeyCode::Tap => String::new(),
            KeyCode::MouseMiddle => t!("keymap-mouse-middle").into(),
            KeyCode::MouseBack => t!("keymap-mouse-back").into(),
            KeyCode::MouseForward => t!("keymap-mouse-forward").into(),
        };
        let m = self.mods;
        if os == Os::Mac {
            // macOS 上修饰键的显示顺序：⌃⌥⇧⌘。
            let mut text = String::new();
            for (bit, symbol) in [
                (Mods::CTRL, '⌃'),
                (Mods::ALT, '⌥'),
                (Mods::SHIFT, '⇧'),
                (Mods::META, '⌘'),
            ] {
                if m.has(bit) {
                    text.push(symbol);
                }
            }
            text + &key
        } else {
            let meta = if os == Os::Windows { "Win" } else { "Super" };
            let mut parts: Vec<&str> = [
                (Mods::CTRL, "Ctrl"),
                (Mods::SHIFT, "Shift"),
                (Mods::ALT, "Alt"),
                (Mods::META, meta),
            ]
            .into_iter()
            .filter(|&(bit, _)| m.has(bit))
            .map(|(_, name)| name)
            .collect();
            if !key.is_empty() {
                parts.push(&key);
            }
            parts.join("+")
        }
    }
}

fn function_key(named: &NamedKey) -> Option<u8> {
    use NamedKey::*;
    let keys = [
        F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20,
        F21, F22, F23, F24,
    ];
    keys.iter().position(|k| k == named).map(|i| i as u8 + 1)
}

/// 焦点所在的区域，绑定的生效范围按区域划分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    /// 编辑区。
    Editor,
    /// 查找条的查找输入。
    Find,
    /// 查找条的替换输入。
    Replace,
    /// 侧栏的搜索面板（输入和结果）。
    Panel,
    /// 文件树。
    Tree,
    /// 快速打开、跳转条、设置等其他位置。
    Other,
    /// 设置中「快捷键」页的搜索框。
    Keys,
    /// 终端面板。应用快捷键的处理规则见 [`lookup_allowed`]。
    Terminal,
    /// 编辑 Markdown：可编辑的预览，以及 `markdown.shortcuts` 开着时 Markdown 文件的源代码。
    /// 编辑区的绑定在这里同样生效，另有写作命令的绑定。
    Markdown,
    /// 提交视图的更改列表。
    Changes,
}

impl Context {
    /// 该区域在 [`When`] 的生效范围掩码中占用的位。
    ///
    /// 各区域占用的位互不重叠，按位与可判断覆盖关系。
    const fn bit(self) -> u16 {
        match self {
            Context::Editor => 1,
            Context::Find => 2,
            Context::Panel => 4,
            Context::Tree => 8,
            Context::Other => 16,
            Context::Replace => 32,
            Context::Keys => 64,
            Context::Terminal => 128,
            Context::Markdown => 256,
            Context::Changes => 512,
        }
    }
}

/// 一条绑定的生效范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum When {
    /// 所有区域。终端中的应用快捷键还要经过 [`lookup_allowed`] 的判断。
    Global,
    /// 编辑区。
    Editor,
    /// 编辑 Markdown（见 [`Context::Markdown`]）：范围小于 [`When::Editor`]，同一个键优先执行
    /// 这里的绑定。
    Markdown,
    /// 编辑区和查找条（含替换输入）。
    EditorOrFind,
    /// 查找条的替换输入里。
    ReplaceInput,
    /// 侧栏的搜索面板。
    Panel,
    /// 文件树。
    Tree,
    /// 提交视图的更改列表。
    Changes,
    /// 「快捷键」页的搜索框里。
    KeysPage,
    /// 焦点既不在编辑区也不在查找条的区域（文件树、搜索面板等）。
    ///
    /// 查找条与编辑区属于同一范围。
    NotEditor,
    /// 终端面板里。
    Terminal,
    /// 所有区域。
    ///
    /// 终端里的 ⌃ 组合也优先按这一条处理（显示或隐藏终端）。
    Everywhere,
}

impl When {
    /// 覆盖的区域数：数值小的范围更窄，表中排在前面优先匹配。
    pub(crate) fn breadth(self) -> u32 {
        self.mask().count_ones()
    }

    fn mask(self) -> u16 {
        const MARKDOWN: u16 = Context::Markdown.bit();
        // 编辑 Markdown 属于编辑区：覆盖编辑区的范围都覆盖它。
        const EDITOR: u16 = Context::Editor.bit() | MARKDOWN;
        const FIND: u16 = Context::Find.bit();
        const PANEL: u16 = Context::Panel.bit();
        const TREE: u16 = Context::Tree.bit();
        const REPLACE: u16 = Context::Replace.bit();
        const KEYS: u16 = Context::Keys.bit();
        const TERMINAL: u16 = Context::Terminal.bit();
        // 更改列表属于编辑区以外的区域：覆盖这些区域的范围都覆盖它。
        const CHANGES: u16 = Context::Changes.bit();
        const OTHER: u16 = Context::Other.bit() | CHANGES;
        match self {
            When::Global => EDITOR | FIND | REPLACE | PANEL | TREE | OTHER | TERMINAL,
            When::Editor => EDITOR,
            When::Markdown => MARKDOWN,
            When::EditorOrFind => EDITOR | FIND | REPLACE,
            When::ReplaceInput => REPLACE,
            When::Panel => PANEL,
            When::Tree => TREE,
            When::Changes => CHANGES,
            When::KeysPage => KEYS,
            When::NotEditor => PANEL | TREE | OTHER,
            When::Terminal => TERMINAL,
            When::Everywhere => EDITOR | FIND | REPLACE | PANEL | TREE | OTHER | TERMINAL,
        }
    }

    /// 是否与范围 `other` 有共同覆盖的区域。
    pub fn overlaps(self, other: When) -> bool {
        self.mask() & other.mask() != 0
    }

    /// 是否严格窄于范围 `other`：`self` 覆盖的区域全部在 `other` 内，且 `other` 还覆盖其他区域。
    ///
    /// 严格更窄的绑定与宽范围绑定可共用同一个键：在窄范围内优先执行窄范围的绑定，
    /// 在其余区域执行宽范围的绑定。
    pub fn strictly_narrows(self, other: When) -> bool {
        let a = self.mask();
        let b = other.mask();
        a != b && (a & b) == a
    }

    /// 是否覆盖焦点所在的区域 `context`。
    pub fn covers(self, context: Context) -> bool {
        self.mask() & context.bit() != 0
    }

    /// 返回「快捷键」页中命令名后标注的生效范围。
    ///
    /// 在所有区域都生效的范围不标注，返回 `None`。
    pub fn note(self) -> Option<&'static str> {
        match self {
            When::Global => None,
            When::Editor => Some(t!("cmd-when-editor")),
            When::Markdown => Some(t!("cmd-when-markdown")),
            When::EditorOrFind => Some(t!("cmd-when-editor-or-find")),
            When::ReplaceInput => Some(t!("cmd-when-replace-input")),
            When::Panel => Some(t!("cmd-when-panel")),
            When::Tree => Some(t!("cmd-when-tree")),
            When::Changes => Some(t!("cmd-when-changes")),
            When::KeysPage => Some(t!("cmd-when-keys-page")),
            When::NotEditor => Some(t!("cmd-when-not-editor")),
            When::Terminal => Some(t!("cmd-when-terminal")),
            When::Everywhere => None,
        }
    }
}

/// 「快捷键」页的分组，顺序与页面中从上到下一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// 常用。
    General,
    /// 文件。
    File,
    /// 编辑。
    Edit,
    /// 查找。
    Find,
    /// 文件树。
    Tree,
    /// 视图。
    View,
    /// 已启用插件提供的命令、片段和对话框，排在内置命令的各组之后。
    Plugins,
}

impl Group {
    /// 内置命令的全部分组，顺序与页面中从上到下一致。
    pub const ALL: [Group; 6] = [
        Group::General,
        Group::File,
        Group::Edit,
        Group::Find,
        Group::Tree,
        Group::View,
    ];

    /// 组名是否已说明生效区域（编辑、查找、文件树）。
    ///
    /// 组名已说明生效区域时，组内命令不再标注生效范围。
    fn implies_scope(self) -> bool {
        matches!(self, Group::Edit | Group::Find | Group::Tree)
    }

    /// 返回分组的标题。
    pub fn title(self) -> &'static str {
        match self {
            Group::General => t!("cmd-group-general"),
            Group::File => t!("cmd-group-file"),
            Group::Edit => t!("cmd-group-edit"),
            Group::Find => t!("cmd-group-find"),
            Group::Tree => t!("cmd-group-tree"),
            Group::View => t!("cmd-group-view"),
            Group::Plugins => t!("cmd-group-plugins"),
        }
    }
}

/// 「快捷键」页按分组列出的行。
pub type PageRows = std::sync::Arc<[(Group, Vec<Row>)]>;

/// 当前的键位表及「快捷键」页的行。
struct Active {
    preset: Preset,
    table: std::sync::Arc<[Binding]>,
    /// 行及生成时界面文字的版本，读取时生成：鼠标键的名称随语言不同。
    rows: std::sync::Mutex<Option<(winc_i18n::Revision, PageRows)>>,
}

/// 当前的键位表；尚未调用 [`install`] 时为默认方案。
#[cfg(not(test))]
static ACTIVE: std::sync::RwLock<Option<std::sync::Arc<Active>>> = std::sync::RwLock::new(None);

// 测试并行运行，各测试线程各用一张键位表。
#[cfg(test)]
thread_local! {
    static ACTIVE: std::cell::RefCell<Option<std::sync::Arc<Active>>> =
        const { std::cell::RefCell::new(None) };
}

/// 改用方案 `preset` 和用户改过的键 `custom` 合成的键位表；同一进程中的各窗口共用。
pub fn install(preset: Preset, custom: &Custom) {
    let table: std::sync::Arc<[Binding]> = custom.apply(preset, Os::CURRENT).into();
    let active = std::sync::Arc::new(Active {
        preset,
        table,
        rows: Default::default(),
    });
    #[cfg(not(test))]
    {
        *ACTIVE
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(active);
    }
    #[cfg(test)]
    ACTIVE.with_borrow_mut(|slot| *slot = Some(active));
}

/// 返回当前的键位表信息；尚未安装时先安装默认方案。
fn active() -> std::sync::Arc<Active> {
    #[cfg(not(test))]
    let installed = ACTIVE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    #[cfg(test)]
    let installed = ACTIVE.with_borrow(Clone::clone);
    if let Some(active) = installed {
        return active;
    }
    install(Preset::default(), &Custom::default());
    active()
}

/// 返回当前编译目标系统上正在使用的绑定表。
pub fn current() -> std::sync::Arc<[Binding]> {
    active().table.clone()
}

/// 返回正在使用的方案。
pub fn current_preset() -> Preset {
    active().preset
}

/// 返回当前的绑定表按分组列出的全部命令的快捷键（见 `rows`）。
pub fn current_rows() -> PageRows {
    let active = active();
    let revision = winc_i18n::revision();
    let mut cached = (active.rows.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((made, rows)) = &*cached
        && *made == revision
    {
        return rows.clone();
    }
    let rows: PageRows = rows(&active.table, Os::CURRENT).into();
    *cached = Some((revision, rows.clone()));
    rows
}

/// 一次按键查找的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    /// 可执行的命令，按优先级排序。
    ///
    /// 前一个当前无法执行（例如查找条未打开）时尝试下一个。
    Run(Vec<Action>),
    /// 两段组合键的第一段，正在等待第二段。
    Chord,
    /// 不是快捷键，交回焦点所在区域处理。
    None,
}

/// 返回在 `context` 中按下 `stroke` 的查找结果。
///
/// `pending` 是此前已按下的组合键第一段。
pub fn lookup(
    table: &[Binding],
    stroke: Stroke,
    pending: Option<Stroke>,
    context: Context,
) -> Lookup {
    lookup_allowed(table, stroke, pending, context, |_| true)
}

/// 焦点在终端里时，带修饰键 `mods` 的全局快捷键是否不交给终端里的程序：macOS 上带 ⌘，其他系统
/// 上带 Ctrl+Shift。其余组合（包括单按 Ctrl 的组合）由终端里的程序处理。
fn kept_from_terminal(mods: Mods) -> bool {
    mods.has(Mods::META) || !cfg!(target_os = "macos") && mods.has(Mods::CTRL | Mods::SHIFT)
}

/// 按上下文和当前输入状态查找按键；被 `allowed` 排除的绑定不占用组合键第一段。
pub fn lookup_allowed(
    table: &[Binding],
    stroke: Stroke,
    pending: Option<Stroke>,
    context: Context,
    allowed: impl Fn(&Binding) -> bool,
) -> Lookup {
    // 终端自己用到的键（清屏、新建标签等）在终端里不再作为其他范围的快捷键：终端的绑定暂停时
    // （全屏程序运行中），按键交给程序。所查绑定的第一段都是 `key`。
    let key = pending.unwrap_or(stroke);
    let owned = context == Context::Terminal
        && (table.iter()).any(|b| b.when == When::Terminal && b.first == key);
    let applies = |b: &&Binding| {
        b.when.covers(context)
            && (context != Context::Terminal
                || b.when == When::Terminal
                || !owned && b.runs_in_terminal())
            && allowed(b)
    };
    match pending {
        Some(first) => Lookup::Run(
            table
                .iter()
                .filter(|b| b.first == first && b.second == Some(stroke))
                .filter(applies)
                .map(|b| b.action)
                .collect(),
        ),
        None => {
            let run: Vec<Action> = table
                .iter()
                .filter(|b| b.first == stroke && b.second.is_none())
                .filter(applies)
                .map(|b| b.action)
                .collect();
            if !run.is_empty() {
                Lookup::Run(run)
            } else if table
                .iter()
                .filter(|b| b.first == stroke && b.second.is_some())
                .any(|b| applies(&b))
            {
                Lookup::Chord
            } else {
                Lookup::None
            }
        }
    }
}

/// 返回 `action` 在当前系统上的第一个键的显示文字。
///
/// 显示文字供菜单、欢迎页和命令面板使用。
///
/// `action` 没有绑定时返回 `None`。
pub fn shortcut(action: Action) -> Option<String> {
    // 键盘上的键优先：菜单和提示里写的是按键，鼠标键（如后退键）只在没有按键时写出。
    let table = current();
    let bound = |b: &&Binding| b.action == action;
    // 编辑命令在终端中另有专用的键时，写在编辑区中有效的键。
    let edits = action.group() == Group::Edit;
    let key = (table.iter().filter(bound))
        .filter(|b| !b.first.key.is_mouse())
        .min_by_key(|b| edits && b.when == When::Terminal);
    key.or_else(|| table.iter().find(bound))
        .map(|b| b.label(Os::CURRENT))
}

/// 返回在编辑区按下 `stroke`（或以它开头的组合键）时生效的第一条绑定；没有时返回 `None`。
///
/// 单按即可触发的绑定在前，组合键在后。
pub fn editor_binding(stroke: Stroke) -> Option<Binding> {
    let table = current();
    let editor = |b: &&Binding| {
        b.first == stroke && (b.when.covers(Context::Editor) || b.when.covers(Context::Markdown))
    };
    let mut found = table.iter().filter(editor);
    let single = found.clone().find(|b| b.second.is_none());
    single.or_else(|| found.next()).copied()
}

/// 返回 `action` 在 `context` 中可用的单段按键（不含组合键）。
///
/// 结果供右键菜单显示。
pub fn single_stroke(action: Action, context: Context) -> Option<Stroke> {
    current()
        .iter()
        .find(|b| b.action == action && b.second.is_none() && b.when.covers(context))
        .map(|b| b.first)
}
