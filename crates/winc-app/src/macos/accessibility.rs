//! 内容视图按窗口公开选中文字及其范围，紧凑按钮获得焦点时提供按钮名称。
//! 各窗口的内容按视图地址分别保存，只在主线程访问。

use std::cell::RefCell;
use std::collections::HashMap;

use objc2::encode::Encode;
use objc2::runtime::Bool;

use super::files::ns_string;
use super::*;

/// 选中文字的取出方式：在系统询问时调用。
pub type SelectedText = Box<dyn Fn() -> String>;

/// 一个窗口中公开的选中内容。
struct Published {
    /// 选中范围的起点和长度（UTF-16 码元）。
    range: (usize, usize),
    /// 取出选中的文字。
    text: SelectedText,
}

thread_local! {
    static CONTROLS: RefCell<HashMap<usize, (&'static str, String)>> = RefCell::default();
    static SELECTIONS: RefCell<HashMap<usize, Published>> = RefCell::default();
}

/// `NSAccessibilityTextAreaRole`（`<AppKit/NSAccessibilityConstants.h>`）。
const TEXT_AREA_ROLE: &str = "AXTextArea";
/// `NSAccessibilitySelectedTextChangedNotification`（`<AppKit/NSAccessibilityConstants.h>`）。
const SELECTED_TEXT_CHANGED: &str = "AXSelectedTextChanged";

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    /// `NSAccessibilityPostNotification`（`<AppKit/NSAccessibility.h>`）。
    fn NSAccessibilityPostNotification(element: *mut AnyObject, notification: *mut AnyObject);
}

type Flag = extern "C-unwind" fn(*mut AnyObject, Sel) -> Bool;
type Object = extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject;
type Range = extern "C-unwind" fn(*mut AnyObject, Sel) -> NSRange;

/// 给窗口内容视图的类添加辅助功能的方法，使选中的文字可以经辅助功能接口读取。
///
/// 类自身已有的方法不替换，各窗口共用同一个类时只添加一次。
pub fn expose_selection(window: &Window) {
    if let Some(view) = ns_view(window) {
        add_methods(view.class());
    }
}

/// 给 `class` 添加辅助功能的方法；类自身已有的方法不替换。
fn add_methods(class: &AnyClass) {
    let types = |ret: String| CString::new(format!("{ret}@:")).expect("类型编码里没有 NUL");
    let object = types("@".to_owned());
    // SAFETY: 各函数的签名与对应编码一致：返回 BOOL、对象或 `NSRange`，参数依次为 self（@）、
    // _cmd（:）；函数指针与 `Imp` 大小相同。方法只添加到内容视图的类，类自身已有时不添加。
    unsafe {
        let flag = std::mem::transmute::<Flag, Imp>(is_element);
        add_raw_method(
            class,
            sel!(isAccessibilityElement),
            flag,
            &types(Bool::ENCODING.to_string()),
        );
        for (selector, method) in [
            (sel!(accessibilityRole), role as Object),
            (sel!(accessibilityLabel), control_label as Object),
            (sel!(accessibilitySelectedText), selected_text as Object),
        ] {
            let implementation = std::mem::transmute::<Object, Imp>(method);
            add_raw_method(class, selector, implementation, &object);
        }
        let range = std::mem::transmute::<Range, Imp>(selected_range);
        let range_types = types(NSRange::ENCODING.to_string());
        add_raw_method(
            class,
            sel!(accessibilitySelectedTextRange),
            range,
            &range_types,
        );
    }
}

/// 公开窗口 `window` 中选中的内容：`selected` 是范围（UTF-16 码元的起点和长度）与取出文字的
/// 方式，没有选区时为 `None`。公开之后通知辅助功能接口选中的文字已改变。
pub fn publish_selection(window: &Window, selected: Option<((usize, usize), SelectedText)>) {
    let Some(view) = ns_view(window) else {
        return;
    };
    store(std::ptr::from_ref(view) as usize, selected);
    notify(view, SELECTED_TEXT_CHANGED);
}

/// 紧凑按钮或画布获得或失去焦点时更新窗口公开的角色与名称。
pub(crate) fn publish_page_control(window: &Window, control: Option<(&'static str, &str)>) {
    let Some(view) = ns_view(window) else { return };
    let key = std::ptr::from_ref(view) as usize;
    let changed = CONTROLS.with_borrow_mut(|all| {
        if all.get(&key).map(|(role, label)| (*role, label.as_str())) == control {
            return false;
        }
        if let Some((role, label)) = control {
            all.insert(key, (role, label.to_owned()));
        } else {
            all.remove(&key);
        }
        true
    });
    if changed {
        notify(view, "AXFocusedUIElementChanged");
    }
}

fn notify(view: &AnyObject, notification: &str) {
    if let Some(name) = ns_string(notification) {
        let view = std::ptr::from_ref(view).cast_mut();
        // SAFETY: 在主线程调用，`view` 是窗口仍然持有的内容视图，`name` 在调用期间有效。
        unsafe { NSAccessibilityPostNotification(view, Retained::as_ptr(&name).cast_mut()) };
    }
}

/// 保存地址为 `key` 的内容视图公开的选中内容；`selected` 为 `None` 时移除。
fn store(key: usize, selected: Option<((usize, usize), SelectedText)>) {
    SELECTIONS.with_borrow_mut(|all| match selected {
        Some((range, text)) => {
            all.insert(key, Published { range, text });
        }
        None => {
            all.remove(&key);
        }
    });
}

/// 实现 `- (BOOL)isAccessibilityElement`：内容视图是辅助功能元素。
extern "C-unwind" fn is_element(_this: *mut AnyObject, _cmd: Sel) -> Bool {
    Bool::YES
}

/// 返回当前焦点元素的角色。
extern "C-unwind" fn role(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let control = CONTROLS.with_borrow(|all| all.get(&(this as usize)).map(|(role, _)| *role));
    ns_string(control.unwrap_or(TEXT_AREA_ROLE))
        .map_or(std::ptr::null_mut(), Retained::autorelease_return)
}

extern "C-unwind" fn control_label(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    CONTROLS
        .with_borrow(|all| ns_string(&all.get(&(this as usize))?.1))
        .map_or(std::ptr::null_mut(), Retained::autorelease_return)
}

/// 实现 `- (NSString *)accessibilitySelectedText`：选中的文字；没有选区时为空字符串。
extern "C-unwind" fn selected_text(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let key = this as usize;
    let text = SELECTIONS.with_borrow(|all| all.get(&key).map(|p| (p.text)()));
    let text = ns_string(text.as_deref().unwrap_or_default());
    text.map_or(std::ptr::null_mut(), Retained::autorelease_return)
}

/// 实现 `- (NSRange)accessibilitySelectedTextRange`：选中的范围；没有选区时为空范围。
extern "C-unwind" fn selected_range(this: *mut AnyObject, _cmd: Sel) -> NSRange {
    let key = this as usize;
    let (location, length) =
        SELECTIONS.with_borrow(|all| all.get(&key).map_or((0, 0), |p| p.range));
    NSRange { location, length }
}

#[cfg(test)]
mod tests;
