//! mermaid 解析的测试：流程图的形状与连线、状态图、时序图的事件、饼图、类图、实体关系图、
//! 思维导图、Git 提交图、甘特图，以及不受支持的图。

use super::*;

#[test]
fn too_many_edges_are_left_as_source() {
    // `A & B --> C & D` 生成两组节点数之积条连线：20 × 20 = 400 条低于上限，正常绘制；
    // 30 × 30 = 900 条超过上限，不绘制，按代码块显示原文。
    let chain = |n: usize| {
        let group = |side: &str| {
            (0..n)
                .map(|i| format!("{side}{i}"))
                .collect::<Vec<_>>()
                .join(" & ")
        };
        format!("graph LR\n{} --> {}", group("a"), group("b"))
    };
    let Some(Diagram::Flow(flow)) = parse(&chain(20)) else {
        panic!("400 条连线应当照常画");
    };
    assert_eq!((flow.nodes.len(), flow.edges.len()), (40, 400));
    assert_eq!(parse(&chain(30)), None);
}

#[test]
fn flowchart_preserves_semicolons_and_entities_in_labels_and_inline_header() {
    let Some(Diagram::Flow(flow)) = parse("flowchart LR; A[\"x #lt; y; z\"] -->|a; b| B") else {
        panic!("expected flowchart");
    };
    assert_eq!(flow.dir, Dir::Right);
    assert_eq!(flow.nodes.len(), 2);
    assert_eq!(flow.nodes[0].label, "x < y; z");
    assert_eq!(flow.edges.len(), 1);
    assert_eq!(flow.edges[0].label, "a; b");
}

#[test]
fn excessive_nodes_or_subgraph_nesting_returns_none() {
    let nodes = (0..=MAX_NODES)
        .map(|i| format!("N{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(parse(&format!("graph TD\n{nodes}")), None);

    let mut nested = String::from("graph TD\n");
    for i in 0..=MAX_NESTING {
        nested.push_str(&format!("subgraph G{i}\n"));
    }
    nested.push_str("A\n");
    for _ in 0..=MAX_NESTING {
        nested.push_str("end\n");
    }
    assert_eq!(parse(&nested), None);
}
