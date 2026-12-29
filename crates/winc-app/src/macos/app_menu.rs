//! 挂在 `winit` 应用委托上的扩展：⌘Q 的拦截、应用菜单中的「设置…」和应用名、菜单项的动作方法，
//! 以及录制按键期间暂停菜单项的快捷键。
//!
//! 这些方法通过 Objective-C 运行时（`class_addMethod`）添加到 `winit` 的应用委托类上，不替换
//! 已有的实现；找不到委托类时，各功能保持系统或键盘事件的默认行为。

use objc2::Encode;
use objc2::runtime::Bool;

use super::files::{ns_string, rust_string};
use super::*;
use crate::cli::Target;

/// ⌘Q 时调用的回调，返回是否允许立即退出；只在主线程上设置和调用。
type QuitHandler = Box<dyn Fn() -> bool + Send + Sync>;

static QUIT_HANDLER: OnceLock<QuitHandler> = OnceLock::new();

/// 拦截 ⌘Q（和程序坞中的「退出」）：`allow` 返回 `false` 时取消本次退出。
///
/// 必须在事件循环开始之后（`winit` 已设置应用委托）调用；只有第一次调用生效，之后的调用被忽略。
pub fn intercept_quit(allow: impl Fn() -> bool + Send + Sync + 'static) {
    if QUIT_HANDLER.set(Box::new(allow)).is_err() {
        return;
    }

    /// 实现 `- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)sender`：
    /// 退出前询问是否允许退出。
    extern "C-unwind" fn should_terminate(
        _this: *mut AnyObject,
        _cmd: Sel,
        _app: *mut AnyObject,
    ) -> usize {
        // NSTerminateCancel = 0，NSTerminateNow = 1。
        let allow = QUIT_HANDLER.get().is_none_or(|allow| allow());
        usize::from(allow)
    }

    // 委托类在事件循环开始后才注册；找不到时（例如 `winit` 修改了类名），⌘Q 保持系统的默认行为。
    if let Some(delegate) = AnyClass::get(DELEGATE) {
        add_should_terminate(delegate, should_terminate);
    }
}

/// `winit` 的应用委托类名，已对照 `winit` 0.30.13 的源码确认；升级 `winit` 后需要确认类名未变。
pub(super) const DELEGATE: &CStr = c"WinitApplicationDelegate";

type ShouldTerminate = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize;

/// 给 `class` 添加 `applicationShouldTerminate:` 方法，返回是否添加成功；类已有该方法时不做
/// 任何事并返回 `false`。
fn add_should_terminate(class: &AnyClass, imp: ShouldTerminate) -> bool {
    // SAFETY: `ShouldTerminate` 与 `Imp`（`unsafe extern "C-unwind" fn()`）都是函数指针，
    // 两者大小相同，`transmute` 成立。传入的类型编码 `Q@:@` 与实际签名一致：返回 NSUInteger（Q），
    // 参数依次为 self（@）、_cmd（:）和 NSApplication（@）；AppKit 按该编码调用，不会读错参数。
    unsafe {
        let imp = std::mem::transmute::<ShouldTerminate, Imp>(imp);
        add_raw_method(class, sel!(applicationShouldTerminate:), imp, c"Q@:@")
    }
}

/// 菜单项的快捷键按键位表显示和触发，不由系统按键盘布局改写。
///
/// 系统默认把当前布局上不便输入的键换成别的键（`⌘\` 可能换成 `⌘,`），换出的键会与键位表中的
/// 其他快捷键重合。系统只在启动时询问一次，必须在事件循环开始运行之前调用。
pub fn keep_key_equivalents() {
    /// 实现 `- (BOOL)applicationShouldAutomaticallyLocalizeKeyEquivalents:(NSApplication *)app`。
    extern "C-unwind" fn should_localize(
        _this: *mut AnyObject,
        _cmd: Sel,
        _app: *mut AnyObject,
    ) -> Bool {
        Bool::NO
    }

    let Some(delegate) = AnyClass::get(DELEGATE) else {
        return;
    };
    let types = CString::new(format!("{}@:@", Bool::ENCODING)).expect("类型编码中没有 NUL");
    type ShouldLocalize = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> Bool;
    // SAFETY: `ShouldLocalize` 与 `Imp` 都是函数指针，大小相同，`transmute` 成立。类型编码与
    // 实际签名一致：返回 BOOL，参数依次为 self（@）、_cmd（:）和 NSApplication（@）。
    unsafe {
        let imp = std::mem::transmute::<ShouldLocalize, Imp>(should_localize);
        let selector = sel!(applicationShouldAutomaticallyLocalizeKeyEquivalents:);
        add_raw_method(delegate, selector, imp, &types);
    }
}

/// 没有可见窗口时点击程序坞中的图标调用的回调；只在主线程上设置和调用。
type ReopenHandler = Box<dyn Fn() + Send + Sync>;

static REOPEN_HANDLER: OnceLock<ReopenHandler> = OnceLock::new();

/// 应用没有可见窗口时（窗口已关闭，应用仍留在程序坞中），点击程序坞中的图标或在系统文件
/// 管理器中再次打开 winc，调用 `reopen`。
///
/// 必须在事件循环开始之后（`winit` 已设置应用委托）调用；只有第一次调用生效。
pub fn on_reopen(reopen: impl Fn() + Send + Sync + 'static) {
    if REOPEN_HANDLER.set(Box::new(reopen)).is_err() {
        return;
    }

    /// 实现 `- (BOOL)applicationShouldHandleReopen:(NSApplication *)sender
    /// hasVisibleWindows:(BOOL)flag`：没有可见窗口时点击图标，由系统调用。
    extern "C-unwind" fn should_reopen(
        _this: *mut AnyObject,
        _cmd: Sel,
        _app: *mut AnyObject,
        visible: Bool,
    ) -> Bool {
        if !visible.as_bool()
            && let Some(reopen) = REOPEN_HANDLER.get()
        {
            reopen();
        }
        // 返回 YES：其余情况（例如窗口最小化到程序坞中）交给系统的默认处理。
        Bool::YES
    }

    if let Some(delegate) = AnyClass::get(DELEGATE) {
        add_should_reopen(delegate, should_reopen);
    }
}

