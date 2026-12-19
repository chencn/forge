//! 辅助功能接口中的选中内容：内容视图报告为文本区，向划词、翻译、读屏等工具提供选中的文字及其
//! 范围（`AXSelectedText`、`AXSelectedTextRange`）。
//!
//! 文字由 Winc 自行绘制，`winit` 的内容视图没有实现辅助功能的方法，系统看到的焦点元素是整个窗口。
//! 本模块给内容视图的类添加四个只读的方法；各窗口的选中内容按内容视图分别保存，由应用在选区
//! 变化时更新（见 [`publish_selection`]）。只在主线程访问。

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
    /// 各窗口公开的选中内容，键为内容视图的地址；没有选区的窗口不在其中。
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
        let role = std::mem::transmute::<Object, Imp>(role);
        add_raw_method(class, sel!(accessibilityRole), role, &object);
        let text = std::mem::transmute::<Object, Imp>(selected_text);
        add_raw_method(class, sel!(accessibilitySelectedText), text, &object);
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
    if let Some(name) = ns_string(SELECTED_TEXT_CHANGED) {
        let view = std::ptr::from_ref(view).cast_mut();
        // SAFETY: 在主线程调用；`view` 是窗口仍然持有的内容视图，`name` 在调用期间有效。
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

/// 实现 `- (NSAccessibilityRole)accessibilityRole`：文本区。
extern "C-unwind" fn role(_this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    ns_string(TEXT_AREA_ROLE).map_or(std::ptr::null_mut(), Retained::autorelease_return)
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
