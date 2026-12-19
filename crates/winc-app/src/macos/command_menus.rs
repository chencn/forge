//! 菜单栏中的命令菜单（「文件」「编辑」「查找」「视图」「帮助」）：列出常用命令和它们的快捷键。
//!
//! 菜单项只显示快捷键，按键由键位表处理：同一个键在编辑区、终端、文件树中可能是不同的命令。委托
//! 在 `menuHasKeyEquivalent:forEvent:target:action:` 中回答没有，系统仍按菜单项匹配到按键时，动作
//! 不执行命令，把按键交回 Winc 窗口（见 [`return_shortcut`]）。例外是 `⌃⌘空格`（表情与符号）和
//! 系统面板、系统文字控件中的编辑键（见 [`text_edit_action`]），由系统处理。选中菜单项时以它的
//! 编号调用 [`on_command_menus`] 注册的回调。

use objc2::Encode;
use objc2::runtime::Bool;

use super::files::{ns_string, rust_string};
use super::*;

/// 命令菜单中的一项。
pub struct CommandItem {
    /// 标题。
    pub title: String,
    /// 编号，选中时以它调用回调。
    pub tag: isize,
    /// 显示的快捷键：AppKit 的键字符和修饰键位（见 [`key_equivalent`]）；没有时为 `None`。
    pub key: Option<(String, usize)>,
}

/// 命令菜单的种类：「编辑」末尾另有系统的「表情与符号」，「帮助」交给系统附加搜索栏。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandMenuKind {
    /// 普通的菜单，放在应用菜单之后。
    Plain,
    /// 「编辑」菜单。
    Edit,
    /// 「帮助」菜单，放在最后。
    Help,
}

/// 菜单栏中的一个命令菜单：标题、种类和各项，`None` 是分隔线。
pub struct CommandMenu {
    pub title: String,
    pub kind: CommandMenuKind,
    pub items: Vec<Option<CommandItem>>,
}

/// 命令菜单项被选中时调用的回调，参数是菜单项的编号；只在主线程上设置和调用。
type CommandHandler = Box<dyn Fn(isize) + Send + Sync>;

static COMMAND_HANDLER: OnceLock<CommandHandler> = OnceLock::new();

/// 命令菜单项的动作名，添加在 `winit` 的应用委托上。
pub(super) const COMMAND_ACTION: &CStr = c"wincCommandMenu:";