type ShouldReopen = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, Bool) -> Bool;

/// 给 `class` 添加 `applicationShouldHandleReopen:hasVisibleWindows:` 方法，返回是否添加成功；
/// 类已有该方法时不做任何事并返回 `false`。
fn add_should_reopen(class: &AnyClass, imp: ShouldReopen) -> bool {
    // BOOL 的类型编码随架构不同（arm64 上是 `B`，x86_64 上是 `c`），按 `Bool::ENCODING` 拼出。
    let types = CString::new(format!("{0}@:@{0}", Bool::ENCODING)).expect("类型编码中没有 NUL");
    // SAFETY: `ShouldReopen` 与 `Imp` 都是函数指针，大小相同，`transmute` 成立。类型编码与
    // 实际签名一致：返回 BOOL，参数依次为 self（@）、_cmd（:）、NSApplication（@）和 BOOL；
    // AppKit 按该编码调用，不会读错参数。
    unsafe {
        let imp = std::mem::transmute::<ShouldReopen, Imp>(imp);
        add_raw_method(
            class,
            sel!(applicationShouldHandleReopen:hasVisibleWindows:),
            imp,
            &types,
        )
    }
}

/// 系统交来要打开的文件和目录时调用的回调；只在主线程上设置和调用。
type OpenHandler = Box<dyn Fn(Vec<Target>) + Send + Sync>;

static OPEN_HANDLER: OnceLock<OpenHandler> = OnceLock::new();

/// 文件或目录拖到程序坞的图标上、在文件管理器里用「打开方式 → winc」或「服务 → 在 Winc 中
/// 打开」打开，或打开 `forge://file/…` 链接时，以要打开的目标调用 `open`
/// （`application:openURLs:`、`openInWinc:userData:error:`）；winc 还没运行时，系统先启动它再交来。
///
/// 必须在 `winit` 建好事件循环（已设置应用委托）之后、开始运行之前调用：启动时交来的那一批在
/// `applicationDidFinishLaunching:` 之前就到了。只有第一次调用生效。
pub fn on_open_files(open: impl Fn(Vec<Target>) + Send + Sync + 'static) {
    if OPEN_HANDLER.set(Box::new(open)).is_err() {
        return;
    }

    if let Some(delegate) = AnyClass::get(DELEGATE) {
        add_open_urls(delegate, open_urls);
        if add_open_service(delegate, open_service) {
            provide_services();
        }
    }
}

/// 实现 `- (void)application:(NSApplication *)app openURLs:(NSArray<NSURL *> *)urls`：系统交来
/// 要打开的文件和 `forge://` 链接（见 [`crate::cli::link`]），其他网址跳过。
extern "C-unwind" fn open_urls(
    _this: *mut AnyObject,
    _cmd: Sel,
    _app: *mut AnyObject,
    urls: *mut AnyObject,
) {
    // SAFETY: `urls` 由 AppKit 传入，在整个调用期间有效（所有权归自动释放池），可为空；不为空时
    // 是元素均为 NSURL 的 NSArray，满足 `url_targets` 的要求。
    let targets = unsafe {
        urls.as_ref()
            .map(|urls| url_targets(urls))
            .unwrap_or_default()
    };
    open_targets(targets);
}

/// 把要打开的目标交给 [`on_open_files`] 登记的回调；没有目标时不调用。
fn open_targets(targets: Vec<Target>) {
    if let Some(open) = OPEN_HANDLER.get().filter(|_| !targets.is_empty()) {
        open(targets);
    }
}

/// 不带行号的一项目标。
fn whole(path: PathBuf) -> Target {
    Target::path(path)
}

/// 取出 NSURL 数组中的文件和 `forge://` 链接，跳过其他网址。
///
/// # Safety
///
/// `urls` 必须是元素均为 NSURL 的有效 NSArray，且在调用期间有效。
unsafe fn url_targets(urls: &AnyObject) -> Vec<Target> {
    // SAFETY: 由调用方保证 `urls` 是有效的 NSArray；`count` 与 `objectAtIndex:` 是 NSArray 的
    // 公开方法，下标小于 `count`；元素是 NSURL，由数组持有，在本次调用内有效，判空后使用；
    // `absoluteString` 返回 NSURL 持有的 NSString 或 nil，判空后立即拷贝。
    unsafe {
        let count: usize = msg_send![urls, count];
        (0..count)
            .filter_map(|i| {
                let url: *mut AnyObject = msg_send![urls, objectAtIndex: i];
                let url = url.as_ref()?;
                if let Some(path) = super::files::url_path(url) {
                    return Some(whole(path));
                }
                let text: *mut AnyObject = msg_send![url, absoluteString];
                crate::cli::link(&rust_string(text.as_ref()?)?)
            })
            .collect()
    }
}

/// 取出 NSURL 数组中的文件路径，跳过不是文件 URL 的元素。
///
/// # Safety
///
/// `urls` 必须是元素均为 NSURL 的有效 NSArray，且在调用期间有效。
unsafe fn file_paths(urls: &AnyObject) -> Vec<PathBuf> {
    // SAFETY: 由调用方保证 `urls` 是有效的 NSArray；`count` 与 `objectAtIndex:` 是 NSArray 的
    // 公开方法，下标小于 `count`；元素是 NSURL，由数组持有，在本次调用内有效，判空后再转路径。
    unsafe {
        let count: usize = msg_send![urls, count];
        (0..count)
            .filter_map(|i| {
                let url: *mut AnyObject = msg_send![urls, objectAtIndex: i];
                super::files::url_path(url.as_ref()?)
            })
            .collect()
    }
}

