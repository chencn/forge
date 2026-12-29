//! 界面文案的多语言支持：界面语言的选择、消息的查找和格式化。
//!
//! 文案以 Fluent 格式写在 `locales/<语言标签>/<领域>.ftl`，编译时嵌入程序；插件提供的外部语言包
//! 在运行时以 [`set_external_locale`] 启用，缺失的消息回退到内置语言。代码以消息 id 引用文案：
//! `t!("id")` 返回 `&'static str`，`t!("id", name = value)` 代入参数后返回 `String`。

mod catalog;
mod locale;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentResource, FluentValue};
use unic_langid::LanguageIdentifier;

#[doc(hidden)]
pub use catalog::message_id;
#[doc(hidden)]
pub use fluent_bundle::FluentArgs;
pub use locale::{Locale, LocaleChoice};

/// 一种语言的全部消息。
type Bundle = FluentBundle<FluentResource>;

/// 当前界面语言在 [`Locale::ALL`] 中的序号。
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// 是否有插件提供的外部界面语言正在生效。
static HAS_EXTERNAL: AtomicBool = AtomicBool::new(false);

/// 外部语言切换代数，用于区分缓存槽位。
static EXTERNAL_GEN: AtomicU64 = AtomicU64::new(1);

/// 外部语言包数据。
struct ExternalCatalog {
    tag: String,
    name: String,
    generation: u64,
    bundle: Bundle,
}

