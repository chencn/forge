//! `winc-i18n` 的测试：语言包与目录的一致性、各语言的参数相同、消息的格式化，以及 `t!` 调用与
//! 语言包的对应。
//!
//! 语言包的检查直接调用 crate 内的私有函数，因此测试写在 crate 内部。

use std::collections::{BTreeMap, BTreeSet};

use fluent_syntax::ast;

use super::*;

/// 一个语言包中每条消息的 id 和它引用的参数名。
type Messages = BTreeMap<String, BTreeSet<String>>;

/// 收集 `pattern` 中引用的参数名。
fn pattern_vars(pattern: &ast::Pattern<&str>, vars: &mut BTreeSet<String>) {
    for element in &pattern.elements {
        if let ast::PatternElement::Placeable { expression } = element {
            expression_vars(expression, vars);
        }
    }
}

/// 收集 `expression` 中引用的参数名，包括选择表达式各分支中的引用。
fn expression_vars(expression: &ast::Expression<&str>, vars: &mut BTreeSet<String>) {
    match expression {
        ast::Expression::Select { selector, variants } => {
            inline_vars(selector, vars);
            for variant in variants {
                pattern_vars(&variant.value, vars);
            }
        }
        ast::Expression::Inline(inline) => inline_vars(inline, vars),
    }
}

/// 收集行内表达式 `inline` 中引用的参数名。
fn inline_vars(inline: &ast::InlineExpression<&str>, vars: &mut BTreeSet<String>) {
    match inline {
        ast::InlineExpression::VariableReference { id } => {
            vars.insert(id.name.to_owned());
        }
        ast::InlineExpression::FunctionReference { arguments, .. } => {
            for argument in &arguments.positional {
                inline_vars(argument, vars);
            }
            for argument in &arguments.named {
                inline_vars(&argument.value, vars);
            }
        }
        ast::InlineExpression::Placeable { expression } => expression_vars(expression, vars),
        _ => {}
    }
}

/// 解析 `locale` 的语言包，返回每个文件中的消息。
fn messages(locale: Locale) -> BTreeMap<&'static str, Messages> {
    catalog::sources(locale)
        .map(|(file, source)| {
            let resource = fluent_syntax::parser::parse(source.as_str())
                .unwrap_or_else(|(_, errors)| panic!("{}/{file}.ftl：{errors:?}", locale.tag()));
            // 每条消息记录默认值中引用的参数名，选择表达式各分支中的引用也算在内。
            let mut messages = Messages::new();
            for entry in resource.body {
                if let ast::Entry::Message(message) = entry {
                    let mut vars = BTreeSet::new();
                    if let Some(value) = &message.value {
                        pattern_vars(value, &mut vars);
                    }
                    messages.insert(message.id.name.to_owned(), vars);
                }
            }
            (file, messages)
        })
        .collect()
}

#[test]
fn every_message_formats_without_errors() {
    for locale in Locale::ALL {
        let bundle = bundle(locale);
        for messages in messages(locale).values() {
            for (id, vars) in messages {
                // 每个参数分别以单数（1）和复数（3）代入，覆盖选择表达式的各分支；
                // `$platform` 和查找时一样总是带上，三种系统都试一遍。
                for (n, platform) in [1, 2]
                    .into_iter()
                    .flat_map(|n| ["macos", "windows", "linux"].map(|platform| (n, platform)))
                {
                    let mut args = FluentArgs::new();
                    for var in vars {
                        args.set(var.as_str(), n);
                    }
                    args.set("platform", platform);
                    let pattern = bundle.get_message(id).and_then(|m| m.value());
                    let pattern =
                        pattern.unwrap_or_else(|| panic!("{}：{id} 没有值", locale.tag()));
                    let mut errors = Vec::new();
                    let text = bundle.format_pattern(pattern, Some(&args), &mut errors);
                    assert!(errors.is_empty(), "{}：{id}：{errors:?}", locale.tag());
                    assert!(!text.trim().is_empty(), "{}：{id} 为空", locale.tag());
                }
            }
        }
    }
}

#[test]
fn chinese_tags_pick_the_script_matching_locale() {
    assert_eq!(Locale::matching("zh-Hans-CN"), Some(Locale::ZhCn));
    assert_eq!(Locale::matching("zh"), Some(Locale::ZhCn));
    assert_eq!(Locale::matching("zh-Hant"), Some(Locale::ZhHant));
    assert_eq!(Locale::matching("zh-Hant-HK"), Some(Locale::ZhHant));
    assert_eq!(Locale::matching("zh_HK"), Some(Locale::ZhHant));
    assert_eq!(Locale::matching("zh-TW"), Some(Locale::ZhHant));
    assert_eq!(Locale::matching("zh_TW"), Some(Locale::ZhHant));
    assert_eq!(Locale::matching("yue-Hant-HK"), Some(Locale::ZhHant));
    assert_eq!(Locale::matching("zh-Hans-HK"), Some(Locale::ZhCn));
    assert_eq!(Locale::matching("en-GB"), Some(Locale::EnUs));
    assert_eq!(Locale::matching("fr-FR"), None);
    for tag in ["zh-Hant", "zh-Hant-HK", "zh-HK", "zh-TW", "yue-Hant-HK"] {
        assert!(Locale::is_traditional_chinese(tag), "{tag}");
    }
    for tag in ["zh", "zh-CN", "zh-Hans-HK", "ja"] {
        assert!(!Locale::is_traditional_chinese(tag), "{tag}");
    }
}

#[test]
fn external_locale_overrides_known_keys_and_falls_back_for_missing_ones() {
    assert_eq!(
        LocaleChoice::from_key("pt_br"),
        Some(LocaleChoice::Custom("pt-BR".to_owned()))
    );
    assert_eq!(
        LocaleChoice::from_key("zh-CN"),
        Some(LocaleChoice::Fixed(Locale::ZhCn))
    );
    // 内置繁体中文不走外部语言包，规范化后仍对应内置选项。
    assert_eq!(
        LocaleChoice::from_key("zh_hant"),
        Some(LocaleChoice::Fixed(Locale::ZhHant))
    );
    assert_eq!(LocaleChoice::from_key("not a locale!!!"), None);

    let sources = vec![(
        "common.ftl".to_owned(),
        "common-cancel = Cancelar\n".to_owned(),
    )];
    set_external_locale("pt-BR", "Português (Brasil)", &sources).unwrap();
    assert_eq!(external_tag().as_deref(), Some("pt-BR"));
    assert_eq!(t!("common-cancel"), "Cancelar");
    // 外部语言包缺少的消息回退到内置英文。
    assert_eq!(lookup_active("common-save", None), "Save");

    set_locale(Locale::EnUs);
    assert_eq!(external_tag(), None);
    assert_eq!(t!("common-cancel"), "Cancel");
}