/// 实现 `- (void)openInWinc:(NSPasteboard *)pasteboard userData:(NSString *)userData
/// error:(NSString **)error`：访达「服务」菜单中的「在 Winc 中打开」（声明见 `Info.plist` 的
/// `NSServices`）。
///
/// 只读取剪贴板中的文件 URL；没有文件时不做任何事，也不报告错误。
extern "C-unwind" fn open_service(
    _this: *mut AnyObject,
    _cmd: Sel,
    pasteboard: *mut AnyObject,
    _user_data: *mut AnyObject,
    _error: *mut *mut AnyObject,
) {
    // SAFETY: `pasteboard` 由系统传入，在整个调用期间有效，可为空，判空后使用。
    let paths = unsafe {
        pasteboard
            .as_ref()
            .map(|p| service_paths(p))
            .unwrap_or_default()
    };
    open_targets(paths.into_iter().map(whole).collect());
}

/// 读出服务剪贴板中的文件路径。
///
/// # Safety
///
/// `pasteboard` 必须是有效的 NSPasteboard，且在调用期间有效。
unsafe fn service_paths(pasteboard: &AnyObject) -> Vec<PathBuf> {
    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        static NSPasteboardURLReadingFileURLsOnlyKey: &'static AnyObject;
    }

    // SAFETY: 由调用方保证 `pasteboard` 有效。`arrayWithObject:`、`numberWithBool:`、
    // `dictionaryWithObject:forKey:` 和 `readObjectsForClasses:options:` 是公开 API，返回自动释放的
    // 对象或 nil，判空后在本块内使用；`NSPasteboardURLReadingFileURLsOnlyKey` 是 AppKit 导出的常量
    // 字符串，一直有效，选项限定只读取文件 URL，数组元素均为 NSURL，满足 `file_paths`。
    unsafe {
        let classes: *mut AnyObject = msg_send![class!(NSArray), arrayWithObject: class!(NSURL)];
        let yes: *mut AnyObject = msg_send![class!(NSNumber), numberWithBool: Bool::YES];
        let options: *mut AnyObject = msg_send![
            class!(NSDictionary),
            dictionaryWithObject: yes,
            forKey: NSPasteboardURLReadingFileURLsOnlyKey
        ];
        let urls: *mut AnyObject =
            msg_send![pasteboard, readObjectsForClasses: classes, options: options];
        urls.as_ref()
            .map(|urls| file_paths(urls))
            .unwrap_or_default()
    }
}

type OpenService =
    extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut *mut AnyObject);

/// 给 `class` 添加 `openInWinc:userData:error:` 方法，返回是否添加成功；类已有该方法时不做
/// 任何事并返回 `false`。
fn add_open_service(class: &AnyClass, imp: OpenService) -> bool {
    // SAFETY: `OpenService` 与 `Imp` 都是函数指针，大小相同，`transmute` 成立。类型编码
    // `v@:@@^@` 与实际签名一致：返回 void（v），参数依次为 self（@）、_cmd（:）、
    // NSPasteboard（@）、NSString（@）和指向 NSString 指针的指针（^@）；系统按该编码调用，
    // 不会读错参数。
    unsafe {
        let imp = std::mem::transmute::<OpenService, Imp>(imp);
        add_raw_method(class, sel!(openInWinc:userData:error:), imp, c"v@:@@^@")
    }
}

/// 把应用委托设为服务提供者，接收「服务」菜单交来的请求；取不到应用或委托时不设置。
fn provide_services() {
    // SAFETY: `sharedApplication`、`delegate` 和 `setServicesProvider:` 是公开 API，在主线程
    // 调用；委托由 `winit` 创建并在应用运行期间一直存在，判空后传入，AppKit 不取得其所有权。
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let Some(app) = app.as_ref() else {
            return;
        };
        let delegate: *mut AnyObject = msg_send![app, delegate];
        if let Some(delegate) = delegate.as_ref() {
            let () = msg_send![app, setServicesProvider: delegate];
        }
    }
}

type OpenUrls = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject);

/// 给 `class` 添加 `application:openURLs:` 方法，返回是否添加成功；类已有该方法时不做任何事
/// 并返回 `false`。
fn add_open_urls(class: &AnyClass, imp: OpenUrls) -> bool {
    // SAFETY: `OpenUrls` 与 `Imp` 都是函数指针，大小相同，`transmute` 成立。类型编码
    // `v@:@@` 与实际签名一致：返回 void（v），参数依次为 self（@）、_cmd（:）、NSApplication（@）
    // 和 NSArray（@）；AppKit 按该编码调用，不会读错参数。
    unsafe {
        let imp = std::mem::transmute::<OpenUrls, Imp>(imp);
        add_raw_method(class, sel!(application:openURLs:), imp, c"v@:@@")
    }
}

/// 创建绑定到系统字符面板动作的菜单项（放在命令菜单「编辑」的末尾）。
pub(super) fn character_palette_item() -> Option<Retained<AnyObject>> {
    let title = ns_string(winc_i18n::t!("menu-emoji-symbols"))?;
    let key = ns_string(" ")?;
    // SAFETY: 在独立的 NSMenuItem 上调用公开的初始化和修饰键设置方法，字符串在调用期间有效。
    unsafe {
        let item: objc2::rc::Allocated<AnyObject> = msg_send![class!(NSMenuItem), alloc];
        let item: Option<Retained<AnyObject>> = msg_send![
            item,
            initWithTitle: &*title,
            action: sel!(orderFrontCharacterPalette:),
            keyEquivalent: &*key
        ];
        let item = item?;
        let mask = super::dialogs::MOD_COMMAND | super::dialogs::MOD_CONTROL;
        let () = msg_send![&*item, setKeyEquivalentModifierMask: mask];
        Some(item)
    }
}

