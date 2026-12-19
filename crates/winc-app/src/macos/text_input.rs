//! 截获内容视图的按键和输入法消息，补足 `winit` 对输入法提交的处理。
//!
//! 输入法在没有组字时提交的文字（如拼音下按 `,` 提交 `，`）保存下来，由 `with_inserted_text`
//! 替换随后按键事件中的文字。`winit` 在提交标记文本后把下一次按键视为输入法按键，不再派发：
//! 提交发生在按键以外（离开窗口、点选候选词）时复位输入状态；按键中提交以后，带 `⌘` 或 `⌃` 的
//! 按键仍作为快捷键派发。

use std::cell::{Cell, RefCell};
use std::sync::{Arc, Weak};

use objc2::runtime::Bool;
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::Key;

use super::files::rust_string;
use super::*;
use crate::app::UserEvent;
use crate::winc::WindowProxy;

type InsertText = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, NSRange);
type KeyDown = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
type DoCommand = extern "C-unwind" fn(*mut AnyObject, Sel, Sel);

/// 被替换前的方法实现。
struct Originals {
    insert_text: InsertText,
    key_down: KeyDown,
    do_command: DoCommand,
}

/// 被替换前的方法实现；内容视图类缺少其中任一方法时为 `None`，不做替换。
static ORIGINALS: OnceLock<Option<Originals>> = OnceLock::new();

thread_local! {
    /// 内容视图地址对应的事件代理及窗口的弱引用。
    static WINDOWS: RefCell<Vec<(usize, Weak<Window>, WindowProxy)>> = const { RefCell::new(Vec::new()) };
    /// 当前按键中输入法直接提交、尚未用于按键事件的文字。
    static INSERTED: RefCell<Option<String>> = const { RefCell::new(None) };
    /// 正在处理的按键的修饰键标志；不在按键过程中时为 `None`。
    static KEY_FLAGS: Cell<Option<usize>> = const { Cell::new(None) };
    /// 当前按键中输入法是否提交了标记文本。
    static COMMITTED: Cell<bool> = const { Cell::new(false) };
}

/// `NSEventModifierFlagControl` 与 `NSEventModifierFlagCommand`（`<AppKit/NSEvent.h>`）。
const SHORTCUT_FLAGS: usize = 1 << 18 | 1 << 20;

/// 替换窗口内容视图类的 `keyDown:`、`insertText:replacementRange:` 和 `doCommandBySelector:`。
///
/// 只替换一次；必须在窗口接收按键之前调用。
pub fn hook_text_input(window: &Arc<Window>, proxy: WindowProxy) {
    if let Some(view) = ns_view(window) {
        install(view.class());
        WINDOWS.with_borrow_mut(|windows| {
            windows.retain(|(_, window, _)| window.strong_count() != 0);
            windows.push((
                std::ptr::from_ref(view) as usize,
                Arc::downgrade(window),
                proxy,
            ));
        });
    }
}

/// 替换 `class` 的三个方法；缺少其中任一方法时不做替换。
fn install(class: &AnyClass) {
    ORIGINALS.get_or_init(|| {
        let method = |selector| {
            // SAFETY: `class` 是有效的类对象，找不到方法时返回空指针。
            let method = unsafe { ffi::class_getInstanceMethod(class, selector) };
            (!method.is_null()).then_some(method)
        };
        let insert = method(sel!(insertText:replacementRange:))?;
        let key = method(sel!(keyDown:))?;
        let command = method(sel!(doCommandBySelector:))?;
        // SAFETY: 三个方法均存在，替换后返回的原实现非空。各函数指针类型与对应方法的声明一致：
        // 无返回值，参数依次为 self、_cmd 与其余参数（文字对象和 `NSRange`、`NSEvent`、选择器）；
        // 这些类型与 `Imp` 同为 `extern "C-unwind"` 函数指针，大小相同。
        unsafe {
            use std::mem::transmute;
            let insert =
                ffi::method_setImplementation(insert, transmute::<InsertText, Imp>(insert_text))?;
            let key = ffi::method_setImplementation(key, transmute::<KeyDown, Imp>(key_down))?;
            let command =
                ffi::method_setImplementation(command, transmute::<DoCommand, Imp>(do_command))?;
            Some(Originals {
                insert_text: transmute::<Imp, InsertText>(insert),
                key_down: transmute::<Imp, KeyDown>(key),
                do_command: transmute::<Imp, DoCommand>(command),
            })
        }
    });
}

/// 被替换前的方法实现。只在替换成功后由替换的方法调用。
fn originals() -> &'static Originals {
    ORIGINALS
        .get()
        .and_then(Option::as_ref)
        .expect("方法已替换")
}

