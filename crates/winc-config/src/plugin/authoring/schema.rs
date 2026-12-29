//! 按内嵌的结构说明查找某个位置可写的键、取值和约束。
//!
//! 只实现清单结构说明用到的关键字：`$ref`、`anyOf`、`oneOf`、`type`、`const`、`enum`、
//! `properties`、`additionalProperties`、`items`、`required` 与常见的取值约束。

use std::sync::OnceLock;

use crate::Json;

use super::tree::{Kind, Member, Node};

/// 返回解析后的结构说明，内嵌文字无法解析时为 `null`。
pub(super) fn root() -> &'static Json {
    static ROOT: OnceLock<Json> = OnceLock::new();
    ROOT.get_or_init(|| Json::parse(&super::schema()).unwrap_or(Json::Null))
}

/// 一组同时适用的结构，例如定义本身与它的一个 `oneOf` 分支。
pub(super) type Alt = Vec<&'static Json>;

/// 沿 `$ref` 找到被引用的定义。
pub(super) fn resolve(mut schema: &'static Json) -> &'static Json {
    for _ in 0..16 {
        let Some(name) = schema
            .get("$ref")
            .and_then(Json::as_str)
            .and_then(|path| path.strip_prefix("#/$defs/"))
        else {
            break;
        };
        match name
            .split('/')
            .try_fold(root().get("$defs").unwrap_or(&Json::Null), |node, key| {
                node.get(key)
            }) {
            Some(target) => schema = target,
            None => break,
        }
    }
    schema
}

/// 把结构展开成可选的几组结构，每组对应 `anyOf` 或 `oneOf` 中的一个分支。
pub(super) fn alts(schema: &'static Json) -> Vec<Alt> {
    fn expand(schema: &'static Json, depth: usize, out: &mut Vec<Alt>, base: &Alt) {
        let schema = resolve(schema);
        let branches: Vec<&'static Json> = ["anyOf", "oneOf"]
            .iter()
            .filter_map(|key| schema.get(key)?.as_array())
            .flatten()
            .collect();
        let mut alt = base.clone();
        alt.push(schema);
        if branches.is_empty() || depth > 8 {
            out.push(alt);
            return;
        }
        for branch in branches {
            expand(branch, depth + 1, out, &alt);
        }
    }
    let mut out = Vec::new();
    expand(schema, 0, &mut out, &Vec::new());
    out
}

/// 一组结构里全部分支的展开结果。
pub(super) fn all_alts(schemas: &[&'static Json]) -> Vec<Alt> {
    schemas.iter().flat_map(|schema| alts(schema)).collect()
}

/// 结构是否接受这种值。
pub(super) fn allows(schema: &Json, kind: Kind) -> bool {
    let name = |kind: Kind| match kind {
        Kind::Object => "object",
        Kind::Array => "array",
        Kind::String => "string",
        Kind::Number => "number",
        Kind::Boolean => "boolean",
        Kind::Null => "null",
        Kind::Unknown => "",
    };
    let matches = |text: &str| text == name(kind) || (text == "integer" && kind == Kind::Number);
    if let Some(types) = schema.get("type") {
        return match types {
            Json::String(text) => matches(text),
            Json::Array(items) => items.iter().filter_map(Json::as_str).any(matches),
            _ => true,
        };
    }
    let kind_of = |value: &Json| match value {
        Json::Object(_) => Kind::Object,
        Json::Array(_) => Kind::Array,
        Json::String(_) => Kind::String,
        Json::Number(_) => Kind::Number,
        Json::Bool(_) => Kind::Boolean,
        Json::Null => Kind::Null,
    };
    if let Some(value) = schema.get("const") {
        return kind_of(value) == kind;
    }
    if let Some(values) = schema.get("enum").and_then(Json::as_array) {
        return values.iter().any(|value| kind_of(value) == kind);
    }
    if schema.get("properties").is_some() {
        return kind == Kind::Object;
    }
    if schema.get("items").is_some() {
        return kind == Kind::Array;
    }
    kind != Kind::Unknown
}

/// 一组结构中每一项都接受这种值。
pub(super) fn alt_allows(alt: &Alt, kind: Kind) -> bool {
    alt.iter().all(|schema| allows(schema, kind))
}

fn property<'a>(schema: &'a Json, key: &str) -> Option<&'a Json> {
    schema.get("properties")?.get(key)
}

fn closed(schema: &Json) -> bool {
    schema.get("additionalProperties") == Some(&Json::Bool(false))
}

