//! 节点的共享内容、索引和分块容器的存储用量。

use super::*;

impl Payload {
    pub(super) fn new(kind: NodeKind) -> Self {
        let mut hash = DefaultHasher::new();
        kind.hash(&mut hash);
        let mut names = Vec::new();
        let mut collect = |source: &MediaSource| {
            if let MediaSource::Key(name, _) = source {
                names.push(name.clone());
            }
        };
        match &kind {
            NodeKind::Media(m) => collect(&m.source),
            NodeKind::Box {
                backdrop: Some(m), ..
            } => collect(&m.source),
            NodeKind::Anim(a) => a.frames.iter().for_each(|m| collect(&m.source)),
            NodeKind::Typeset(t) => t.images.iter().for_each(|i| collect(&i.source)),
            _ => {}
        }
        names.sort_unstable();
        names.dedup();
        let linked = match &kind {
            NodeKind::Rich(r) => r
                .runs()
                .enumerate()
                .filter_map(|(i, (_, s))| s.link.as_ref().map(|_| i))
                .take(super::super::MAX_SPAN_LINKS)
                .collect(),
            _ => Box::default(),
        };
        Self {
            linked,
            kind,
            digest: hash.finish(),
            names: names.into(),
        }
    }
}

impl PageNode {
    /// 按单节点分块预留子项指针、共享计数、分配开销和最深路径的索引空间。
    pub(in crate::app::plugins) fn overhead(id: Option<&str>) -> usize {
        size_of::<PageNode>()
            + size_of::<Payload>()
            + 256
            + id.map_or(0, |id| id.len() + 384 + (MAX_DEPTH + 1) * size_of::<u16>())
    }

    /// 子树是否含图片名称。
    pub(in crate::app::plugins) fn named_images(&self) -> bool {
        self.totals.keyed != 0
    }
}

fn strings(items: &[String]) -> usize {
    size_of_val(items) + items.iter().map(|s| s.capacity() + 16).sum::<usize>()
}

impl NodeKind {
    /// 内联字段已经随节点计量，只补充独立分配的空间。
    pub(super) fn storage(&self) -> usize {
        let caption = |c: &Caption| c.label.capacity() + c.tip.as_ref().map_or(0, |s| 16 + s.len());
        match self {
            Self::Heading(s)
            | Self::Text(s)
            | Self::Muted(s)
            | Self::Link { text: s, .. }
            | Self::Progress { text: s, .. } => s.capacity(),
            Self::Code {
                text,
                language,
                action,
            } => {
                text.capacity() + language.capacity() + action.as_ref().map_or(0, CodeAction::bytes)
            }
            Self::Rich(rich) => rich.text.capacity(),
            Self::Tabs { titles, .. } => {
                strings(titles) + (titles.capacity() - titles.len()) * size_of::<String>()
            }
            Self::List { items, .. } => {
                strings(items) + (items.capacity() - items.len()) * size_of::<String>()
            }
            Self::DocumentView(spec) => spec.tools.as_deref().map_or(0, |list| {
                32 + size_of_val(list) + list.iter().map(|t| t.bytes()).sum::<usize>()
            }),
            Self::Canvas(spec) => spec.label.as_ref().map_or(0, |label| 16 + label.len()),
            Self::Button { text, tooltip, .. } => {
                text.capacity() + tooltip.as_ref().map_or(0, String::capacity)
            }
            Self::Input {
                caption: c,
                value,
                placeholder,
                language,
                ..
            } => {
                caption(c)
                    + 64
                    + value.capacity()
                    + placeholder.capacity()
                    + language.as_ref().map_or(0, |s| 16 + s.len())
            }
            Self::Control(c, widget) => {
                caption(c)
                    + match widget {
                        Widget::Select {
                            options, selected, ..
                        } => strings(options) + selected.capacity() * size_of::<u16>(),
                        _ => 0,
                    }
            }
            Self::Tree(tree) => tree.bytes(),
            _ => 0,
        }
    }
}

impl PageTree {
    /// 按索引桶、路径和冲突分支的复制上界预留本轮用量。
    pub(in crate::app::plugins) fn copy_budget(
        &self,
        id: &str,
        replacement: Option<&PageNode>,
    ) -> usize {
        let mut bytes = self.nodes() * 128
            + replacement.map_or(0, |n| n.nodes() * PageNode::overhead(Some("")));
        let mut nodes = &self.roots;
        if let Some(path) = self.path(id) {
            for &index in &path[..path.len() - 1] {
                let node = &nodes[usize::from(index)];
                bytes += PageNode::overhead(None) + 1024 + node.kind.storage();
                nodes = node.children();
            }
        }
        bytes + 1024
    }
}
