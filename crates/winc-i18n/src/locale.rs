//! 支持的界面语言，以及用户在设置中的语言选择。

use unic_langid::LanguageIdentifier;

/// 一种界面语言，每种语言对应 `locales/` 下的一个目录。
// TODO: 新增语言时同步修改 `COUNT`、`ALL`、`tag` 和 `native_name`；常量与变体的一致性由测试保证。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Locale {
    /// 简体中文。
    ZhCn,
    /// 繁体中文。
    ZhHant,
    /// 英文（美国）。
    EnUs,
}

impl Locale {
    /// 支持的语言数量（种），等于 [`Locale::ALL`] 的长度。
    pub const COUNT: usize = 3;

    /// 全部语言，顺序与设置中列出的顺序一致。
    pub const ALL: [Locale; Locale::COUNT] = [Locale::ZhCn, Locale::ZhHant, Locale::EnUs];

    /// 源语言：文案首先以这种语言写成，其他语言缺少某条消息时使用这种语言的文本。
    pub const SOURCE: Locale = Locale::ZhCn;

    /// 系统的首选语言都不受支持时使用的语言。
    pub const FALLBACK: Locale = Locale::EnUs;

    /// 返回在 [`Locale::ALL`] 中的序号。
    pub const fn index(self) -> usize {
        self as usize
    }

    /// 返回 BCP 47 语言标签，同时是 `locales/` 下的目录名和配置文件中的写法。
    pub const fn tag(self) -> &'static str {
        match self {
            Locale::ZhCn => "zh-CN",
            Locale::ZhHant => "zh-Hant",
            Locale::EnUs => "en-US",
        }
    }

    /// 返回以该语言自身书写的名称，在语言选项中显示，不随界面语言变化。
    pub const fn native_name(self) -> &'static str {
        match self {
            Locale::ZhCn => "简体中文",
            Locale::ZhHant => "繁體中文",
            Locale::EnUs => "English",
        }
    }

    /// 返回解析后的语言标识，供 Fluent 选择复数规则。
    pub(crate) fn langid(self) -> LanguageIdentifier {
        self.tag().parse().expect("内置的语言标签合法")
    }

    /// 返回与 BCP 47 语言标签 `tag` 最接近的受支持语言，先比较语言子标签。
    ///
    /// 中文按文字系统区分，规则与文字渲染选择字形的规则一致。标签带简体文字系统（`Hans`）的对应
    /// 简体中文，不论地区。其余标签中，带繁体文字系统（`Hant`）或地区为台湾、香港、澳门的，
    /// 以及粤语（`yue`）标签，对应繁体中文。其他中文标签（如 `zh`、`zh-CN`）对应简体中文。
    /// `en-GB` 对应英文。
    pub fn matching(tag: &str) -> Option<Locale> {
        // macOS 返回的标签可能带 `_` 或 `@` 后缀（如 `zh_CN`、`en_US@rg=cnzzzz`）。
        let tag = tag.split('@').next().unwrap_or(tag).replace('_', "-");
        let langid: LanguageIdentifier = tag.parse().ok()?;
        match langid.language.as_str() {
            "zh" | "yue" => Some(Self::chinese(&langid)),
            "en" => Some(Locale::EnUs),
            _ => None,
        }
    }

    /// 返回中文或粤语标签 `langid` 对应的语言，规则见 [`Locale::matching`]。
    fn chinese(langid: &LanguageIdentifier) -> Locale {
        let script = langid.script.as_ref().map(|script| script.as_str());
        if script == Some("Hans") {
            return Locale::ZhCn;
        }
        let traditional = script == Some("Hant")
            || langid.language.as_str() == "yue"
            || langid
                .region
                .is_some_and(|region| matches!(region.as_str(), "TW" | "HK" | "MO"));
        if traditional {
            Locale::ZhHant
        } else {
            Locale::ZhCn
        }
    }

    /// BCP 47 语言标签 `tag` 是否表示繁体中文，规则与文字渲染选择字形的规则一致。
    ///
    /// 中文和粤语（`yue`）标签写出文字系统时以它为准。没有写出时，粤语以及地区为台湾、香港、
    /// 澳门的中文是繁体。插件提供的外部语言包以此判断汉字字形（内置繁体中文见 [`Locale::ZhHant`]）。
    pub fn is_traditional_chinese(tag: &str) -> bool {
        let Ok(langid) = tag.parse::<LanguageIdentifier>() else {
            return false;
        };
        let language = langid.language.as_str();
        if !matches!(language, "zh" | "yue") {
            return false;
        }
        match langid.script {
            Some(script) => script.as_str() == "Hant",
            None => {
                language == "yue"
                    || langid
                        .region
                        .is_some_and(|region| matches!(region.as_str(), "TW" | "HK" | "MO"))
            }
        }
    }

    /// 返回系统首选语言的 POSIX 区域名（如 `zh_CN`）；系统给出的标签不含地区时返回 `None`。
    pub fn system_posix() -> Option<String> {
        let tag = sys_locale::get_locales().next()?;
        let tag = tag.split('@').next().unwrap_or(&tag).replace('_', "-");
        let langid: LanguageIdentifier = tag.parse().ok()?;
        Some(format!("{}_{}", langid.language, langid.region?))
    }

    /// 规范化 BCP 47 语言标签 `tag`（如 `pt_br` → `pt-BR`）；标签不合法时返回 `None`。
    pub fn normalize_tag(tag: &str) -> Option<String> {
        let tag = tag.trim();
        if tag.is_empty() {
            return None;
        }
        let cleaned = tag.split('@').next().unwrap_or(tag).replace('_', "-");
        let langid: LanguageIdentifier = cleaned.parse().ok()?;
        Some(langid.to_string())
    }

    /// 返回系统首选语言列表（已规范化的 BCP 47 标签），用于自动匹配插件提供的语言包。
    pub fn system_tags() -> Vec<String> {
        sys_locale::get_locales()
            .filter_map(|tag| Self::normalize_tag(&tag))
            .collect()
    }

    /// 按系统的首选语言顺序，返回第一种受支持的语言；都不受支持时返回 [`Locale::FALLBACK`]。
    pub fn system() -> Locale {
        sys_locale::get_locales()
            .find_map(|tag| Locale::matching(&tag))
            .unwrap_or(Locale::FALLBACK)
    }

    /// 返回命令行输出使用的语言：环境变量 `LC_ALL`、`LC_MESSAGES`、`LANG` 中第一个非空的值所指的
    /// 语言。该值为 `C` 或 `POSIX` 时返回 [`Locale::FALLBACK`]，不受支持或都未设置时返回
    /// [`Locale::system`]。
    ///
    /// macOS 的系统语言来自偏好设置而不是这些变量，从终端运行时以变量为准，与其他命令行程序一致。
    pub fn terminal() -> Locale {
        let value = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()));
        Self::from_environment(value.as_deref())
    }

    /// 按语言环境变量的值 `value` 返回语言，规则见 [`Locale::terminal`]。
    fn from_environment(value: Option<&str>) -> Locale {
        let Some(value) = value else {
            return Locale::system();
        };
        let name = value.split(['.', '@']).next().unwrap_or(value);
        if matches!(name, "C" | "POSIX") {
            return Locale::FALLBACK;
        }
        Locale::matching(name).unwrap_or_else(Locale::system)
    }
}

