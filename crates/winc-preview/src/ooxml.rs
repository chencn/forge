//! Office Open XML 包（xlsx、docx、pptx）的公共部分：按路径解压其中的文件、解析 XML、
//! 读关系文件，以及 docx 与 pptx 共用的图片、图表（`DrawingML` Chart）转换。
//!
//! 包是一个 zip 压缩包，各文件之间的引用写在 `_rels` 目录下的关系文件里；格式见 ECMA-376
//! 第 2 部分（Open Packaging Conventions）。

use std::collections::HashMap;
use std::sync::Arc;

use roxmltree::{Document, Node};
use winc_i18n::t;

use crate::convert::{escape, html_attr, link_target, previewable_image};
use crate::zip::Archive;

/// 转换为表格的图表最多的分类数：超过时表格过长，改为只列出标题和数据组。
///
/// 取自调参：50 行的表格约占预览的两屏，再长时逐行阅读数据已不如查看原图表。
const MAX_CHART_ROWS: usize = 50;

/// 返回 `node` 本地名称为 `name` 的属性，不区分命名空间。
pub(crate) fn attr<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == name)
        .map(|a| a.value())
}

/// 返回 `node` 中引用关系编号的属性（`r:id`、`r:embed`）：命名空间为关系命名空间。
pub(crate) fn rel_attr<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| {
            a.name() == name
                && a.namespace()
                    .is_some_and(|ns| ns.ends_with("/relationships"))
        })
        .map(|a| a.value())
}

/// 返回 `node` 中本地名称为 `name` 的第一个子元素。
pub(crate) fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|n| n.tag_name().name() == name)
}

/// 解析 6 位十六进制 RGB 字符串（如 `"2563EB"` 或 `"#2563EB"`）。
pub(crate) fn parse_hex_rgb(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let val = u32::from_str_radix(s, 16).ok()?;
    Some([
        ((val >> 16) & 0xff) as u8,
        ((val >> 8) & 0xff) as u8,
        (val & 0xff) as u8,
    ])
}

/// 解压包中的 `path`；没有该文件时返回 `None`。
pub(crate) fn part(archive: &Archive<'_>, path: &str) -> Result<Option<Vec<u8>>, String> {
    archive
        .read(path)
        .transpose()
        .map_err(|_| t!("preview-office-damaged", part = path.to_owned()))
}

/// 把 `bytes` 解析成 XML；`path` 用于报错，也是包中的路径。
pub(crate) fn parse<'a>(bytes: &'a [u8], path: &str) -> Result<Document<'a>, String> {
    let damaged = || t!("preview-office-damaged", part = path.to_owned());
    let text = text(bytes, path)?;
    // 嵌套过深的文件不解析，原因见 `xml::MAX_NESTING`。
    if crate::xml::nesting_exceeds(text, crate::xml::MAX_NESTING) {
        return Err(damaged());
    }
    Document::parse(text).map_err(|_| damaged())
}

/// 返回 `bytes` 作为 UTF-8 文字的内容，不含字节顺序标记；`path` 用于报错，也是包中的路径。
pub(crate) fn text<'a>(bytes: &'a [u8], path: &str) -> Result<&'a str, String> {
    let damaged = || t!("preview-office-damaged", part = path.to_owned());
    let text = std::str::from_utf8(bytes).map_err(|_| damaged())?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text))
}

/// 包关系（`_rels/.rels`）中主文档（工作簿、文字文档）在包中的路径。
pub(crate) fn package_target(archive: &Archive<'_>) -> Option<String> {
    let bytes = archive.read("_rels/.rels")?.ok()?;
    let doc = parse(&bytes, "_rels/.rels").ok()?;
    let node = doc.descendants().find(|n| {
        n.tag_name().name() == "Relationship"
            && n.attribute("Type")
                .is_some_and(|t| t.ends_with("/officeDocument"))
    })?;
    Some(resolve("", node.attribute("Target")?))
}

