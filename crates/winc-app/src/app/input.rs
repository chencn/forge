//! 输入：键盘和输入法、鼠标、执行键位表里的命令、右键菜单、命令面板。
//!
//! 快捷键与命令面板的内容都来自键位表；鼠标事件按绘制时记下的可点击区域找到目标。

use super::*;

pub(super) mod actions;
pub(super) mod context_menu;
pub(super) mod keyboard;
pub(super) mod mouse;
pub(super) mod palette;
pub(super) mod tap;
pub(super) mod touch;

/// 触摸手势、组合键与连按修饰键的输入状态。
#[derive(Default)]
pub(crate) struct InputState {
    /// 当前的触摸接触点与正在识别的触摸手势。
    pub(in crate::app) touch: touch::TouchState,
    /// 两段组合键（如 `⌘K ⌘S`）的第一段，正在等待第二段。
    pub(crate) pending_chord: Option<keyboard::PendingChord>,
    /// 单按修饰键的状态，用于连按两下修饰键的快捷键。
    pub(crate) taps: tap::Taps,
}

/// 鼠标与修饰键的状态：位置、悬停与拖动的目标、按下时所在的控件。
pub(crate) struct Pointer {
    /// 鼠标悬停的目标。
    pub hover: Hover,
    /// 当前按下的修饰键。
    pub(crate) modifiers: ModifiersState,
    /// 左、右 ⌥ 键是否按下，用于按 `terminal.optionAsMeta` 判断视为 Meta 的一侧；
    /// winit 只在 macOS 上报告左右 ⌥ 的状态。
    pub(in crate::app) option_side: (bool, bool),
    /// 按住打开链接的修饰键时鼠标下的源代码链接。
    pub(crate) link: Option<crate::app::editor::links::TextLink>,
    /// 鼠标位置（逻辑像素）。
    pub(in crate::app) mouse: (f32, f32),
    /// 正在进行的鼠标拖动。
    pub(in crate::app) drag: Drag,
    /// 上一次鼠标按下，用于识别连击。
    pub(in crate::app) last_click: Option<Click>,
    /// 上一次鼠标按下所在的编辑器标签；与 `last_click` 一起识别同一个标签上的双击。
    pub(in crate::app) pressed_tab: Option<DocumentId>,
    /// 上一次在顶栏空白处的按下，用于识别双击。
    pub(in crate::app) title_click: Option<Click>,
    /// 这次按下是拆分时双击标签的第二下：按下时的前台窗格和标签。松开左键时取走，没有变成拖动、
    /// 前台仍是这个窗格且标签仍在其中时切换是否展开前台窗格（见 `App::finish_press`）。
    pub(in crate::app) expand_tab: Option<(winc_editor::panes::PaneId, DocumentId)>,
    /// 鼠标按下时所在的标签关闭按钮（或中键按下的标签）；松开时仍在同一个标签上才关闭。
    pub(in crate::app) close_pressed: Option<DocumentId>,
    /// 鼠标按下时所在的窗口按钮；松开时仍在同一个按钮上才执行。
    ///
    /// 在按下时就关闭或最小化窗口，松开事件会落到下层窗口：下层窗口的标题栏按钮如果正好在
    /// 这个位置（这类按钮通常在松开时触发），就会被误触发。
    pub(in crate::app) control_pressed: Option<WindowControl>,
    /// 左键按下时的目标，松开时仍是原目标才执行。
    pub(in crate::app) deferred_press: Option<mouse::DeferredPress>,
    /// 按下左键时指针所在的插件行按钮。
    pub(crate) settings_plugin_pressed: Option<SettingsPart>,
    /// 当前的鼠标指针形状。
    pub(in crate::app) cursor_icon: CursorIcon,
    /// 拖选时最近一次因鼠标超出编辑区上下边缘而滚动的时刻，用于按经过的时间计算滚动量
    /// （见 `scroll_while_dragging`）；鼠标不在边缘之外时为 `None`。
    pub(in crate::app) drag_scrolled_at: Option<Instant>,
    /// 文本拖动开始时的当前文档及其版本号（见 `App::start_text_drag`）：拖动记下的字符偏移和
    /// 行列只对这一版文本有效。
    pub(in crate::app) text_drag_doc: Option<(DocumentId, u64)>,
    /// 鼠标是否在窗口内：移进来时置位，离开窗口时清除。
    pub(in crate::app) cursor_inside: bool,
}