/// 菜单栏「设置…」被选中时调用的回调；只在主线程上设置和调用。
type SettingsHandler = Box<dyn Fn() + Send + Sync>;

static SETTINGS_HANDLER: OnceLock<SettingsHandler> = OnceLock::new();

/// 在应用菜单（菜单栏上的「Winc」）中添加一项「设置…  ⌘,」，放在「关于」下面，选中时调用 `open`；
/// 同时把 `winit` 建的各项换成界面语言的标题（见 [`localize_app_menu`]）。
///
/// 必须在事件循环开始之后（`winit` 已建好菜单和应用委托）调用；只有第一次调用生效。菜单项绑定
/// `⌘,` 后，该按键先被菜单处理，不再作为键盘事件送到窗口，因此只由本函数注册的回调处理。
pub fn add_settings_menu(open: impl Fn() + Send + Sync + 'static) {
    if SETTINGS_HANDLER.set(Box::new(open)).is_err() {
        return;
    }

    /// 实现 `- (void)wincOpenSettings:(id)sender`：菜单项「设置…」的动作。
    extern "C-unwind" fn open_settings(_this: *mut AnyObject, _cmd: Sel, _sender: *mut AnyObject) {
        if let Some(open) = SETTINGS_HANDLER.get() {
            open();
        }
    }

    // 找不到委托类（例如 `winit` 修改了类名）时不添加菜单项，⌘, 退回由键盘事件处理。
    let Some(delegate) = AnyClass::get(DELEGATE) else {
        return;
    };
    add_method(delegate, SETTINGS_ACTION, open_settings);

    // SAFETY: 用到的 `NSApplication`、`NSMenu`、`NSMenuItem`、`NSString` 是公开 API，只在主线程调用
    // （AppKit 的线程要求）。指针先判空再使用；取出的 `app`、`main_menu`、`app_item`、`app_menu`
    // 由 AppKit 持有，调用内有效。标题由 `ns_string` 创建并持有到块末尾；`c","` 以 NUL 结尾。菜单项
    // `alloc` 后 +1，与 `separatorItem`（自动释放）加入后都由菜单持有，`release` 抵消。
    unsafe {
        let selector = sel!(wincOpenSettings:);
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let Some(app) = app.as_ref() else {
            return;
        };
        let target: *mut AnyObject = msg_send![app, delegate];
        let main_menu: *mut AnyObject = msg_send![app, mainMenu];
        let Some(main_menu) = main_menu.as_ref() else {
            return;
        };
        let app_item: *mut AnyObject = msg_send![main_menu, itemAtIndex: 0isize];
        let Some(app_item) = app_item.as_ref() else {
            return;
        };
        let app_menu: *mut AnyObject = msg_send![app_item, submenu];
        let Some(app_menu) = app_menu.as_ref() else {
            return;
        };
        localize_app_menu(app_menu);

        let Some(title) = ns_string(winc_i18n::t!("menu-settings")) else {
            return;
        };
        let key: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: c",".as_ptr()];
        let item: *mut AnyObject = msg_send![class!(NSMenuItem), alloc];
        let item: *mut AnyObject = msg_send![
            item,
            initWithTitle: &*title,
            action: selector,
            keyEquivalent: key
        ];
        let Some(item) = item.as_ref() else {
            return;
        };
        let () = msg_send![item, setTarget: target];

        // 「关于」是第 0 项，其后是分隔线。「设置…」插在分隔线之后（下标 2），其后再插一条分隔线：
        // 关于 | 分隔线 | 设置… | 分隔线 | `winit` 菜单原有的其余项。下标超出项数时 `AppKit` 会抛出
        // 异常，因此取项数与 2 中的较小值作为插入下标（仅兜底）。
        let count: isize = msg_send![app_menu, numberOfItems];
        let index = count.min(2);
        let separator: *mut AnyObject = msg_send![class!(NSMenuItem), separatorItem];
        let () = msg_send![app_menu, insertItem: item, atIndex: index];
        if let Some(separator) = separator.as_ref() {
            let () = msg_send![app_menu, insertItem: separator, atIndex: index + 1];
        }
        let () = msg_send![item, release];
    }
}

/// 菜单项「设置…」的动作名，添加在 `winit` 的应用委托上。
const SETTINGS_ACTION: &CStr = c"wincOpenSettings:";

/// 菜单栏「安装 winc 命令…」被选中时调用的回调；只在主线程上设置和调用。
type InstallCommandHandler = Box<dyn Fn() + Send + Sync>;

static INSTALL_COMMAND_HANDLER: OnceLock<InstallCommandHandler> = OnceLock::new();

/// 菜单项「安装 winc 命令…」的动作名，添加在 `winit` 的应用委托上。
const INSTALL_COMMAND_ACTION: &CStr = c"wincInstallCommand:";

