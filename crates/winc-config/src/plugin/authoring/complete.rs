//! 按结构说明补全清单中光标处的键名与枚举值。

use std::ops::Range;

use crate::Json;

use super::schema;
use super::tree::{Member, Value};
use super::{Completion, CompletionItem, snippet_literal};

/// 返回字节位置 `offset` 处的补全，光标不在可补全的位置时返回 `None`。
///
/// 光标在对象的键上或成员之间时给出该对象还可以写的键，插入 `"name": ` 并把光标放在值的位置。
/// 键后已有冒号时只替换键名。光标在字符串值中或冒号后的空位时给出该值的枚举取值。未闭合的
/// 键或字符串只替换到光标为止。
pub fn complete(text: &str, offset: usize) -> Option<Completion> {
    let root = super::tree::parse(text)?;
    let cursor = cursor(&root, text, offset)?;
    let mut schemas = vec![schema::root()];
    for parent in cursor.path {
        schemas = match parent {
            Parent::Member(members, member, skip) => {
                schema::view(&schemas, members, skip).child(&member.key)
            }
            Parent::Array => schema::items(&schemas),
        };
    }
    match cursor.object {
        Some((members, skip, colon)) => keys(&schemas, members, skip, cursor.range, colon),
        None => values(&schemas, cursor.range),
    }
}

pub(crate) enum Parent<'a> {
    Member(&'a [Member], &'a Member, Option<usize>),
    Array,
}

pub(crate) struct Cursor<'a> {
    pub path: Vec<Parent<'a>>,
    pub range: Range<usize>,
    pub object: Option<(&'a [Member], Option<usize>, bool)>,
}

/// 沿光标所在的嵌套结构定位待补全的键或值。
pub(crate) fn cursor<'a>(
    root: &'a super::tree::Node,
    text: &str,
    offset: usize,
) -> Option<Cursor<'a>> {
    let mut node = root;
    let mut path = Vec::new();
    loop {
        match &node.value {
            Value::Object(members, _) => {
                if !node.contains(offset) {
                    return None;
                }
                let mut next = None;
                for (index, member) in members.iter().enumerate() {
                    if member.key_contains(offset) {
                        // 未闭合的键一直读到行尾，只替换光标之前的部分。
                        let end = if member.quoted == Some(false) {
                            offset
                        } else {
                            member.key_end
                        };
                        let range = member.key_start..end;
                        let colon = member.colon.is_some();
                        return Some(Cursor {
                            path,
                            range,
                            object: Some((members, Some(index), colon)),
                        });
                    }
                    if let Some(value) = member.value.as_ref().filter(|v| v.contains(offset)) {
                        next = Some((index, value));
                        break;
                    }
                }
                let Some((index, value)) = next else {
                    if let Some(member) = awaiting_value(text, members, offset) {
                        path.push(Parent::Member(members, member, None));
                        return Some(Cursor {
                            path,
                            range: offset..offset,
                            object: None,
                        });
                    }
                    return Some(Cursor {
                        path,
                        range: offset..offset,
                        object: Some((members, None, false)),
                    });
                };
                path.push(Parent::Member(members, &members[index], Some(index)));
                node = value;
            }
            Value::Array(items, _) => {
                if !node.contains(offset) {
                    return None;
                }
                path.push(Parent::Array);
                match items.iter().find(|item| item.contains(offset)) {
                    Some(item) => {
                        node = item;
                    }
                    None => {
                        return Some(Cursor {
                            path,
                            range: offset..offset,
                            object: None,
                        });
                    }
                }
            }
            Value::String(_, false) => {
                return Some(Cursor {
                    path,
                    range: node.start..offset,
                    object: None,
                });
            }
            Value::String(..) | Value::Word => {
                return Some(Cursor {
                    path,
                    range: node.start..node.end,
                    object: None,
                });
            }
        }
    }
}

/// 光标前最近的成员已有冒号而没有值，且两者之间只有空白时返回该成员。
fn awaiting_value<'a>(text: &str, members: &'a [Member], offset: usize) -> Option<&'a Member> {
    let member = members
        .iter()
        .rev()
        .find(|member| member.key_start < offset)?;
    let colon = member.colon?;
    let between = text.get(colon + 1..offset)?;
    (member.value.is_none() && colon < offset && between.trim().is_empty()).then_some(member)
}

/// 返回对象中还可以写的键，`skip` 是正在编辑的成员。
fn keys(
    schemas: &[&'static Json],
    members: &[Member],
    skip: Option<usize>,
    range: Range<usize>,
    colon: bool,
) -> Option<Completion> {
    let view = schema::view(schemas, members, skip);
    let present = |name: &str| {
        members
            .iter()
            .enumerate()
            .any(|(index, member)| Some(index) != skip && member.key == name)
    };
    let items: Vec<CompletionItem> = view
        .fields
        .iter()
        .filter(|field| !present(&field.name))
        .map(|field| {
            let quoted = snippet_literal(&Json::String(field.name.clone()).compact());
            CompletionItem {
                label: field.name.clone(),
                detail: field.description.unwrap_or_default().to_owned(),
                insert: if colon {
                    quoted
                } else {
                    format!("{quoted}: $0")
                },
                value: false,
            }
        })
        .collect();
    (!items.is_empty()).then_some(Completion { range, items })
}

/// 返回字符串值可取的枚举值。
fn values(schemas: &[&'static Json], range: Range<usize>) -> Option<Completion> {
    let items: Vec<CompletionItem> = schema::values(schemas)
        .into_iter()
        .map(|(value, detail)| CompletionItem {
            label: value.to_owned(),
            detail: detail.unwrap_or_default().to_owned(),
            insert: snippet_literal(&Json::String(value.to_owned()).compact()),
            value: true,
        })
        .collect();
    (!items.is_empty()).then_some(Completion { range, items })
}