static EXTERNAL: RwLock<Option<ExternalCatalog>> = RwLock::new(None);
static EXTERNAL_SLOTS: OnceLock<RwLock<HashMap<(u64, &'static str), &'static str>>> =
    OnceLock::new();

/// 设定内置界面语言并清除正在生效的外部语言包，之后的查找都使用这种语言。
pub fn set_locale(locale: Locale) {
    clear_external_locale();
    CURRENT.store(locale.index() as u8, Ordering::Relaxed);
}

/// 清除当前生效的外部语言包，恢复使用 [`locale`] 指向的内置语言。
pub fn clear_external_locale() {
    if HAS_EXTERNAL.swap(false, Ordering::AcqRel)
        && let Ok(mut guard) = EXTERNAL.write()
    {
        *guard = None;
    }
}

/// 解析外部语言包源码并构建 Fluent 消息集。
fn build_external_bundle(tag: &str, sources: &[(String, String)]) -> Result<Bundle, Vec<String>> {
    let langid: LanguageIdentifier = tag
        .parse()
        .map_err(|e| vec![format!("invalid language tag '{tag}': {e}")])?;
    let mut bundle = Bundle::new_concurrent(vec![langid]);
    bundle.set_use_isolating(false);
    let mut problems = Vec::new();
    for (file, source) in sources {
        match FluentResource::try_new(source.clone()) {
            Ok(resource) => bundle.add_resource_overriding(resource),
            Err((_, errors)) => {
                problems.push(format!("{file}: {errors:?}"));
            }
        }
    }
    if problems.is_empty() {
        Ok(bundle)
    } else {
        Err(problems)
    }
}

/// 校验外部语言包的标签与 `.ftl` 源码是否合法。
///
/// # Errors
///
/// 语言标签不合法或 `.ftl` 存在语法错误时返回错误列表。
pub fn validate_external(tag: &str, sources: &[(String, String)]) -> Result<(), Vec<String>> {
    build_external_bundle(tag, sources).map(|_| ())
}

/// 启用由插件提供的外部界面语言，缺失的消息自动回退到 [`Locale::FALLBACK`] 与 [`Locale::SOURCE`]。
///
/// [`locale`] 随之改为与 `tag` 最接近的内置语言。
///
/// # Errors
///
/// 语言标签不合法或 `.ftl` 存在语法错误时返回错误列表，原有语言保持不变。
pub fn set_external_locale(
    tag: &str,
    name: &str,
    sources: &[(String, String)],
) -> Result<(), Vec<String>> {
    let bundle = build_external_bundle(tag, sources)?;
    let generation = EXTERNAL_GEN.fetch_add(1, Ordering::Relaxed);
    let catalog = ExternalCatalog {
        tag: tag.to_owned(),
        name: name.to_owned(),
        generation,
        bundle,
    };
    if let Ok(mut guard) = EXTERNAL.write() {
        *guard = Some(catalog);
    }
    let nearest = Locale::matching(tag).unwrap_or(Locale::FALLBACK);
    CURRENT.store(nearest.index() as u8, Ordering::Relaxed);
    if let Some(slots) = EXTERNAL_SLOTS.get()
        && let Ok(mut map) = slots.write()
    {
        map.clear();
    }
    HAS_EXTERNAL.store(true, Ordering::Release);
    Ok(())
}

/// 返回当前的内置界面语言。
pub fn locale() -> Locale {
    Locale::ALL[usize::from(CURRENT.load(Ordering::Relaxed))]
}

/// 界面文字的版本：内置语言，以及外部语言包的代数（没有时为 0）。
pub type Revision = (Locale, u64);

/// 返回当前界面文字的版本，供缓存界面文字的代码判断文字是否已经改变。不加锁、不分配内存。
pub fn revision() -> Revision {
    let external = HAS_EXTERNAL.load(Ordering::Acquire);
    let generation = external.then(|| EXTERNAL_GEN.load(Ordering::Relaxed));
    (locale(), generation.unwrap_or(0))
}

/// 返回当前生效的外部语言标签；使用内置语言时返回 `None`。
pub fn external_tag() -> Option<String> {
    if !HAS_EXTERNAL.load(Ordering::Acquire) {
        return None;
    }
    EXTERNAL
        .read()
        .ok()
        .and_then(|guard| guard.as_ref().map(|c| c.tag.clone()))
}

/// 返回当前生效的外部语言自称；使用内置语言时返回 `None`。
pub fn external_native_name() -> Option<String> {
    if !HAS_EXTERNAL.load(Ordering::Acquire) {
        return None;
    }
    EXTERNAL
        .read()
        .ok()
        .and_then(|guard| guard.as_ref().map(|c| c.name.clone()))
}

/// 返回当前实际生效的界面语言标签（外部语言优先，否则为内置语言标签）。
pub fn active_tag() -> String {
    external_tag().unwrap_or_else(|| locale().tag().to_owned())
}

/// 返回 `locale` 的消息集合；首次使用时解析该语言的全部 `.ftl` 文件。
///
/// # Panics
///
/// 语言包有语法错误或重复的消息 id 时 panic；测试覆盖每个语言包，发布的程序中不会出现。
fn bundle(locale: Locale) -> &'static Bundle {
    static BUNDLES: [OnceLock<Bundle>; Locale::COUNT] = [const { OnceLock::new() }; Locale::COUNT];
    BUNDLES[locale.index()].get_or_init(|| {
        let mut bundle = Bundle::new_concurrent(vec![locale.langid()]);
        // 不在代入的参数两侧插入 Unicode 方向隔离符（U+2068、U+2069）：两种语言都是从左到右书写，
        // 隔离符会作为不可见字符进入复制的文本和宽度计算。
        bundle.set_use_isolating(false);
        for (file, source) in catalog::sources(locale) {
            let resource = FluentResource::try_new(source)
                .unwrap_or_else(|(_, errors)| panic!("{}/{file}.ftl：{errors:?}", locale.tag()));
            bundle
                .add_resource(resource)
                .unwrap_or_else(|errors| panic!("{}/{file}.ftl：{errors:?}", locale.tag()));
        }
        bundle
    })
}

/// 所有消息都能用的变量 `$platform`：当前系统的名称，取 `macos`、`windows` 或 `linux`。
///
/// 其他类 Unix 系统也记为 `linux`。用于各系统叫法不同的词，例如 `common-trash`（「废纸篓」与
/// 「回收站」）。
pub const PLATFORM: &str = if cfg!(target_os = "macos") {
    "macos"
} else if cfg!(windows) {
    "windows"
} else {
    "linux"
};

/// 在当前生效的语言（外部语言包优先，再回退到内置语言）中查找消息 `id` 并代入 `args`。
///
/// 总是额外带上 [`PLATFORM`]。当前语言缺少该消息时回退到 [`Locale::FALLBACK`] 与
/// [`Locale::SOURCE`]；都没有时返回 `id` 本身，使界面上出现可辨认的 id 而不是空白。
fn lookup_active(id: &str, args: Option<&FluentArgs>) -> String {
    let mut all = arguments(args.map_or(0, |args| args.iter().size_hint().0));
    for (name, value) in args.into_iter().flat_map(FluentArgs::iter) {
        all.set(name, value.clone());
    }
    resolve(id, &all)
}

/// 按调用点的参数个数预留空间，先填入平台名。
#[doc(hidden)]
pub fn arguments<'a>(count: usize) -> FluentArgs<'a> {
    let mut args = FluentArgs::with_capacity(count + 1);
    args.set("platform", PLATFORM);
    args
}

