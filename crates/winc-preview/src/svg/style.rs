//! 样式：属性的继承、`style` 和 CSS 里的声明、元素自己的属性。

use super::*;

/// 递归展开 `var()` 的最大嵌套深度，防止循环引用或恶意嵌套。
const MAX_VAR_DEPTH: usize = 16;
/// 单条声明展开 `var()` 的最大总输出字节数，防止指数级膨胀。
const MAX_VAR_OUTPUT_BYTES: usize = 64 * 1024;
/// 单条声明展开 `var()` 的最大总次数，防止 DAG 扇出耗尽 CPU。
const MAX_VAR_EXPANSIONS: usize = 256;

enum VarStop {
    /// 未定义、循环引用或嵌套过深，允许回退到 `fallback`。
    Skip,
    /// 超过总展开次数或输出字节上限，立即终止整条声明的展开。
    Limit,
}

/// 展开 CSS 值中的 `var(--name)` 与 `var(--name, fallback)`。
///
/// 不含 `var(` 时零分配直接借用原文；引用未定义且无回退值、形成循环引用或超过展开上限时返回 `None`，
/// 调用方跳过该声明以保留优先级较低的值。
pub(super) fn resolve_vars<'v>(
    value: &'v str,
    vars: Option<&HashMap<String, String>>,
) -> Option<Cow<'v, str>> {
    if !value.contains("var(") {
        return Some(Cow::Borrowed(value));
    }
    let mut active = Vec::new();
    let mut steps = 0usize;
    let mut out = String::with_capacity(value.len().min(MAX_VAR_OUTPUT_BYTES));
    expand_vars_into(value, vars, &mut active, 0, &mut steps, &mut out)
        .ok()
        .map(|()| Cow::Owned(out))
}

fn push_var_slice(out: &mut String, slice: &str) -> Result<(), VarStop> {
    if out.len().saturating_add(slice.len()) > MAX_VAR_OUTPUT_BYTES {
        return Err(VarStop::Limit);
    }
    out.push_str(slice);
    Ok(())
}

fn expand_vars_into<'a>(
    input: &str,
    vars: Option<&'a HashMap<String, String>>,
    active: &mut Vec<&'a str>,
    depth: usize,
    steps: &mut usize,
    out: &mut String,
) -> Result<(), VarStop> {
    if depth >= MAX_VAR_DEPTH {
        return Err(VarStop::Skip);
    }
    let mut rest = input;
    while let Some(pos) = rest.find("var(") {
        push_var_slice(out, &rest[..pos])?;
        let after = &rest[pos + 4..];
        let close = matching_paren(after).ok_or(VarStop::Skip)?;
        let args = &after[..close];
        let (name, fallback) = split_var_args(args);
        let name = name.trim();
        if !name.starts_with("--") {
            return Err(VarStop::Skip);
        }
        *steps += 1;
        if *steps > MAX_VAR_EXPANSIONS {
            return Err(VarStop::Limit);
        }
        let saved = out.len();
        let resolved = if let Some((key, val)) = vars.and_then(|m| m.get_key_value(name)) {
            if active.contains(&key.as_str()) {
                Err(VarStop::Skip)
            } else {
                active.push(key.as_str());
                let expanded = expand_vars_into(val, vars, active, depth + 1, steps, out);
                active.pop();
                expanded
            }
        } else {
            Err(VarStop::Skip)
        };
        match resolved {
            Ok(()) => {}
            Err(VarStop::Limit) => return Err(VarStop::Limit),
            Err(VarStop::Skip) => {
                out.truncate(saved);
                let fb = fallback.ok_or(VarStop::Skip)?;
                expand_vars_into(fb.trim(), vars, active, depth + 1, steps, out)?;
            }
        }
        rest = &after[close + 1..];
    }
    push_var_slice(out, rest)
}

/// 返回 `s`（紧跟在 `(` 之后）中与该 `(` 配对的 `)` 的字节偏移。
fn matching_paren(s: &str) -> Option<usize> {
    let mut depth = 1usize;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// 按顶层第一个 `,` 将 `var()` 的参数拆为变量名和可选的回退值。
fn split_var_args(args: &str) -> (&str, Option<&str>) {
    let mut depth = 0usize;
    for (i, c) in args.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => return (&args[..i], Some(&args[i + 1..])),
            _ => {}
        }
    }
    (args, None)
}

/// 将声明列表中的自定义属性（`--*`）合入 `vars`，未使用变量时不分配。
fn collect_vars(declared: &[Declaration], vars: &mut Option<Arc<HashMap<String, String>>>) {
    for (name, value) in declared {
        if name.starts_with("--") {
            let map = Arc::make_mut(vars.get_or_insert_with(Default::default));
            map.insert(name.as_ref().to_owned(), value.trim().to_owned());
        }
    }
}