/// 在应用菜单的「设置…」下面添加一项「安装 winc 命令…」，选中时调用 `install`。
///
/// 只在用户选择时安装，与命令面板中的同名命令相同；启动时不自动安装。必须在
/// [`add_settings_menu`] 之后调用：找不到「设置…」时不添加。只有第一次调用生效。
pub fn add_install_command_menu(install: impl Fn() + Send + Sync + 'static) {
    if INSTALL_COMMAND_HANDLER.set(Box::new(install)).is_err() {
        return;
    }

    /// 实现 `- (void)wincInstallCommand:(id)sender`：菜单项「安装 winc 命令…」的动作。
    extern "C-unwind" fn install_command(
        _this: *mut AnyObject,
        _cmd: Sel,
        _sender: *mut AnyObject,
    ) {
        if let Some(install) = INSTALL_COMMAND_HANDLER.get() {
            install();
        }
    }

    let Some(delegate) = AnyClass::get(DELEGATE) else {
        return;
    };
    add_method(delegate, INSTALL_COMMAND_ACTION, install_command);

    // SAFETY: 在主线程调用；`app_menu_and_delegate` 返回的菜单和委托由 AppKit 持有，调用内有效，
    // 满足 `insert_install_item` 的要求。
    unsafe {
        if let Some((app_menu, target)) = app_menu_and_delegate() {
            insert_install_item(app_menu, target);
        }
    }
}

/// 返回应用菜单（菜单栏上第一项的子菜单）和应用委托；有一个取不到时返回 `None`。
///
/// # Safety
///
/// 只能在主线程调用；返回的引用由 `AppKit` 持有，只在本次调用所在的事件回调内使用。
unsafe fn app_menu_and_delegate<'a>() -> Option<(&'a AnyObject, &'a AnyObject)> {
    // SAFETY: 由调用方保证在主线程调用。`NSApplication`、`NSMenu`、`NSMenuItem` 是公开 API，
    // 指针先判空再使用。
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let app = app.as_ref()?;
        let delegate: *mut AnyObject = msg_send![app, delegate];
        let main_menu: *mut AnyObject = msg_send![app, mainMenu];
        let app_item: *mut AnyObject = msg_send![main_menu.as_ref()?, itemAtIndex: 0isize];
        let app_menu: *mut AnyObject = msg_send![app_item.as_ref()?, submenu];
        Some((app_menu.as_ref()?, delegate.as_ref()?))
    }
}

/// 菜单栏「更新日志」被选中时调用的回调；只在主线程上设置和调用。
type ReleaseNotesHandler = Box<dyn Fn() + Send + Sync>;

static RELEASE_NOTES_HANDLER: OnceLock<ReleaseNotesHandler> = OnceLock::new();

/// 菜单项「更新日志」的动作名，添加在 `winit` 的应用委托上。
const RELEASE_NOTES_ACTION: &CStr = c"wincReleaseNotes:";

/// 在应用菜单的「关于」下面添加一项「更新日志」，选中时调用 `open`。
///
/// 必须在事件循环开始之后调用；只有第一次调用生效。「检查更新」之后才加入，同样放在「关于」
/// 下面，因此排在本项之前。
pub fn add_release_notes_menu(open: impl Fn() + Send + Sync + 'static) {
    if RELEASE_NOTES_HANDLER.set(Box::new(open)).is_err() {
        return;
    }

    /// 实现 `- (void)wincReleaseNotes:(id)sender`：菜单项「更新日志」的动作。
    extern "C-unwind" fn release_notes(_this: *mut AnyObject, _cmd: Sel, _sender: *mut AnyObject) {
        if let Some(open) = RELEASE_NOTES_HANDLER.get() {
            open();
        }
    }

    let Some(delegate) = AnyClass::get(DELEGATE) else {
        return;
    };
    add_method(delegate, RELEASE_NOTES_ACTION, release_notes);
    let (Some(title), Some(key)) = (
        ns_string(winc_i18n::t!("menu-release-notes")),
        ns_string(""),
    ) else {
        return;
    };
    // SAFETY: 在主线程调用；`app_menu_and_delegate` 返回的菜单和委托由 AppKit 持有，调用内有效。
    // `NSMenu`、`NSMenuItem` 是公开 API；标题和空的快捷键字符串由 `ns_string` 创建并持有到块
    // 末尾。菜单项 `alloc` 后 +1，加入菜单后由菜单持有，`release` 抵消。插入下标不超过项数。
    unsafe {
        let Some((app_menu, target)) = app_menu_and_delegate() else {
            return;
        };
        let item: *mut AnyObject = msg_send![class!(NSMenuItem), alloc];
        let item: *mut AnyObject = msg_send![
            item,
            initWithTitle: &*title,
            action: Sel::register(RELEASE_NOTES_ACTION),
            keyEquivalent: &*key
        ];
        let Some(item) = item.as_ref() else {
            return;
        };
        let () = msg_send![item, setTarget: target];
        // 「关于」是第 0 项，本项紧跟在它后面。
        let count: isize = msg_send![app_menu, numberOfItems];
        let () = msg_send![app_menu, insertItem: item, atIndex: count.min(1)];
        let () = msg_send![item, release];
    }
}

/// 在应用菜单 `app_menu` 中，动作对象为 `target` 的「设置…」下面插入「安装 winc 命令…」，返回
/// 是否插入；找不到「设置…」时不插入。
///
/// # Safety
///
/// 只能在主线程调用；`app_menu` 必须是有效的 `NSMenu`，`target` 必须在菜单存在期间有效。
unsafe fn insert_install_item(app_menu: &AnyObject, target: &AnyObject) -> bool {
    let (Some(title), Some(key)) = (
        ns_string(winc_i18n::t!("menu-install-command")),
        ns_string(""),
    ) else {
        return false;
    };
    // SAFETY: 由调用方保证在主线程调用、`app_menu` 和 `target` 有效。`NSMenu`、`NSMenuItem` 是
    // 公开 API；标题和空的快捷键字符串由 `ns_string` 创建并持有到块末尾。菜单项 `alloc` 后 +1，
    // 加入菜单后由菜单持有，`release` 抵消。插入下标为「设置…」的下标加 1，不超过项数。
    unsafe {
        // 「设置…」的下标；不存在时为 -1。
        let settings: isize = msg_send![
            app_menu,
            indexOfItemWithTarget: target,
            andAction: Sel::register(SETTINGS_ACTION)
        ];
        if settings < 0 {
            return false;
        }
        let item: *mut AnyObject = msg_send![class!(NSMenuItem), alloc];
        let item: *mut AnyObject = msg_send![
            item,
            initWithTitle: &*title,
            action: Sel::register(INSTALL_COMMAND_ACTION),
            keyEquivalent: &*key
        ];
        let Some(item) = item.as_ref() else {
            return false;
        };
        let () = msg_send![item, setTarget: target];
        let () = msg_send![app_menu, insertItem: item, atIndex: settings + 1];
        let () = msg_send![item, release];
        true
    }
}