thread_local! {
    /// 已加入菜单栏的命令菜单（菜单栏上的标题项），重建时先移除。只在主线程上使用。
    static INSTALLED: std::cell::RefCell<Vec<Retained<AnyObject>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// 注册命令菜单的回调：选中一项时以该项的编号调用 `chosen`。
///
/// 必须在事件循环开始之后（`winit` 已设置应用委托）、[`set_command_menus`] 之前调用；只有第一次
/// 调用生效。找不到委托类时不建命令菜单。
pub fn on_command_menus(chosen: impl Fn(isize) + Send + Sync + 'static) {
    if COMMAND_HANDLER.set(Box::new(chosen)).is_err() {
        return;
    }

    /// 实现 `- (void)wincCommandMenu:(NSMenuItem *)sender`：`tag` 是菜单项的编号。
    extern "C-unwind" fn command(_this: *mut AnyObject, _cmd: Sel, sender: *mut AnyObject) {
        if return_shortcut() {
            return;
        }
        // SAFETY: 发送者是本模块创建的 `NSMenuItem`，由 AppKit 在回调期间持有；`tag` 是其公开
        // 属性。指针为空时不读取。
        let tag: Option<isize> = unsafe { sender.as_ref().map(|item| msg_send![item, tag]) };
        if let (Some(tag), Some(chosen)) = (tag, COMMAND_HANDLER.get()) {
            chosen(tag);
        }
    }

    /// 实现 `- (BOOL)menuHasKeyEquivalent:(NSMenu *)menu forEvent:(NSEvent *)event
    /// target:(id *)target action:(SEL *)action`（`NSMenuDelegate`）：命令菜单不接管按键，
    /// `⌃⌘空格` 打开系统的字符面板，系统的文字控件中的编辑键送成标准的编辑动作。
    extern "C-unwind" fn has_key_equivalent(
        _this: *mut AnyObject,
        _cmd: Sel,
        _menu: *mut AnyObject,
        event: *mut AnyObject,
        target: *mut *mut AnyObject,
        action: *mut Sel,
    ) -> Bool {
        if target.is_null() || action.is_null() {
            return Bool::NO;
        }
        let Some(key) = KeyPress::of(event) else {
            return Bool::NO;
        };
        // SAFETY: AppKit 传入的两个输出参数非空（已检查）。字符面板的动作由共享的
        // `NSApplication` 实现；编辑动作的目标为空，由 AppKit 沿响应链交给第一响应者。
        unsafe {
            if key.opens_palette() {
                *target = msg_send![class!(NSApplication), sharedApplication];
                *action = sel!(orderFrontCharacterPalette:);
            } else if let Some(edit) = text_edit_action(&key) {
                *target = std::ptr::null_mut();
                *action = edit;
            } else {
                return Bool::NO;
            }
        }
        Bool::YES
    }

    type HasKeyEquivalent = extern "C-unwind" fn(
        *mut AnyObject,
        Sel,
        *mut AnyObject,
        *mut AnyObject,
        *mut *mut AnyObject,
        *mut Sel,
    ) -> Bool;

    let Some(delegate) = AnyClass::get(app_menu::DELEGATE) else {
        return;
    };
    app_menu::add_method(delegate, COMMAND_ACTION, command);
    // BOOL 的类型编码随架构不同，按 `Bool::ENCODING` 拼出。
    let types = CString::new(format!("{}@:@@^@^:", Bool::ENCODING)).expect("类型编码中没有 NUL");
    // SAFETY: `HasKeyEquivalent` 与 `Imp` 都是函数指针，大小相同。类型编码与实际签名一致：返回
    // BOOL，参数依次为 self、_cmd、NSMenu、NSEvent 和两个输出参数（`id *`、`SEL *`）。
    unsafe {
        let imp = std::mem::transmute::<HasKeyEquivalent, Imp>(has_key_equivalent);
        let sel = sel!(menuHasKeyEquivalent:forEvent:target:action:);
        add_raw_method(delegate, sel, imp, &types);
    }
}

/// 一次按键：与设备无关的修饰键位（不含大写锁定）和不计修饰键的字符。
struct KeyPress {
    flags: usize,
    characters: String,
}

impl KeyPress {
    /// 读取 `AppKit` 传入的按键 `event`；为空或读不出字符时为 `None`。
    fn of(event: *mut AnyObject) -> Option<KeyPress> {
        // 修饰键中与设备无关的部分；大写锁定（`NSEventModifierFlagCapsLock`，第 16 位）不算。
        const DEVICE_INDEPENDENT: usize = 0xffff_0000 & !(1 << 16);
        // SAFETY: `event` 是 AppKit 传入的 `NSEvent`，在回调期间有效；为空时不读取。
        // `modifierFlags`、`charactersIgnoringModifiers` 是公开属性。
        unsafe {
            let event = event.as_ref()?;
            let flags: usize = msg_send![event, modifierFlags];
            let characters: *mut AnyObject = msg_send![event, charactersIgnoringModifiers];
            Some(KeyPress {
                flags: flags & DEVICE_INDEPENDENT,
                characters: rust_string(characters.as_ref()?)?,
            })
        }
    }

    /// 是否是在打开的菜单中确认所选项的按键：不带修饰键的回车或空格。
    fn picks_item(&self) -> bool {
        const MODIFIERS: usize =
            dialogs::MOD_SHIFT | dialogs::MOD_CONTROL | dialogs::MOD_OPTION | dialogs::MOD_COMMAND;
        self.flags & MODIFIERS == 0 && matches!(self.characters.as_str(), "\r" | "\u{3}" | " ")
    }

    /// 是否是 `⌃⌘空格`（不带其他修饰键）。
    fn opens_palette(&self) -> bool {
        self.flags == dialogs::MOD_CONTROL | dialogs::MOD_COMMAND && self.characters == " "
    }
}

/// `window` 是否是 `winit` 创建的 Winc 窗口（而非保存面板、提示框等系统窗口）。
///
/// # Safety
///
/// `window` 必须是有效的 Objective-C 对象，且在主线程调用。
unsafe fn is_winit_window(window: &AnyObject) -> bool {
    /// `winit` 的窗口类名，已对照 `winit` 0.30.13 的源码确认。升级 `winit` 后需要确认类名未变。
    const WINDOW: &CStr = c"WinitWindow";
    AnyClass::get(WINDOW).is_some_and(|class| {
        // SAFETY: 由调用方保证 `window` 有效。`isKindOfClass:` 是 `NSObject` 的公开方法。
        let kind: Bool = unsafe { msg_send![window, isKindOfClass: class] };
        kind.as_bool()
    })
}

/// 处理由快捷键触发且应用有键盘窗口时的菜单动作，返回 `true`：键盘窗口是 Winc 窗口时把按键交给
/// 它；是系统的对话框时忽略，对话框之后的命令不应执行。
///
/// 用指针或在打开的菜单中选取菜单项，以及应用没有键盘窗口时，返回 `false`，由调用方执行命令。
fn return_shortcut() -> bool {
    /// `NSEventTypeKeyDown`。
    const KEY_DOWN: usize = 10;
    // SAFETY: 在主线程（菜单动作中）读取 `NSApplication` 的当前事件和键盘窗口，均为公开属性；
    // 两者判空后使用。当前事件在动作返回前有效，`sendEvent:` 是公开方法。
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let Some(app) = app.as_ref() else {
            return false;
        };
        let event: *mut AnyObject = msg_send![app, currentEvent];
        let window: *mut AnyObject = msg_send![app, keyWindow];
        let (Some(current), Some(window)) = (event.as_ref(), window.as_ref()) else {
            return false;
        };
        let kind: usize = msg_send![current, type];
        if kind != KEY_DOWN || KeyPress::of(event).is_none_or(|key| key.picks_item()) {
            return false;
        }
        if is_winit_window(window) {
            let () = msg_send![window, sendEvent: current];
        }
    }
    true
}