/// `source` 的关系文件（同目录下 `_rels/<文件名>.rels`）中的各条关系。
///
/// 每项是关系编号到（关系类型，目标）的映射：包内的目标是包中的路径，外部目标（超链接）是
/// 原样的地址；没有关系文件时为空。
pub(crate) fn relations(
    archive: &Archive<'_>,
    source: &str,
) -> Result<HashMap<String, (String, String)>, String> {
    let (dir, file) = source.rsplit_once('/').unwrap_or(("", source));
    let path = if dir.is_empty() {
        format!("_rels/{file}.rels")
    } else {
        format!("{dir}/_rels/{file}.rels")
    };
    let Some(bytes) = part(archive, &path)? else {
        return Ok(HashMap::new());
    };
    let doc = parse(&bytes, &path)?;
    Ok(doc
        .descendants()
        .filter(|n| n.tag_name().name() == "Relationship")
        .filter_map(|n| {
            let id = n.attribute("Id")?.to_owned();
            let kind = n.attribute("Type").unwrap_or_default().to_owned();
            let target = n.attribute("Target")?;
            // 外部目标（超链接的网址）不在包内，原样保留。
            let target = if n.attribute("TargetMode") == Some("External") {
                target.to_owned()
            } else {
                resolve(dir, target)
            };
            Some((id, (kind, target)))
        })
        .collect())
}

/// 关系目标 `target` 在包中的路径：以 `/` 开头的从包的根起算，否则相对目录 `dir`。
pub(crate) fn resolve(dir: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        dir.split('/').filter(|p| !p.is_empty()).collect()
    };
    for piece in target.split('/') {
        match piece {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(piece),
        }
    }
    parts.join("/")
}

/// 嵌入包内路径为 `path` 的图片，返回用于 Markdown 预览的 HTML 片段；不支持的图片格式返回斜体提示。
pub(crate) fn image_markdown(
    archive: &Archive<'_>,
    media: &mut Vec<(String, Arc<[u8]>)>,
    path: &str,
    alt: &str,
    width: Option<u64>,
) -> String {
    let name = path.rsplit('/').next().unwrap_or(path).to_owned();
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !previewable_image(&ext) {
        let message = t!(
            "preview-docx-image-unsupported",
            name = name,
            format = ext.to_uppercase()
        );
        let mut text = String::new();
        escape(&message, &mut text);
        return format!("<i>{text}</i>");
    }
    if !media.iter().any(|(url, _)| url == path)
        && let Some(Ok(bytes)) = archive.read(path)
    {
        media.push((path.to_owned(), bytes.into()));
    }
    let width = width.map_or(String::new(), |w| format!(" width=\"{w}\""));
    format!(
        "<img src=\"{}\" alt=\"{}\"{width}>",
        html_attr(&link_target(path)),
        html_attr(alt)
    )
}

/// 转换包中 `path` 处的 `DrawingML` 图表：饼图转换为 mermaid 饼图，分类不多的图表转换为表格，
/// 其余只列出标题和各组数据的名称。`fallback` 是图表对象上写的标题。
pub(crate) fn chart(archive: &Archive<'_>, path: &str, fallback: Option<&str>) -> String {
    let Some(data) = parse_chart(archive, path, fallback) else {
        return String::new();
    };
    let categories = data
        .series
        .first()
        .map_or(&[][..], |s| s.categories.as_slice());

    // 饼图、圆环图：第一组数据画成 mermaid 饼图。
    if matches!(
        data.kind.as_str(),
        "pieChart" | "pie3DChart" | "doughnutChart"
    ) && let Some(first) = data.series.first()
        && !first.values.is_empty()
    {
        let quote = |s: &str| s.replace('"', "'");
        let mut text = String::from("```mermaid\npie");
        if !data.title.is_empty() {
            text.push_str(&format!(" title {}", quote(&data.title)));
        }
        text.push('\n');
        for (k, value) in first.values.iter().enumerate() {
            let name = first
                .categories
                .get(k)
                .cloned()
                .unwrap_or_else(|| (k + 1).to_string());
            text.push_str(&format!("    \"{}\" : {value}\n", quote(&name)));
        }
        text.push_str("```");
        return text;
    }

    let mut heading = String::new();
    let caption = if data.title.is_empty() {
        t!("preview-docx-chart").to_owned()
    } else {
        t!("preview-docx-chart-titled", title = data.title.clone())
    };
    heading.push_str("<b>");
    escape(&caption, &mut heading);
    heading.push_str("</b>");

    // 散点图没有分类；分类太多时表格过长。
    let tabular = data.kind != "scatterChart"
        && !categories.is_empty()
        && categories.len() <= MAX_CHART_ROWS
        && !data.series.is_empty();
    if !tabular {
        let names: Vec<String> = data
            .series
            .iter()
            .enumerate()
            .map(|(k, s)| s.name.clone().unwrap_or_else(|| (k + 1).to_string()))
            .collect();
        let summary = t!(
            "preview-docx-chart-series",
            count = data.series.len().to_string(),
            names = names.join("、")
        );
        let mut text = format!("> {heading}<br>");
        escape(&summary, &mut text);
        return text;
    }
    let cell = |s: &str| {
        let mut out = String::new();
        escape(s, &mut out);
        out
    };
    let mut text = format!(
        "{heading}\n\n| {} |",
        cell(t!("preview-docx-chart-category"))
    );
    for (k, s) in data.series.iter().enumerate() {
        let name = s.name.clone().unwrap_or_else(|| (k + 1).to_string());
        text.push_str(&format!(" {} |", cell(&name)));
    }
    text.push_str("\n|");
    text.push_str(&" --- |".repeat(data.series.len() + 1));
    for (k, category) in categories.iter().enumerate() {
        text.push_str(&format!("\n| {} |", cell(category)));
        for s in &data.series {
            let value = s.values.get(k).cloned().unwrap_or_default();
            text.push_str(&format!(" {} |", cell(&value)));
        }
    }
    text
}