impl App {
    /// 当前鼠标位置（逻辑像素），供绘制按悬停区域延迟计算的控件。
    pub(crate) fn mouse_position(&self) -> (f32, f32) {
        self.pointer.mouse
    }
}

/// 覆盖在界面之上的浮层：右键菜单、快速打开、对话框、提示框和悬停提示。
pub(crate) struct Overlays {
    /// 新建工作树对话框；未打开时为 `None`。
    ///
    /// 打开时覆盖整个窗口，键盘和鼠标事件优先交给对话框处理。
    pub(crate) form_dialog: Option<git::form::FormDialog>,
    /// 在应用内的面板中选目录期间收起的对话框（新建工作树、克隆的「位置」，见
    /// `App::browse_local_folders`）：面板关闭时放回。
    pub(crate) parked_dialog: Option<git::form::FormDialog>,
    /// 插件运行时输入模态对话框，未打开时为 `None`。
    pub(crate) plugin_input: Option<plugins::inputs::PluginInputDialog>,
    /// 在面板中浏览目录期间暂存的插件输入对话框，面板关闭时放回。
    pub(crate) parked_plugin_input: Option<plugins::inputs::PluginInputDialog>,
    /// 窗口内绘制的提示框（平台没有系统提示框时使用，见 `lifecycle/alert.rs`）。
    pub(crate) alert: Option<lifecycle::alert::InAppAlert>,
    /// 快速打开面板与位置浮窗的状态。
    pub picker: workspace::picker::Picker,
    /// 右键菜单的目标和内容，选中一项时据此执行。
    pub context_menu: Option<ContextMenu>,
    /// 系统菜单打开期间，点开该菜单的按钮绘制为按下状态。
    pub menu_button: Option<MenuButton>,
    /// 下一个菜单要在其上方展开时，菜单外框下沿的纵坐标（逻辑像素），弹出菜单时取走。
    pub(crate) menu_above: Option<f32>,
    /// 正在等待或跟踪中的 macOS 系统菜单序号；未打开时为 `None`。
    #[cfg(target_os = "macos")]
    pub native_menu: Option<u64>,
    /// 下一次弹出 macOS 系统菜单的序号，防止旧菜单的关闭通知清掉新菜单的状态。
    #[cfg(target_os = "macos")]
    pub next_native_menu: u64,
    /// 悬停提示的计时状态。
    pub tooltip: animation::Tooltip,
    /// 颜色装饰器的交互式取色器浮窗；未打开时为 `None`。
    pub(crate) color_picker: Option<super::editor::color_picker::ColorPicker>,
    /// 项目图标选择对话框；未打开时为 `None`。
    pub(crate) project_icon_dialog: Option<super::workspace::project_icon::ProjectIconDialog>,
    /// 本帧编辑区绘制的所有颜色色块命中矩形，供点击与悬停检测。
    pub(crate) swatch_hits: std::cell::RefCell<Vec<super::editor::color_picker::SwatchHit>>,
}

impl Overlays {
    /// 是否打开了任一模态表单对话框。
    pub(in crate::app) fn has_dialog(&self) -> bool {
        self.form_dialog.is_some()
            || self.plugin_input.is_some()
            || self.project_icon_dialog.is_some()
    }

    /// 是否有尚未关闭的 macOS 系统菜单。
    pub(crate) fn has_native_menu(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.native_menu.is_some()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// 分配下一个 macOS 系统菜单序号并记为当前打开的菜单。
    #[cfg(target_os = "macos")]
    pub(in crate::app) fn begin_native_menu(&mut self) -> u64 {
        self.next_native_menu = self.next_native_menu.wrapping_add(1);
        let id = self.next_native_menu;
        self.native_menu = Some(id);
        id
    }

    /// 结束序号为 `id` 的 macOS 系统菜单，返回它是否仍是当前打开的菜单。
    ///
    /// 选中的命令先于关闭通知执行，此时留下的菜单内容已不再使用。命令打开的窗口内菜单保留。
    #[cfg(target_os = "macos")]
    pub(in crate::app) fn end_native_menu(&mut self, id: u64) -> bool {
        if self.native_menu != Some(id) {
            return false;
        }
        self.native_menu = None;
        if (self.context_menu.as_ref()).is_none_or(|menu| menu.popup.is_none()) {
            self.context_menu = None;
            self.menu_button = None;
        }
        true
    }
}
