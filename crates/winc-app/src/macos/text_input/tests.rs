//! `text_input` 的测试：在模拟内容视图的类上替换方法，核对输入法在按键以外提交后复位输入状态、
//! 按键中提交后只有带 `⌘` 或 `⌃` 的按键复位，以及发出的 `AppKit` 消息与声明一致。

use objc2::encode::Encode;
use objc2::rc::autoreleasepool;
use objc2::runtime::ClassBuilder;

use super::*;
use crate::macos::files::ns_string;
use crate::macos::tests::method_encoding;

thread_local! {
    /// 模拟视图是否有标记文本。
    static MARKED: Cell<bool> = const { Cell::new(false) };
    /// 模拟视图依次收到的消息。
    static LOG: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

extern "C-unwind" fn has_marked_text(_: *mut AnyObject, _: Sel) -> Bool {
    Bool::new(MARKED.get())
}

extern "C-unwind" fn unmark_text(_: *mut AnyObject, _: Sel) {
    MARKED.set(false);
    LOG.with_borrow_mut(|log| log.push("unmark"));
}

extern "C-unwind" fn record_insert(_: *mut AnyObject, _: Sel, _: *mut AnyObject, _: NSRange) {
    LOG.with_borrow_mut(|log| log.push("insert"));
}

extern "C-unwind" fn record_command(_: *mut AnyObject, _: Sel, _: Sel) {
    LOG.with_borrow_mut(|log| log.push("command"));
}

/// 模拟内容视图处理按键：有标记文本时输入法先提交，再请应用执行按键对应的命令。
extern "C-unwind" fn interpret_key(this: *mut AnyObject, _: Sel, _: *mut AnyObject) {
    let text = ns_string("你").unwrap();
    let range = NSRange {
        location: usize::MAX,
        length: 0,
    };
    // SAFETY: `this` 是模拟视图，两个方法均已添加，参数类型与添加时的声明一致。
    unsafe {
        if MARKED.get() {
            let _: () = msg_send![this, insertText: &*text, replacementRange: range];
        }
        let _: () = msg_send![this, doCommandBySelector: sel!(noop:)];
    }
    LOG.with_borrow_mut(|log| log.push("key"));
}

/// 两个测试共用同一类，输入法方法只替换一次。
fn probe_view() -> (Retained<AnyObject>, Rc<InputContext>) {
    static CLASS: std::sync::LazyLock<&AnyClass> = std::sync::LazyLock::new(build_probe);
    // SAFETY: 模拟视图的 new 返回持有的新实例。
    let view: Retained<AnyObject> = unsafe { msg_send![*CLASS, new] };
    let context = register(&view, &view, None);
    (view, context)
}

fn build_probe() -> &'static AnyClass {
    extern "C-unwind" fn no_selection(_: *mut AnyObject, _: Sel) -> NSRange {
        NSRange {
            location: isize::MAX as usize,
            length: 0,
        }
    }
    extern "C-unwind" fn no_text(
        _: *mut AnyObject,
        _: Sel,
        _: NSRange,
        _: *mut NSRange,
    ) -> *mut AnyObject {
        std::ptr::null_mut()
    }
    extern "C-unwind" fn no_rect(_: *mut AnyObject, _: Sel, _: NSRange, _: *mut NSRange) -> CGRect {
        CGRect::ZERO
    }
    let mut builder = ClassBuilder::new(c"WincTextInputProbe", class!(NSObject)).unwrap();
    type Flag = extern "C-unwind" fn(*mut AnyObject, Sel) -> Bool;
    type Plain = extern "C-unwind" fn(*mut AnyObject, Sel);
    // SAFETY: 每个函数的参数依次为 self、_cmd 与方法的其余参数，返回类型与声明一致。
    unsafe {
        builder.add_method(sel!(selectedRange), no_selection as SelectedRange);
        builder.add_method(
            sel!(firstRectForCharacterRange:actualRange:),
            no_rect as FirstRect,
        );
        builder.add_method(
            sel!(attributedSubstringForProposedRange:actualRange:),
            no_text as Substring,
        );
        builder.add_method(sel!(hasMarkedText), has_marked_text as Flag);
        builder.add_method(sel!(unmarkText), unmark_text as Plain);
        builder.add_method(
            sel!(insertText:replacementRange:),
            record_insert as InsertText,
        );
        builder.add_method(sel!(doCommandBySelector:), record_command as DoCommand);
        builder.add_method(sel!(keyDown:), interpret_key as KeyDown);
    }
    builder.register()
}