/// 把应用菜单 `app_menu` 中 `winit` 按英文和进程名建的项（「About winc」「Hide Others」「Quit
/// winc」等）换成界面语言的标题，其中的应用名用显示名（见 [`app_menu_title`]）。
///
/// # Safety
///
/// 只能在主线程调用；`app_menu` 必须是有效的 `NSMenu`。
unsafe fn localize_app_menu(app_menu: &AnyObject) {
    // SAFETY: `NSApplication`、`NSRunningApplication`、`NSMenu`、`NSMenuItem` 是公开 API，由调用方
    // 保证在主线程调用。取出的字符串、菜单和菜单项由 AppKit 持有，判空后在本块内使用；新标题由
    // `ns_string` 创建并持有到 `setTitle:` 之后，菜单项会复制它。
    unsafe {
        let running: *mut AnyObject = msg_send![class!(NSRunningApplication), currentApplication];
        let shared: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let (Some(running), Some(shared)) = (running.as_ref(), shared.as_ref()) else {
            return;
        };
        let name: *mut AnyObject = msg_send![running, localizedName];
        let Some(name) = name.as_ref().and_then(|s| rust_string(s)) else {
            return;
        };
        let services: *mut AnyObject = msg_send![shared, servicesMenu];
        let count: isize = msg_send![app_menu, numberOfItems];
        for index in 0..count {
            let item: *mut AnyObject = msg_send![app_menu, itemAtIndex: index];
            let Some(item) = item.as_ref() else {
                continue;
            };
            let submenu: *mut AnyObject = msg_send![item, submenu];
            let action: Option<Sel> = msg_send![item, action];
            let title = if !submenu.is_null() && submenu == services {
                Some(winc_i18n::t!("menu-services").to_owned())
            } else {
                action.and_then(|action| app_menu_title(action.name().to_str().ok()?, &name))
            };
            if let Some(title) = title.and_then(|t| ns_string(&t)) {
                let () = msg_send![item, setTitle: &*title];
            }
        }
    }
}

/// 按当前界面语言刷新应用菜单（「关于」「检查更新」「更新日志」「设置…」「服务」「隐藏」「退出」等）的标题。
///
/// 只能在主线程调用；找不到应用菜单时不做任何事。
pub fn relocalize_app_menu() {
    // SAFETY: 在主线程调用；`app_menu_and_delegate` 返回的菜单由 AppKit 持有，调用内有效，
    // 满足 `localize_app_menu` 的要求。
    unsafe {
        if let Some((app_menu, _)) = app_menu_and_delegate() {
            localize_app_menu(app_menu);
        }
    }
}

/// 返回应用菜单中动作为 `action`（如 `terminate:`）的项在界面语言中的标题，应用名为 `name`；
/// 不是应用菜单中的可本地化项时返回 `None`。
fn app_menu_title(action: &str, name: &str) -> Option<String> {
    use winc_i18n::t;
    Some(match action {
        "orderFrontStandardAboutPanel:" => t!("menu-about", name = name),
        "wincCheck:" => t!("menu-check-updates").to_owned(),
        "wincReleaseNotes:" => t!("menu-release-notes").to_owned(),
        "wincOpenSettings:" => t!("menu-settings").to_owned(),
        "wincInstallCommand:" => t!("menu-install-command").to_owned(),
        "hide:" => t!("menu-hide", name = name),
        "hideOtherApplications:" => t!("menu-hide-others").to_owned(),
        "unhideAllApplications:" => t!("menu-show-all").to_owned(),
        "terminate:" => t!("menu-quit", name = name),
        _ => return None,
    })
}

/// 暂停期间去掉了快捷键的菜单项：菜单项、原来的按键和修饰键。
type Shortcuts = Vec<(Retained<AnyObject>, Retained<AnyObject>, usize)>;

thread_local! {
    /// 录制按键期间暂时去掉快捷键的菜单项；没有暂停时为空。只在主线程上使用。
    static SUSPENDED: std::cell::RefCell<Shortcuts> = const { std::cell::RefCell::new(Vec::new()) };
}

/// 暂停（`suspend` 为 `true`）或恢复菜单栏中各菜单项的快捷键。
///
/// 菜单项的快捷键（如「设置…」的 ⌘,、「退出」的 ⌘Q）先于窗口收到按键，不会作为键盘事件送到
/// 窗口。录制按键时暂停这些快捷键，按键仍然送到窗口。结束时恢复原样，再按组合键的按键去掉
/// 相应的快捷键（见 [`release_chord_keys`]）。重复暂停或恢复不做任何事。只能在主线程调用。
pub fn suspend_menu_shortcuts(suspend: bool) {
    let resumed = SUSPENDED.with_borrow_mut(|saved| {
        if !suspend {
            let resumed = !saved.is_empty();
            for (item, key, mask) in saved.drain(..) {
                // SAFETY: `item` 是暂停时持有引用的 `NSMenuItem`，`key` 是它原来的按键
                // （`NSString`），两者都仍然有效；在主线程调用公开的 setter。
                unsafe {
                    let () = msg_send![&*item, setKeyEquivalent: &*key];
                    let () = msg_send![&*item, setKeyEquivalentModifierMask: mask];
                }
            }
            return resumed;
        }
        if !saved.is_empty() {
            return false;
        }
        // SAFETY: `sharedApplication`、`mainMenu` 和 `+[NSString string]` 是公开 API，在主线程
        // 调用；返回值先判空再使用，菜单由 `NSApplication` 持有，空字符串是自动释放的常量。
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let Some(app) = app.as_ref() else {
                return false;
            };
            let menu: *mut AnyObject = msg_send![app, mainMenu];
            let empty: *mut AnyObject = msg_send![class!(NSString), string];
            if let (Some(menu), Some(empty)) = (menu.as_ref(), empty.as_ref()) {
                clear_shortcuts(menu, empty, saved);
            }
        }
        false
    });
    if resumed {
        apply_chord_keys();
    }
}