impl<'a, 'input> Parser<'a, 'input> {
    /// 计算元素 `node` 的样式。
    ///
    /// 先继承父元素 `parent` 的样式，再依次应用属性、`<style>` 里的规则和 `style` 属性，
    /// 后两者覆盖前面的同名声明。
    pub(super) fn props(&mut self, node: Node<'a, 'input>, parent: &Props) -> Props {
        let declared = self.declared(node);
        self.props_from(&declared, parent)
    }

    /// 与 [`Parser::props`] 相同，但声明 `declared` 已经取好。
    ///
    /// [`Parser::declared`] 需要匹配 CSS 规则，同一个元素的继承样式和自有属性共用同一份声明。
    pub(super) fn props_from(&mut self, declared: &[Declaration], parent: &Props) -> Props {
        let mut props = parent.clone();
        // 先收集当前元素声明的自定义属性（`--*`），使同一元素上的 `var()` 可以引用它们。
        collect_vars(declared, &mut props.vars);
        for (name, value) in declared {
            if name.starts_with("--")
                || matches!(
                    name.as_ref(),
                    "style" | "d" | "points" | "href" | "xlink:href" | "id" | "class"
                )
            {
                continue;
            }
            if let Some(resolved) = resolve_vars(value, props.vars.as_deref()) {
                self.apply(&mut props, parent, name, &resolved);
            }
        }
        props
    }

    /// 收集 `node` 及其祖先上声明的 CSS 自定义属性（`--*`），用于渐变色标等按需解析 `var()`。
    pub(super) fn inherited_vars(
        &self,
        node: Node<'a, 'input>,
    ) -> Option<Arc<HashMap<String, String>>> {
        let mut chain: Vec<Node> = node.ancestors().filter(Node::is_element).collect();
        chain.reverse();
        let mut vars = None;
        for n in chain {
            collect_vars(&self.declared(n), &mut vars);
        }
        vars
    }

    /// 返回 `node` 从根元素一路继承下来的样式。
    ///
    /// 裁剪、蒙版、滤镜的内容使用内容所在位置的样式，不使用引用这些内容的元素的样式。
    pub(super) fn inherited(&mut self, node: Node<'a, 'input>) -> Props {
        let mut chain: Vec<Node> = node.ancestors().filter(Node::is_element).collect();
        chain.reverse();
        let mut props = Props::default();
        for n in chain {
            props = self.props(n, &props);
        }
        props
    }