/// 对象中已有的成员是否与这组结构相容，跳过下标为 `skip` 的成员。
///
/// 成员被这组结构禁止、不在拒绝未知键的结构中，或字符串取值不等于 `const` 时不相容。
fn fits(alt: &Alt, members: &[Member], skip: Option<usize>) -> bool {
    members
        .iter()
        .enumerate()
        .filter(|(index, _)| Some(*index) != skip)
        .all(|(_, member)| {
            alt.iter()
                .all(|schema| match property(schema, &member.key) {
                    Some(Json::Bool(false)) => false,
                    Some(property) => {
                        let expected = resolve(property).get("const").and_then(Json::as_str);
                        let actual = member.value.as_ref().and_then(Node::as_str);
                        expected.zip(actual).is_none_or(|(a, b)| a == b)
                    }
                    None => !closed(schema),
                })
        })
}

/// 对象中一个可写的键。
pub(super) struct Field {
    /// 键名。
    pub name: String,
    /// 结构说明中的描述。
    pub description: Option<&'static str>,
    /// 这个键的值适用的结构。
    pub schemas: Vec<&'static Json>,
}

/// 结构对某个对象的要求。
pub(super) struct View {
    /// 选中的分支中可写的键，按键名排序。
    pub fields: Vec<Field>,
    /// 未列出的键的值适用的结构，来自 `additionalProperties`。
    pub extra: Vec<&'static Json>,
}

impl View {
    /// 返回键 `name` 的说明。
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|field| field.name == name)
    }

    /// 返回键 `name` 的值适用的结构，未列出时使用 `additionalProperties`。
    pub fn child(&self, name: &str) -> Vec<&'static Json> {
        self.field(name)
            .map_or_else(|| self.extra.clone(), |field| field.schemas.clone())
    }
}

/// 返回结构 `schema` 的描述，引用的定义有描述时也采用。
pub(super) fn description(schema: &'static Json) -> Option<&'static str> {
    schema
        .get("description")
        .or_else(|| resolve(schema).get("description"))
        .and_then(Json::as_str)
}

/// 按对象已有的成员选择分支，返回可写的键。`skip` 指出正在编辑、不参与选择的成员。
pub(super) fn view(schemas: &[&'static Json], members: &[Member], skip: Option<usize>) -> View {
    let objects: Vec<Alt> = all_alts(schemas)
        .into_iter()
        .filter(|alt| alt_allows(alt, Kind::Object))
        .collect();
    let fitting: Vec<Alt> = objects
        .iter()
        .filter(|alt| fits(alt, members, skip))
        .cloned()
        .collect();
    let alts = if fitting.is_empty() { objects } else { fitting };
    let mut fields: Vec<Field> = Vec::new();
    let mut extra = Vec::new();
    for alt in &alts {
        for schema in alt.iter().rev() {
            if let Some(more) = schema
                .get("additionalProperties")
                .filter(|v| v.as_object().is_some())
            {
                extra.push(more);
            }
            let Some(properties) = schema.get("properties").and_then(Json::as_object) else {
                continue;
            };
            for (name, property) in properties {
                if alt.iter().any(|schema| property_is_false(schema, name)) {
                    continue;
                }
                match fields.iter_mut().find(|field| field.name == *name) {
                    Some(field) => {
                        field.schemas.push(property);
                        field.description = field.description.or_else(|| description(property));
                    }
                    None => fields.push(Field {
                        name: name.clone(),
                        description: description(property),
                        schemas: vec![property],
                    }),
                }
            }
        }
    }
    fields.sort_by(|a, b| a.name.cmp(&b.name));
    View { fields, extra }
}

fn property_is_false(schema: &Json, name: &str) -> bool {
    property(schema, name) == Some(&Json::Bool(false))
}

/// 返回数组元素适用的结构。
pub(super) fn items(schemas: &[&'static Json]) -> Vec<&'static Json> {
    all_alts(schemas)
        .iter()
        .filter(|alt| alt_allows(alt, Kind::Array))
        .flatten()
        .filter_map(|schema| schema.get("items"))
        .collect()
}

/// 返回字符串值可取的枚举值及其描述，没有枚举时为空。
pub(super) fn values(schemas: &[&'static Json]) -> Vec<(&'static str, Option<&'static str>)> {
    let mut out: Vec<(&'static str, Option<&'static str>)> = Vec::new();
    for alt in all_alts(schemas) {
        if !alt_allows(&alt, Kind::String) {
            continue;
        }
        for schema in alt {
            let listed = schema
                .get("enum")
                .and_then(Json::as_array)
                .into_iter()
                .flatten();
            for value in listed.chain(schema.get("const")).filter_map(Json::as_str) {
                if !out.iter().any(|(known, _)| *known == value) {
                    let text = schema.get("description").and_then(Json::as_str);
                    out.push((value, text));
                }
            }
        }
    }
    out
}