/// 去掉 `menu` 及其各级子菜单中菜单项的快捷键（换成空字符串 `empty`），把菜单项、原来的按键
/// 和修饰键记入 `saved`。
///
/// # Safety
///
/// `menu` 必须是有效的 `NSMenu`，`empty` 必须是有效的 `NSString`，只能在主线程调用。
unsafe fn clear_shortcuts(menu: &AnyObject, empty: &AnyObject, saved: &mut Shortcuts) {
    // SAFETY: 由调用方保证 `menu` 有效、在主线程；用到的都是 `NSMenu`、`NSMenuItem` 的公开方法。
    // 取出的菜单项、子菜单和按键先判空再使用；保存的菜单项和按键由 `Retained` 各持有一个引用，
    // 菜单项换掉按键后原来的字符串仍然有效。
    unsafe {
        let count: isize = msg_send![menu, numberOfItems];
        for i in 0..count {
            let item: *mut AnyObject = msg_send![menu, itemAtIndex: i];
            let Some(item) = Retained::retain(item) else {
                continue;
            };
            let submenu: *mut AnyObject = msg_send![&*item, submenu];
            if let Some(submenu) = submenu.as_ref() {
                clear_shortcuts(submenu, empty, saved);
            }
            let key: *mut AnyObject = msg_send![&*item, keyEquivalent];
            let Some(key) = Retained::retain(key) else {
                continue;
            };
            let length: usize = msg_send![&*key, length];
            if length == 0 {
                continue;
            }
            let mask: usize = msg_send![&*item, keyEquivalentModifierMask];
            let () = msg_send![&*item, setKeyEquivalent: empty];
            saved.push((item, key, mask));
        }
    }
}

thread_local! {
    /// 由键位表处理的按键（`AppKit` 的键字符和修饰键位），以及因此去掉了快捷键的菜单项：
    /// 菜单项、原来的按键和修饰键。只在主线程上使用。
    static CHORD_KEYS: std::cell::RefCell<(Vec<(String, usize)>, Shortcuts)> =
        const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
}

/// 使组合键的按键和用户指定的单段按键 `keys`（见 [`dialogs::key_equivalent`]）送到窗口，由
/// 键位表处理。
///
/// 按键与 `keys` 之一相同的菜单项去掉快捷键，否则「退出」等系统动作会先于键位表中的命令执行。
/// 不再属于 `keys` 的恢复原样。命令菜单的项已将按键交回窗口，保持不变。录制按键期间（见
/// [`suspend_menu_shortcuts`]）只记录 `keys`，结束录制时处理。只能在主线程调用。
pub fn release_chord_keys(keys: &[(String, usize)]) {
    let changed = CHORD_KEYS.with_borrow_mut(|(wanted, _)| {
        if wanted.as_slice() == keys {
            return false;
        }
        *wanted = keys.to_vec();
        true
    });
    if changed && SUSPENDED.with_borrow(Vec::is_empty) {
        apply_chord_keys();
    }
}

/// 按记录的组合键按键重新处理菜单项的快捷键：先恢复之前去掉的，再去掉按键相同的。
fn apply_chord_keys() {
    CHORD_KEYS.with_borrow_mut(|(keys, released)| {
        for (item, key, mask) in released.drain(..) {
            // SAFETY: `item` 是去掉快捷键时持有引用的 `NSMenuItem`，`key` 是它原来的按键
            // （`NSString`），两者都仍然有效。在主线程调用公开的 setter。
            unsafe {
                let () = msg_send![&*item, setKeyEquivalent: &*key];
                let () = msg_send![&*item, setKeyEquivalentModifierMask: mask];
            }
        }
        if keys.is_empty() {
            return;
        }
        // SAFETY: `sharedApplication`、`mainMenu` 和 `+[NSString string]` 是公开 API，在主线程
        // 调用。返回值先判空再使用，菜单由 `NSApplication` 持有，空字符串是自动释放的常量。
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let Some(app) = app.as_ref() else {
                return;
            };
            let menu: *mut AnyObject = msg_send![app, mainMenu];
            let empty: *mut AnyObject = msg_send![class!(NSString), string];
            if let (Some(menu), Some(empty)) = (menu.as_ref(), empty.as_ref()) {
                release_keys(menu, keys, empty, released);
            }
        }
    });
}