/// 键盘窗口是系统的面板或对话框（如保存、打开面板），或 Winc 窗口中正在编辑系统的文字控件时，
/// 按键 `key` 对应的标准编辑动作：`⌘X` `⌘C` `⌘V` `⌘A` `⌘Z` `⇧⌘Z`。其他情况为 `None`。
///
/// 保存、打开面板由 `ViewBridge`（`NSRemoteView`）在另一个进程中承载，第一响应者不是进程内的
/// `NSText`，因此不是 `WinitWindow` 的键盘窗口一律由系统沿响应链派发标准编辑键。Winc 自己的
/// 窗口里第一响应者是 `winit` 的视图，不是 `NSText`，按键照常交给键位表。
fn text_edit_action(key: &KeyPress) -> Option<Sel> {
    let command = dialogs::MOD_COMMAND;
    let action = match (key.flags, key.characters.to_lowercase().as_str()) {
        (flags, "x") if flags == command => sel!(cut:),
        (flags, "c") if flags == command => sel!(copy:),
        (flags, "v") if flags == command => sel!(paste:),
        (flags, "a") if flags == command => sel!(selectAll:),
        (flags, "z") if flags == command => sel!(undo:),
        (flags, "z") if flags == command | dialogs::MOD_SHIFT => sel!(redo:),
        _ => return None,
    };
    // SAFETY: 在主线程（菜单回调中）读取 `NSApplication` 的键盘窗口和它的第一响应者，均为
    // 公开属性；为空时不再读取。
    let editing = unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let window: *mut AnyObject = app
            .as_ref()
            .map_or(std::ptr::null_mut(), |app| msg_send![app, keyWindow]);
        window.as_ref().is_some_and(|window| {
            if !is_winit_window(window) {
                return true;
            }
            let responder: *mut AnyObject = msg_send![window, firstResponder];
            responder.as_ref().is_some_and(|responder| {
                let text = class!(NSText);
                let kind: Bool = msg_send![responder, isKindOfClass: text];
                kind.as_bool()
            })
        })
    };
    editing.then_some(action)
}

