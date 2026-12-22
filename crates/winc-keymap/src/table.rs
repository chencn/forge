//! 键位表中的一条绑定。

use super::*;

/// 一条绑定：在 `when` 范围内按下该键（或该组合键）执行 `action`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    /// 要执行的命令。
    pub action: Action,
    /// 第一段按键。
    pub first: Stroke,
    /// 组合键的第二段；单按即可触发时为 `None`。
    pub second: Option<Stroke>,
    /// 生效范围。
    pub when: When,
}

impl Binding {
    /// 是否为连按两下同一个修饰键（如连按两下 Shift）。单按修饰键不发送给终端里的程序，这类
    /// 绑定在终端中不与程序争用按键。
    pub fn double_tap(&self) -> bool {
        self.first.key == KeyCode::Tap && self.second == Some(self.first)
    }

    /// 焦点在终端里时是否执行这条绑定，不考虑终端专用的绑定占用同一个键（见 [`lookup_allowed`]）。
    ///
    /// 终端专用的绑定和在所有区域生效的绑定执行；全局绑定只在按键不交给终端里的程序、且命令作用
    /// 于终端时执行。鼠标的侧键不交给程序。
    ///
    /// 运行、停止配置和调试的命令用带修饰键的功能键（`Ctrl+F5`、`Shift+F10` 等）时同样执行：
    /// 终端里的程序很少用这类键，在终端里看输出时也要能重新运行。用 `Ctrl` 加字母的（macOS 上
    /// IDEA 方案的 `Ctrl+R`）仍交给程序，不占用 shell 的历史搜索。
    pub fn runs_in_terminal(&self) -> bool {
        let side = matches!(self.first.key, KeyCode::MouseBack | KeyCode::MouseForward);
        let run = matches!(
            self.action,
            Action::RunConfiguration
                | Action::StopConfiguration
                | Action::StopDebugging
                | Action::RestartDebugging
                | Action::StepOut
        ) && matches!(self.first.key, KeyCode::F(_))
            && self.first.mods != Mods::NONE;
        self.when.covers(Context::Terminal)
            && (self.when != When::Global
                || (self.double_tap() || side || run || kept_from_terminal(self.first.mods))
                    && self.action.reaches_terminal())
    }

    /// 改由绑定 `new` 使用同一个键时，这条绑定是否让出该键，见 [`conflicts`]。
    pub fn yields_to(&self, new: &Binding) -> bool {
        conflicts(
            ((self.first, self.second), self.when),
            ((new.first, new.second), new.when),
        )
    }

    /// 返回绑定在 `os` 上的显示文字；两段组合键的两段之间用空格连接。
    pub fn label(&self, os: Os) -> String {
        match self.second {
            // 连按两下同一个修饰键：macOS 上写作 `⇧⇧`，其他系统上写作 `Shift Shift`。
            Some(second) if os == Os::Mac && self.first.key == KeyCode::Tap => {
                self.first.label(os) + &second.label(os)
            }
            Some(second) => format!("{} {}", self.first.label(os), second.label(os)),
            None => self.first.label(os),
        }
    }
}

/// 两条 `(按键, 生效范围)` 是否存在无法通过「窄范围覆盖宽范围」自然共存的冲突。
///
/// 严格包含关系（如文件树 vs 全局、终端 vs 全局、Markdown vs 编辑区）在同为单键、同为两段
/// 组合键，或窄范围为单键而宽范围为组合键时互不冲突：焦点在窄范围内优先执行窄范围绑定，
/// 在其余区域执行宽范围绑定。例外：宽范围是单键而窄范围是两段组合键时，宽范围单键会在窄
/// 范围内先于组合键触发（终端专用绑定除外，终端内优先按终端绑定处理），两者无法共存。
pub fn conflicts((a_keys, a_when): (Keys, When), (b_keys, b_when): (Keys, When)) -> bool {
    if !clashes(a_keys, b_keys) || !a_when.overlaps(b_when) {
        return false;
    }
    let ((narrow_keys, narrow_when), (wide_keys, _)) = if a_when.strictly_narrows(b_when) {
        ((a_keys, a_when), (b_keys, b_when))
    } else if b_when.strictly_narrows(a_when) {
        ((b_keys, b_when), (a_keys, a_when))
    } else {
        return true;
    };
    wide_keys.1.is_none() && narrow_keys.1.is_some() && narrow_when != When::Terminal
}