/// 去掉 `menu` 及其各级子菜单中按键属于 `keys` 的菜单项的快捷键（换成空字符串 `empty`），把
/// 菜单项、原来的按键和修饰键记入 `saved`。命令菜单的项跳过。
///
/// 菜单项的按键是大写字母时表示带 Shift，按小写字母加 Shift 比较，与 `keys` 的写法一致。带 🌐
/// 的菜单项（系统的窗口平铺项）与 `keys` 不同，保持不变。
///
/// # Safety
///
/// `menu` 必须是有效的 `NSMenu`，`empty` 必须是有效的 `NSString`，只能在主线程调用。
unsafe fn release_keys(
    menu: &AnyObject,
    keys: &[(String, usize)],
    empty: &AnyObject,
    saved: &mut Shortcuts,
) {
    /// `NSEventModifierFlagFunction`：🌐 键。
    const MOD_FUNCTION: usize = 1 << 23;
    const MODIFIERS: usize = dialogs::MOD_SHIFT
        | dialogs::MOD_CONTROL
        | dialogs::MOD_OPTION
        | dialogs::MOD_COMMAND
        | MOD_FUNCTION;
    let command = Sel::register(command_menus::COMMAND_ACTION);
    // SAFETY: 由调用方保证 `menu` 有效、在主线程。用到的都是 `NSMenu`、`NSMenuItem` 的公开方法。
    // 取出的菜单项、子菜单和按键先判空再使用。保存的菜单项和按键由 `Retained` 各持有一个引用，
    // 菜单项换掉按键后原来的字符串仍然有效。
    unsafe {
        let count: isize = msg_send![menu, numberOfItems];
        for i in 0..count {
            let item: *mut AnyObject = msg_send![menu, itemAtIndex: i];
            let Some(item) = Retained::retain(item) else {
                continue;
            };
            let submenu: *mut AnyObject = msg_send![&*item, submenu];
            if let Some(submenu) = submenu.as_ref() {
                release_keys(submenu, keys, empty, saved);
            }
            let action: Option<Sel> = msg_send![&*item, action];
            if action == Some(command) {
                continue;
            }
            let key: *mut AnyObject = msg_send![&*item, keyEquivalent];
            let Some(key) = Retained::retain(key) else {
                continue;
            };
            let Some(text) = rust_string(&key).filter(|text| !text.is_empty()) else {
                continue;
            };
            let mask: usize = msg_send![&*item, keyEquivalentModifierMask];
            let lower = text.to_lowercase();
            let shift = if lower != text { dialogs::MOD_SHIFT } else { 0 };
            if !keys.contains(&(lower, (mask | shift) & MODIFIERS)) {
                continue;
            }
            let () = msg_send![&*item, setKeyEquivalent: empty];
            saved.push((item, key, mask));
        }
    }
}

/// 菜单项动作或委托回调的函数类型，对应 Objective-C 的 `- (void)name:(id)arg`。
pub(super) type Action = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);

/// 给 `class` 添加一个 `- (void)name:(id)arg` 方法，用作菜单项的动作或 `menuNeedsUpdate:`
/// 这样的委托回调；返回是否添加成功，已有同名方法时不做任何事并返回 `false`。
pub(super) fn add_method(class: &AnyClass, name: &CStr, imp: Action) -> bool {
    // SAFETY: `Action` 与 `Imp` 都是函数指针，大小相同，`transmute` 成立。类型编码 `v@:@`
    // 与实际签名一致：返回 void（v），参数依次为 self（@）、_cmd（:）、sender（@）；AppKit
    // 按该编码调用，不会读错参数。
    unsafe {
        let imp = std::mem::transmute::<Action, Imp>(imp);
        add_raw_method(class, Sel::register(name), imp, c"v@:@")
    }
}

/// 返回 `NSApplication` 的委托（`winit` 的 `WinitApplicationDelegate`）；没有委托时返回 `None`。
///
/// 返回的 [`Retained`] 持有一个引用计数，调用方保存它时不依赖事件循环的生命周期。只能在主线程
/// 调用（AppKit 的线程要求）。
pub(super) fn app_delegate() -> Option<Retained<AnyObject>> {
    // SAFETY: `sharedApplication` 和 `delegate` 是公开 API，在主线程调用；两者的返回值在
    // 调用时有效或为空，返回的委托由 `NSApplication` 持有。`Retained::retain` 对空指针返回
    // `None`，对非空指针增加引用计数，之后由 `Retained` 负责释放。
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![app.as_ref()?, delegate];
        Retained::retain(delegate)
    }
}

/// 菜单项被选中时调用的回调，参数是该菜单项的 `tag`；只在主线程上设置和调用。
type MenuHandler = Box<dyn Fn(isize) + Send + Sync>;
static MENU_HANDLER: OnceLock<MenuHandler> = OnceLock::new();

/// 右键菜单项的动作名，添加在 `winit` 的应用委托上。
pub(super) const MENU_ACTION: &CStr = c"wincMenuCommand:";

/// 注册右键菜单的回调：选中一项时以该项的 `tag` 调用 `chosen`。
///
/// 必须在事件循环开始之后调用；只有第一次调用生效。
pub fn on_menu_command(chosen: impl Fn(isize) + Send + Sync + 'static) {
    if MENU_HANDLER.set(Box::new(chosen)).is_err() {
        return;
    }

    /// 实现 `- (void)wincMenuCommand:(NSMenuItem *)sender`：菜单项的动作，`tag` 是菜单项编号。
    extern "C-unwind" fn menu_command(_this: *mut AnyObject, _cmd: Sel, sender: *mut AnyObject) {
        // SAFETY: 发送者是本程序创建的 `NSMenuItem`，由 AppKit 在回调期间持有；`tag` 是其公开
        // 属性，不改变所有权。指针为空时不读取（`as_ref` 返回 `None`）。
        let tag: Option<isize> = unsafe { sender.as_ref().map(|item| msg_send![item, tag]) };
        if let (Some(tag), Some(chosen)) = (tag, MENU_HANDLER.get()) {
            chosen(tag);
        }
    }

    if let Some(delegate) = AnyClass::get(DELEGATE) {
        add_method(delegate, MENU_ACTION, menu_command);
    }
}

#[cfg(test)]
mod tests;