    /// 返回一个元素上写的所有样式声明，按优先级从低到高排列：后面的覆盖前面的。
    ///
    /// 每访问一次元素都要取一遍（`<use>` 每展开一次、渐变每被引用一次也是），而 `d`、
    /// 内嵌图片的 `href` 这类属性值可以达到数 MB，因此只引用原文，不复制。
    pub(super) fn declared(&self, node: Node<'a, 'input>) -> Vec<Declaration<'a>> {
        let mut out: Vec<Declaration<'a>> = node
            .attributes()
            .filter(|a| a.namespace().is_none())
            .map(|a| (Cow::Borrowed(a.name()), a.value()))
            .collect();
        out.extend(
            self.sheet
                .matching(node)
                .map(|(name, value)| (Cow::Borrowed(name), value)),
        );
        if let Some(style) = node.attribute("style") {
            out.extend(css::declarations(style));
        }
        out
    }

    /// 把一条声明 `name: value` 应用到 `props`；字体相关的属性交给 `text::apply_font` 处理。
    fn apply(&mut self, props: &mut Props, parent: &Props, name: &str, value: &str) {
        let value = value.trim();
        if value == "inherit" {
            return;
        }
        let diagonal = self.diagonal();
        match name {
            // 无法解析的声明不生效，保留优先级较低的声明给出的值。
            "fill" => props.fill = paint(value).unwrap_or_else(|| props.fill.clone()),
            "stroke" => props.stroke = paint(value).unwrap_or_else(|| props.stroke.clone()),
            "fill-opacity" => props.fill_opacity = opacity(value),
            "stroke-opacity" => props.stroke_opacity = opacity(value),
            "fill-rule" | "clip-rule" => {
                let rule = if value == "evenodd" {
                    Fill::EvenOdd
                } else {
                    Fill::NonZero
                };
                if name == "fill-rule" {
                    props.fill_rule = rule;
                } else {
                    props.clip_rule = rule;
                }
            }
            "stroke-width" => {
                if let Some(w) = length(value, diagonal).filter(|w| *w >= 0.0) {
                    props.stroke_width = w;
                }
            }
            "stroke-linecap" => {
                props.cap = match value {
                    "round" => Cap::Round,
                    "square" => Cap::Square,
                    _ => Cap::Butt,
                }
            }
            "stroke-linejoin" => {
                props.join = match value {
                    "round" => Join::Round,
                    "bevel" => Join::Bevel,
                    _ => Join::Miter,
                }
            }
            "stroke-miterlimit" => {
                if let Ok(m) = value.parse::<f32>() {
                    props.miter = m.max(1.0);
                }
            }
            "stroke-dasharray" => {
                let mut dashes: Vec<f32> = value
                    .split([',', ' '])
                    .filter(|s| !s.is_empty())
                    .filter_map(|s| length(s, diagonal))
                    .collect();
                if dashes.iter().any(|d| *d < 0.0) || dashes.iter().sum::<f32>() <= 0.0 {
                    dashes.clear();
                } else if dashes.len() % 2 == 1 {
                    dashes.extend_from_within(..);
                }
                props.dashes = dashes.into();
            }
            "stroke-dashoffset" => props.dash_offset = length(value, diagonal).unwrap_or(0.0),
            "color" => {
                if let Some(c) = color(value) {
                    props.color = c;
                }
            }
            "visibility" => props.visible = value == "visible",
            "paint-order" => {
                let words: Vec<&str> = value.split_whitespace().collect();
                let at = |w: &str| words.iter().position(|x| *x == w);
                props.stroke_first = match (at("stroke"), at("fill")) {
                    (Some(s), Some(f)) => s < f,
                    (Some(_), None) => true,
                    _ => false,
                };
            }
            "color-interpolation-filters" => props.filters_linear = value != "sRGB",
            "image-rendering" => {
                props.pixelated = matches!(value, "pixelated" | "crisp-edges" | "optimizeSpeed")
            }
            "marker-start" | "marker-mid" | "marker-end" | "marker" if value != "none" => {
                self.miss(winc_i18n::t!("preview-svg-missing-markers"))
            }
            "animation" | "animation-name" if value != "none" => {
                self.miss(winc_i18n::t!("preview-svg-missing-animation"))
            }
            _ => text::apply_font(&mut props.font, &parent.font, name, value, diagonal),
        }
    }

    /// 返回当前元素自己的（不继承的）属性。
    pub(super) fn own(&self, node: Node<'a, 'input>) -> Own {
        Self::own_from(&self.declared(node))
    }

    /// 与 [`Parser::own`] 相同，但声明 `declared` 已经取好。
    pub(super) fn own_from(declared: &[Declaration]) -> Own {
        let mut own = Own {
            opacity: 1.0,
            shown: true,
            transform: Affine::IDENTITY,
            clip_path: None,
            mask: None,
            filter: None,
            overflow_visible: false,
            non_scaling: false,
            mask_alpha: false,
            blend: filter::Blend::Normal,
        };
        let url = |v: &str| {
            let v = v.trim();
            let inside = v.strip_prefix("url(")?.split_once(')')?.0;
            let id = inside.trim().trim_matches(['"', '\'']);
            Some(id.strip_prefix('#').unwrap_or(id).to_owned())
        };
        for &(ref name, value) in declared {
            match name.as_ref() {
                "opacity" => own.opacity = opacity(value),
                "display" => own.shown = value.trim() != "none",
                "transform" => own.transform = transform(value),
                "clip-path" => own.clip_path = url(value),
                "mask" => own.mask = url(value),
                "filter" => {
                    own.filter = match value.trim() {
                        "none" | "" => None,
                        v if v.starts_with("url(") => url(v).map(FilterRef::Url),
                        v => Some(FilterRef::Functions(v.to_owned())),
                    }
                }
                "overflow" => own.overflow_visible = matches!(value.trim(), "visible" | "auto"),
                "vector-effect" => own.non_scaling = value.trim() == "non-scaling-stroke",
                "mask-type" => own.mask_alpha = value.trim() == "alpha",
                "mix-blend-mode" => own.blend = filter::blend_mode(value),
                _ => {}
            }
        }
        own
    }
}

#[cfg(test)]
#[test]
fn resolve_vars_rejects_exponential_dag_and_keeps_valid_fallback() {
    let mut vars = HashMap::new();
    let names: Vec<String> = (0..14).map(|i| format!("--v{i}")).collect();
    for i in 0..13 {
        let next = &names[i + 1];
        vars.insert(
            names[i].clone(),
            format!("var({next}) var({next}) var({next}) var({next})"),
        );
    }
    vars.insert(names[13].clone(), "0123456789".to_owned());
    assert_eq!(resolve_vars("var(--v0)", Some(&vars)), None);

    let mut simple = HashMap::new();
    simple.insert("--fg".to_owned(), "#fff".to_owned());
    assert_eq!(
        resolve_vars("var(--missing, var(--fg))", Some(&simple)).as_deref(),
        Some("#fff")
    );
}