/// 实现 `- keyDown:`：记录按键的修饰键，再调用原实现。
extern "C-unwind" fn key_down(this: *mut AnyObject, cmd: Sel, event: *mut AnyObject) {
    // SAFETY: `AppKit` 在主线程调用本方法，`event` 是有效的 NSEvent 或空指针，判空后再使用。
    let flags = unsafe {
        event.as_ref().map_or(0, |event| {
            let flags: usize = msg_send![event, modifierFlags];
            flags
        })
    };
    let outer = (KEY_FLAGS.replace(Some(flags)), COMMITTED.replace(false));
    (originals().key_down)(this, cmd, event);
    KEY_FLAGS.set(outer.0);
    COMMITTED.set(outer.1);
}

/// 实现 `- insertText:replacementRange:`。
///
/// 按键中没有标记文本时保存文字；有标记文本时为提交，按键以外的提交在原实现之后复位输入状态。
extern "C-unwind" fn insert_text(
    this: *mut AnyObject,
    cmd: Sel,
    text: *mut AnyObject,
    range: NSRange,
) {
    // SAFETY: `AppKit` 在主线程调用本方法，`this` 是有效的内容视图，`text` 是 NSString 或
    // NSAttributedString；字符串由 `rust_string` 立即拷贝。
    let (marked, string) = unsafe {
        let marked: Bool = msg_send![this, hasMarkedText];
        let string = text.as_ref().and_then(|text| {
            let attributed: Bool = msg_send![text, isKindOfClass: class!(NSAttributedString)];
            let string: *mut AnyObject = if attributed.as_bool() {
                msg_send![text, string]
            } else {
                (text as *const AnyObject).cast_mut()
            };
            string.as_ref().and_then(|string| rust_string(string))
        });
        (marked.as_bool(), string)
    };
    let in_key = KEY_FLAGS.get().is_some();
    if !marked && in_key {
        INSERTED.with_borrow_mut(|slot| *slot = string.clone());
    }
    (originals().insert_text)(this, cmd, text, range);
    let Some(text) = string.filter(|text| !text.is_empty() && !text.starts_with(char::is_control))
    else {
        return;
    };
    // 字符面板在按键过程外插入未标记的文字，原实现不会为这类文字派发提交事件。
    if !marked && !in_key {
        WINDOWS.with_borrow(|windows| {
            if let Some((_, _, proxy)) = windows.iter().find(|(address, window, _)| {
                *address == this as usize && window.strong_count() != 0
            }) {
                let _ = proxy.send_event(UserEvent::NativeText(text));
            }
        });
    }
    if marked && in_key {
        COMMITTED.set(true);
    } else if marked {
        // SAFETY: `this` 是有效的内容视图，`unmarkText` 是 `NSTextInputClient` 的方法。
        unsafe {
            let _: () = msg_send![this, unmarkText];
        }
    }
}

/// 实现 `- doCommandBySelector:`。
///
/// 同一次按键中刚提交标记文本、按键带 `⌘` 或 `⌃` 时，先复位输入状态，使按键作为快捷键派发。
extern "C-unwind" fn do_command(this: *mut AnyObject, cmd: Sel, selector: Sel) {
    let shortcut = KEY_FLAGS
        .get()
        .is_some_and(|flags| flags & SHORTCUT_FLAGS != 0);
    if shortcut && COMMITTED.replace(false) {
        // SAFETY: `this` 是有效的内容视图，`unmarkText` 是 `NSTextInputClient` 的方法。
        unsafe {
            let _: () = msg_send![this, unmarkText];
        }
    }
    (originals().do_command)(this, cmd, selector);
}

/// 返回以输入法直接提交的文字替换后的按键事件 `event`。
///
/// 按下的键产生文字且与输入法提交的文字不同时，`text` 和 `logical_key` 替换为提交的文字；其他
/// 情况原样返回。每次按下都取出保存的文字，不保留到下一次按键。
pub fn with_inserted_text(mut event: KeyEvent) -> KeyEvent {
    if event.state != ElementState::Pressed {
        return event;
    }
    let inserted = INSERTED.with_borrow_mut(Option::take);
    if let Some(inserted) = inserted
        && let Some(text) = &event.text
        && text.as_str() != inserted
        && !inserted.chars().any(char::is_control)
    {
        let text = winit::keyboard::SmolStr::new(inserted);
        event.logical_key = Key::Character(text.clone());
        event.text = Some(text);
    }
    event
}

#[cfg(test)]
mod tests;
