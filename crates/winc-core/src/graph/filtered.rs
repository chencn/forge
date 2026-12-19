//! 只列出部分提交时的提交图连线：每个列出的提交连到最近的、同样列出的祖先。

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::Link;

/// 判断一个祖先能否经另一个祖先到达时最多访问的提交数（个）。
///
/// 超出时保留连线，只多画一条可由其他线到达的线。常见的合并只需访问数个提交；取 512 使
/// 总耗时与历史长度成正比。
const REDUCE_LIMIT: usize = 512;

/// 返回 `shown` 中各提交的连线。
///
/// `history` 是完整的历史，每项为提交号及其父提交，子提交排在父提交之前。能经另一个祖先到达
/// 的祖先不单独连线。父提交不在 `history` 中时（历史的边界）不连线。
pub fn links<'a>(
    history: &[(&'a str, Vec<&'a str>)],
    shown: &HashSet<&str>,
) -> HashMap<&'a str, Vec<Link>> {
    let index: HashMap<&str, usize> = (history.iter().enumerate())
        .map(|(i, (oid, _))| (*oid, i))
        .collect();
    // 各提交向上代表它的列出提交（下标）：列出的是自身，其余取父提交代表的并集。
    let mut stands: Vec<Rc<[usize]>> = vec![Rc::from([]); history.len()];
    // 列出的提交到它的连线终点（下标），供约简时沿连线查找。
    let mut targets: HashMap<usize, Rc<[usize]>> = HashMap::new();
    let mut out = HashMap::new();
    for (i, (oid, parents)) in history.iter().enumerate().rev() {
        // 父提交排在后面，已经处理过。
        let parents: Vec<usize> = (parents.iter())
            .filter_map(|p| index.get(p).copied().filter(|&p| p > i))
            .collect();
        let reached: Rc<[usize]> = match parents.as_slice() {
            [only] => Rc::clone(&stands[*only]),
            _ => {
                let mut union = Vec::new();
                for &parent in &parents {
                    for &at in stands[parent].iter() {
                        if !union.contains(&at) {
                            union.push(at);
                        }
                    }
                }
                reduce(&mut union, &targets);
                union.into()
            }
        };
        if !shown.contains(oid) {
            stands[i] = reached;
            continue;
        }
        let links = reached.iter().map(|&at| Link {
            oid: history[at].0.to_owned(),
            skips: !parents.contains(&at),
        });
        out.insert(*oid, links.collect());
        targets.insert(i, reached);
        stands[i] = Rc::from([i]);
    }
    out
}

/// 移除 `union` 中可以沿连线从另一项到达的提交。
fn reduce(union: &mut Vec<usize>, targets: &HashMap<usize, Rc<[usize]>>) {
    let Some(&oldest) = union.iter().max() else {
        return;
    };
    if union.len() < 2 {
        return;
    }
    let mut seen = HashSet::new();
    let mut stack: Vec<usize> = union.clone();
    let mut below = HashSet::new();
    while let Some(at) = stack.pop() {
        for &next in targets.get(&at).into_iter().flat_map(|t| t.iter()) {
            below.insert(next);
            // 祖先的下标更大：超过最早一项的提交不可能到达任何一项。
            if next <= oldest && seen.len() < REDUCE_LIMIT && seen.insert(next) {
                stack.push(next);
            }
        }
    }
    union.retain(|at| !below.contains(at));
}
