//! 按系统分别取值的命令字段。

use std::borrow::Cow;

use crate::Json;

use super::super::issue::{Expected, Issue, Reason, Step};
use super::super::keys::PLATFORM_VALUE_KEYS;
use super::super::{Platform, Platforms};

/// 可以按系统分别取值的命令字段。
const FIELDS: [&str; 4] = ["command", "args", "cwd", "env"];

/// 一组系统共用的命令条目，按系统取值的字段已换成这组系统的值。
pub(super) struct Variant<'a> {
    /// 换过字段值的条目。
    pub item: Cow<'a, Json>,
    /// 按系统取值的字段，以及这组系统所取值的键。
    sources: Vec<(&'static str, &'static str)>,
}

impl Variant<'_> {
    /// 把位于按系统取值字段中的问题移到所取值的键之下。
    pub fn locate(&self, mut issue: Issue) -> Issue {
        if let Some(Step::Key(field)) = issue.at.first()
            && let Some((_, key)) = self.sources.iter().find(|(name, _)| name == field)
        {
            issue.at.insert(1, Step::Key((*key).to_owned()));
        }
        issue
    }
}

/// 字段的值是否按系统分别给出。`env` 中有对象值时按系统取值。
fn split(field: &str, value: &Json) -> bool {
    match value {
        Json::Object(object) if field == "env" => {
            object.values().any(|value| value.as_object().is_some())
        }
        Json::Object(_) => true,
        _ => false,
    }
}

/// 按各系统所取的值把条目分组，取值相同的系统共用一个条目。没有按系统取值的字段时返回原条目。
pub(super) fn variants<'a>(
    item: &'a Json,
    platforms: impl FnOnce() -> Result<Platforms, Issue>,
    notes: &mut Vec<Issue>,
) -> Result<Vec<Variant<'a>>, Issue> {
    if !FIELDS
        .iter()
        .any(|field| item.get(field).is_some_and(|value| split(field, value)))
    {
        return Ok(vec![Variant {
            item: Cow::Borrowed(item),
            sources: Vec::new(),
        }]);
    }
    let platforms = platforms()?;
    let mut fields = Vec::new();
    for field in FIELDS {
        let Some(value) = item.get(field).filter(|value| split(field, value)) else {
            continue;
        };
        let Some(object) = value.as_object() else {
            continue;
        };
        for (key, value) in object {
            if !PLATFORM_VALUE_KEYS.contains(&key.as_str()) {
                let reason = Reason::BadPlatformKey(key.clone());
                return Err(Issue::from(reason).at(key).at(field).on_key());
            }
            if field == "env" && value.as_object().is_none() {
                return Err(Issue::from(Reason::Type(Expected::Object))
                    .at(key)
                    .at(field));
            }
            let used = match key.as_str() {
                "default" => platforms
                    .iter()
                    .any(|platform| !object.contains_key(platform.key())),
                name => platforms.iter().any(|platform| platform.key() == name),
            };
            if !used {
                notes.push(
                    Issue::from(Reason::UnusedPlatformValue)
                        .at(key)
                        .at(field)
                        .on_key(),
                );
            }
        }
        fields.push((field, object));
    }
    let mut groups: Vec<(Vec<&'static str>, Vec<Platform>)> = Vec::new();
    for platform in platforms.iter() {
        let mut keys = Vec::with_capacity(fields.len());
        for (field, object) in &fields {
            let key = if object.contains_key(platform.key()) {
                platform.key()
            } else if object.contains_key("default") {
                "default"
            } else {
                return Err(Issue::from(Reason::NoPlatformValue(platform.key())).at(field));
            };
            keys.push(key);
        }
        match groups.iter_mut().find(|(chosen, _)| *chosen == keys) {
            Some((_, members)) => members.push(platform),
            None => groups.push((keys, vec![platform])),
        }
    }
    let variants = groups.into_iter().map(|(keys, members)| {
        let mut item = item.clone();
        if let Json::Object(object) = &mut item {
            for ((field, values), key) in fields.iter().zip(&keys) {
                object.insert((*field).to_owned(), values[*key].clone());
            }
            let members = members
                .iter()
                .map(|platform| Json::String(platform.key().into()));
            object.insert("platforms".to_owned(), Json::Array(members.collect()));
        }
        Variant {
            item: Cow::Owned(item),
            sources: fields.iter().map(|(field, _)| *field).zip(keys).collect(),
        }
    });
    Ok(variants.collect())
}