/// 把菜单栏中的命令菜单换成 `menus`：普通菜单和「编辑」依次放在应用菜单之后，「帮助」放在最后
/// 并交给系统附加搜索栏。之前建的命令菜单先移除。
///
/// 只能在主线程调用；没有注册回调（见 [`on_command_menus`]）时不做任何事。
pub fn set_command_menus(menus: &[CommandMenu]) {
    if COMMAND_HANDLER.get().is_none() {
        return;
    }
    let Some(empty) = ns_string("") else {
        return;
    };
    // SAFETY: 用到的 `NSApplication`、`NSMenu`、`NSMenuItem` 是公开 API，在主线程调用。指针先
    // 判空再用；新建的菜单和菜单项由 `Retained` 持有，加入上一级后由上一级再持有一份。移除的
    // 标题项由 `INSTALLED` 中的 `Retained` 持有到移除之后。
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let Some(app) = app.as_ref() else {
            return;
        };
        let main_menu: *mut AnyObject = msg_send![app, mainMenu];
        let delegate: *mut AnyObject = msg_send![app, delegate];
        let (Some(main_menu), Some(delegate)) = (main_menu.as_ref(), delegate.as_ref()) else {
            return;
        };
        INSTALLED.with_borrow_mut(|installed| {
            for heading in installed.drain(..) {
                let index: isize = msg_send![main_menu, indexOfItem: &*heading];
                if index >= 0 {
                    let () = msg_send![main_menu, removeItem: &*heading];
                }
            }
            let mut at = 1isize;
            for spec in menus {
                let Some(title) = ns_string(&spec.title) else {
                    continue;
                };
                let menu: objc2::rc::Allocated<AnyObject> = msg_send![class!(NSMenu), alloc];
                let menu: Retained<AnyObject> = msg_send![menu, initWithTitle: &*title];
                let () = msg_send![&*menu, setDelegate: delegate];
                for item in &spec.items {
                    add_item(&menu, item.as_ref(), delegate, &empty);
                }
                if spec.kind == CommandMenuKind::Edit
                    && let Some(palette) = app_menu::character_palette_item()
                {
                    add_item(&menu, None, delegate, &empty);
                    let () = msg_send![&*palette, setTarget: app];
                    let () = msg_send![&*menu, addItem: &*palette];
                }
                let heading: objc2::rc::Allocated<AnyObject> = msg_send![class!(NSMenuItem), alloc];
                let heading: Retained<AnyObject> = msg_send![
                    heading,
                    initWithTitle: &*title,
                    action: None::<Sel>,
                    keyEquivalent: &*empty
                ];
                let () = msg_send![&*heading, setSubmenu: &*menu];
                let count: isize = msg_send![main_menu, numberOfItems];
                if spec.kind == CommandMenuKind::Help {
                    let () = msg_send![main_menu, addItem: &*heading];
                    let () = msg_send![app, setHelpMenu: &*menu];
                } else {
                    let () = msg_send![main_menu, insertItem: &*heading, atIndex: at.min(count)];
                    at += 1;
                }
                installed.push(heading);
            }
        });
    }
}

/// 在 `menu` 末尾加入命令菜单项 `item`，动作发给 `target`；`item` 为 `None` 时加入分隔线。
///
/// # Safety
///
/// `menu` 必须是有效的 `NSMenu`，`target` 是实现了命令菜单动作的应用委托，`empty` 是空的
/// `NSString`；只能在主线程调用。
unsafe fn add_item(
    menu: &AnyObject,
    item: Option<&CommandItem>,
    target: &AnyObject,
    empty: &AnyObject,
) {
    // SAFETY: 由调用方保证参数有效、在主线程；`NSMenuItem` 的公开 API，新建的菜单项由
    // `Retained` 持有，加入菜单后由菜单再持有一份。
    unsafe {
        let Some(item) = item else {
            let separator: *mut AnyObject = msg_send![class!(NSMenuItem), separatorItem];
            if let Some(separator) = separator.as_ref() {
                let () = msg_send![menu, addItem: separator];
            }
            return;
        };
        let Some(title) = ns_string(&item.title) else {
            return;
        };
        let (key, mask) = item.key.clone().unwrap_or_default();
        let key = ns_string(&key);
        let key = key.as_deref().unwrap_or(empty);
        let entry: objc2::rc::Allocated<AnyObject> = msg_send![class!(NSMenuItem), alloc];
        let entry: Retained<AnyObject> = msg_send![
            entry,
            initWithTitle: &*title,
            action: Sel::register(COMMAND_ACTION),
            keyEquivalent: key
        ];
        let () = msg_send![&*entry, setKeyEquivalentModifierMask: mask];
        let () = msg_send![&*entry, setTag: item.tag];
        let () = msg_send![&*entry, setTarget: target];
        let () = msg_send![menu, addItem: &*entry];
    }
}