/// 使用已包含平台名的参数表查找并格式化消息。
#[doc(hidden)]
pub fn resolve(id: &str, all: &FluentArgs) -> String {
    if HAS_EXTERNAL.load(Ordering::Acquire)
        && let Ok(guard) = EXTERNAL.read()
        && let Some(ext) = guard.as_ref()
        && let Some(pattern) = ext.bundle.get_message(id).and_then(|m| m.value())
    {
        let mut errors = Vec::new();
        let text = ext.bundle.format_pattern(pattern, Some(all), &mut errors);
        if errors.is_empty() {
            return text.into_owned();
        }
    }
    let primary = if HAS_EXTERNAL.load(Ordering::Acquire) {
        Locale::FALLBACK
    } else {
        locale()
    };
    for locale in [primary, Locale::SOURCE] {
        let bundle = bundle(locale);
        if let Some(pattern) = bundle.get_message(id).and_then(|message| message.value()) {
            let mut errors = Vec::new();
            let text = bundle.format_pattern(pattern, Some(all), &mut errors);
            debug_assert!(errors.is_empty(), "{}：{id}：{errors:?}", locale.tag());
            return text.into_owned();
        }
    }
    debug_assert!(false, "语言包中没有消息 {id}");
    id.to_owned()
}

/// 在当前语言中查找消息 `id` 并代入 `args`。
#[doc(hidden)]
pub fn format(id: &str, args: &FluentArgs) -> String {
    lookup_active(id, Some(args))
}

/// 单个参数与平台名直接放入同一张参数表，各调用点共用构造和释放参数表的代码。
#[doc(hidden)]
#[inline(never)]
pub fn format_one<'a>(id: &str, name: &'static str, value: impl Into<FluentValue<'a>>) -> String {
    let mut all = arguments(1);
    all.set(name, value);
    resolve(id, &all)
}

/// 不带参数的消息在一处调用点上的查找结果，每种内置语言各占一个槽位，供 [`t!`] 调用。
///
/// 内置语言在首次查找时生成并在程序生命周期内保留，之后的查找不加锁、不分配内存；
/// 外部语言包生效时改走外部缓存表，同样避免重复格式化。
#[doc(hidden)]
pub struct Slot([OnceLock<&'static str>; Locale::COUNT]);

impl Slot {
    /// 返回尚未查找过的槽位。
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Slot([const { OnceLock::new() }; Locale::COUNT])
    }

    /// 返回消息 `id` 在当前语言中的文本。
    pub fn get(&self, id: &'static str) -> &'static str {
        if !HAS_EXTERNAL.load(Ordering::Acquire) {
            let locale = locale();
            return self.0[locale.index()].get_or_init(|| lookup_active(id, None).leak());
        }
        let generation = EXTERNAL
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|c| c.generation));
        let Some(generation) = generation else {
            let locale = locale();
            return self.0[locale.index()].get_or_init(|| lookup_active(id, None).leak());
        };
        let slots = EXTERNAL_SLOTS.get_or_init(|| RwLock::new(HashMap::new()));
        if let Ok(map) = slots.read()
            && let Some(&cached) = map.get(&(generation, id))
        {
            return cached;
        }
        let text: &'static str = lookup_active(id, None).leak();
        if let Ok(mut map) = slots.write() {
            map.insert((generation, id), text);
        }
        text
    }
}

/// 按消息 id 取得当前语言的界面文案。
///
/// - `t!("id")`：不带参数的消息，返回 `&'static str`。
/// - `t!("id", name = value, …)`：代入参数后返回 `String`。参数值可以是字符串或数字，
///   数字参数参与 Fluent 的复数选择（英文的单复数等）。
#[macro_export]
macro_rules! t {
    ($id:literal) => {{
        static SLOT: $crate::Slot = $crate::Slot::new();
        SLOT.get(const { $crate::message_id($id) })
    }};
    ($id:literal, $name:ident = $value:expr $(,)?) => {{
        $crate::format_one(const { $crate::message_id($id) }, stringify!($name), $value)
    }};
    ($id:literal, $($name:ident = $value:expr),+ $(,)?) => {{
        let mut args = $crate::arguments([$(stringify!($name)),+].len());
        $(args.set(stringify!($name), $value);)+
        $crate::resolve(const { $crate::message_id($id) }, &args)
    }};
}