/// 创建修饰键为 `flags` 的按下事件。
fn key_event(flags: usize) -> Retained<AnyObject> {
    let text = ns_string("s").unwrap();
    // SAFETY: 公开的类方法，参数类型与声明一致；返回自动释放的对象，`Retained::retain` 持有。
    unsafe {
        let event: *mut AnyObject = msg_send![
            class!(NSEvent),
            keyEventWithType: KEY_DOWN,
            location: CGPoint::new(0.0, 0.0),
            modifierFlags: flags,
            timestamp: 0.0_f64,
            windowNumber: 0_isize,
            context: std::ptr::null_mut::<AnyObject>(),
            characters: &*text,
            charactersIgnoringModifiers: &*text,
            isARepeat: Bool::NO,
            keyCode: 1_u16
        ];
        Retained::retain(event).unwrap()
    }
}

/// `NSEventTypeKeyDown`（`<AppKit/NSEvent.h>`）。
const KEY_DOWN: usize = 10;

#[test]
fn commits_reset_the_input_state_for_the_next_key() {
    // 发出和替换的消息与 `AppKit` 中的声明一致。
    let bool = Bool::ENCODING.to_string();
    let range = NSRange::ENCODING.to_string();
    let cases = [
        (c"NSEvent", sel!(modifierFlags), "Q@:".to_owned()),
        (c"NSResponder", sel!(keyDown:), "v@:@".to_owned()),
        (
            c"NSResponder",
            sel!(doCommandBySelector:),
            "v@::".to_owned(),
        ),
        (c"NSTextView", sel!(selectedRange), format!("{range}@:")),
        (
            c"NSTextView",
            sel!(attributedSubstringForProposedRange:actualRange:),
            format!("@@:{range}^{range}"),
        ),
        (c"NSTextView", sel!(hasMarkedText), format!("{bool}@:")),
        (c"NSTextView", sel!(unmarkText), "v@:".to_owned()),
        (
            c"NSTextView",
            sel!(insertText:replacementRange:),
            format!("v@:@{range}"),
        ),
    ];
    for (class, selector, encoding) in cases {
        assert_eq!(method_encoding(class, selector, true), encoding);
    }

    autoreleasepool(|_| {
        let (view, _context) = probe_view();
        let view = Retained::as_ptr(&view).cast_mut();
        let run = |marked: bool, act: &dyn Fn()| {
            MARKED.set(marked);
            LOG.with_borrow_mut(Vec::clear);
            act();
            LOG.with_borrow_mut(std::mem::take)
        };
        let press = |flags: usize| {
            let event = key_event(flags);
            // SAFETY: `view` 是模拟视图，`keyDown:` 已替换，参数是有效的 NSEvent。
            unsafe {
                let _: () = msg_send![view, keyDown: &*event];
            }
        };

        // 按键以外提交（点选候选词、离开窗口）：提交后复位，下一次按键照常派发。
        let commit = || {
            let text = ns_string("你").unwrap();
            let range = NSRange {
                location: usize::MAX,
                length: 0,
            };
            // SAFETY: `view` 是模拟视图，`insertText:replacementRange:` 已替换。
            unsafe {
                let _: () = msg_send![view, insertText: &*text, replacementRange: range];
            }
        };
        assert_eq!(run(true, &commit), ["insert", "unmark"]);

        // 组字时按 `⌘S`：提交后先复位，按键作为快捷键派发。
        let command = 1 << 20;
        assert_eq!(
            run(true, &|| press(command)),
            ["insert", "unmark", "command", "key"]
        );
        // 组字时按回车：回车用于确认提交，不复位。
        assert_eq!(run(true, &|| press(0)), ["insert", "command", "key"]);
        // 没有组字时按 `⌘S`：没有提交，不复位。
        assert_eq!(run(false, &|| press(command)), ["command", "key"]);
    });
}

#[test]
fn input_method_reads_the_previous_quote_by_utf16_offset() {
    autoreleasepool(|_| {
        let (view, context) = probe_view();
        let text = Rope::from_str("文😀“后");
        context.update(Some((&text, Selection::point(3))));
        // SAFETY: 模拟视图实现了 NSTextInputClient 的查询方法。actual 在调用期间可写，
        // 返回的属性字符串及其文字在自动释放池内读取。
        unsafe {
            let selected = || -> NSRange { msg_send![&*view, selectedRange] };
            let caret = selected();
            assert_eq!(caret.location, 4);
            let mut actual = caret;
            // 从代理对中间开始查询，实际范围应包含完整字符和紧邻光标的引号。
            let request = NSRange {
                location: caret.location - 2,
                length: 2,
            };
            let substring = |actual: *mut NSRange| -> *mut AnyObject {
                msg_send![&*view, attributedSubstringForProposedRange: request, actualRange: actual]
            };
            let result = substring(&raw mut actual);
            assert!(!result.is_null());
            let string: *mut AnyObject = msg_send![result, string];
            assert_eq!(
                rust_string(string.as_ref().unwrap()).as_deref(),
                Some("😀“")
            );
            assert_eq!((actual.location, actual.length), (1, 3));
            context.update(None);
            assert_eq!(selected().location, isize::MAX as usize);
            assert!(substring(std::ptr::null_mut()).is_null());
        }
    });
}