/// 用户在设置中选择的界面语言。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum LocaleChoice {
    /// 跟随系统的首选语言，见 [`Locale::system`]。
    #[default]
    Auto,
    /// 固定使用一种内置语言。
    Fixed(Locale),
    /// 使用插件提供的外部界面语言（规范化后的 BCP 47 标签，如 `pt-BR`、`ja`）。
    Custom(String),
}

impl LocaleChoice {
    /// 全部内置选项，顺序与设置中列出的顺序一致；插件提供的语言另行列出。
    pub const ALL: [LocaleChoice; Locale::COUNT + 1] = [
        LocaleChoice::Auto,
        LocaleChoice::Fixed(Locale::ZhCn),
        LocaleChoice::Fixed(Locale::ZhHant),
        LocaleChoice::Fixed(Locale::EnUs),
    ];

    /// 返回实际使用的内置语言（外部语言不可用或需回退到内置语言时使用）。
    pub fn resolve(&self) -> Locale {
        match self {
            LocaleChoice::Auto => Locale::system(),
            LocaleChoice::Fixed(locale) => *locale,
            LocaleChoice::Custom(tag) => Locale::matching(tag).unwrap_or(Locale::FALLBACK),
        }
    }

    /// 返回配置文件中的写法：`auto` 或语言标签。
    pub fn key(&self) -> &str {
        match self {
            LocaleChoice::Auto => "auto",
            LocaleChoice::Fixed(locale) => locale.tag(),
            LocaleChoice::Custom(tag) => tag.as_str(),
        }
    }

    /// 按配置文件中的写法 `key` 返回选项；`key` 不是 `auto` 或合法 BCP 47 语言标签时返回 `None`。
    ///
    /// 与内置语言标签相同（不计大小写，或规范化后相同，如 `zh_hant`）时返回对应的内置选项，
    /// 其余合法标签返回 [`LocaleChoice::Custom`]。
    pub fn from_key(key: &str) -> Option<LocaleChoice> {
        if key == "auto" {
            return Some(LocaleChoice::Auto);
        }
        if let Some(locale) = Locale::ALL
            .into_iter()
            .find(|locale| locale.tag().eq_ignore_ascii_case(key))
        {
            return Some(LocaleChoice::Fixed(locale));
        }
        let normalized = Locale::normalize_tag(key)?;
        if let Some(locale) = Locale::ALL
            .into_iter()
            .find(|locale| locale.tag().eq_ignore_ascii_case(&normalized))
        {
            return Some(LocaleChoice::Fixed(locale));
        }
        Some(LocaleChoice::Custom(normalized))
    }
}