/// 解析出的 `DrawingML` 图表数据，供 docx Markdown 与 pptx 矢量渲染共用。
pub(crate) struct ChartData {
    /// 图表元素名（`pieChart`、`barChart`、`lineChart` 等）。
    pub(crate) kind: String,
    /// 图表标题（不含坐标轴标题）。
    pub(crate) title: String,
    /// 各组数据。
    pub(crate) series: Vec<ChartSeries>,
}

/// 图表中的一组数据。
pub(crate) struct ChartSeries {
    /// 数据组的名称。
    pub(crate) name: Option<String>,
    /// 各分类（散点图为横坐标）的文字。
    pub(crate) categories: Vec<String>,
    /// 各分类的数值，按图表中缓存的文字。
    pub(crate) values: Vec<String>,
}

/// 解析包中 `path` 处的 `DrawingML` 图表；文件缺失或 XML 损坏时返回 `None`。
pub(crate) fn parse_chart(
    archive: &Archive<'_>,
    path: &str,
    fallback: Option<&str>,
) -> Option<ChartData> {
    let bytes = archive.read(path)?.ok()?;
    let doc = parse(&bytes, path).ok()?;
    let root = doc.root_element();
    // 图表本身的标题是 `<c:chart>` 的直接子元素；坐标轴的标题在各坐标轴之下，不取。
    let title: String = child(root, "chart")
        .and_then(|c| child(c, "title"))
        .map(|t| {
            t.descendants()
                .filter(|n| n.tag_name().name() == "t")
                .filter_map(|n| n.text())
                .collect()
        })
        .filter(|t: &String| !t.trim().is_empty())
        .or_else(|| fallback.map(str::to_owned))
        .unwrap_or_default();
    let plot = root
        .descendants()
        .find(|n| n.tag_name().name().ends_with("Chart") && n.tag_name().name() != "chart");
    let kind = plot
        .map(|p| p.tag_name().name())
        .unwrap_or_default()
        .to_owned();
    let series: Vec<ChartSeries> = plot
        .map(|p| {
            p.children()
                .filter(|n| n.tag_name().name() == "ser")
                .map(ChartSeries::read)
                .collect()
        })
        .unwrap_or_default();
    Some(ChartData {
        kind,
        title,
        series,
    })
}

impl ChartSeries {
    /// 读取 `<c:ser>`：名称、分类与数值都取图表中缓存的值（`strCache`、`numCache`）。
    fn read(ser: Node<'_, '_>) -> ChartSeries {
        let points = |name: &str| -> Vec<String> {
            let Some(node) = child(ser, name) else {
                return Vec::new();
            };
            let mut points: Vec<(usize, String)> = node
                .descendants()
                .filter(|n| n.tag_name().name() == "pt")
                .filter_map(|pt| {
                    let idx = attr(pt, "idx")?.parse().ok()?;
                    Some((idx, child(pt, "v")?.text()?.to_owned()))
                })
                .collect();
            points.sort_by_key(|(idx, _)| *idx);
            points.into_iter().map(|(_, v)| v).collect()
        };
        let name = child(ser, "tx").and_then(|tx| {
            tx.descendants()
                .find(|n| n.tag_name().name() == "v")
                .and_then(|n| n.text())
                .map(str::to_owned)
        });
        let categories = match points("cat") {
            c if c.is_empty() => points("xVal"),
            c => c,
        };
        let values = match points("val") {
            v if v.is_empty() => points("yVal"),
            v => v,
        };
        ChartSeries {
            name,
            categories,
            values,
        }
    }
}
