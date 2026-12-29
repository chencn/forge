//! grow 容器：整页排好之后，把页面或外层容器剩下的高度平分给它们，其后的行随之下移。
//!
//! 排版时 grow 容器按零高度占位，所以块的排版结果与可用高度无关，仍可按内容散列重用。
//! 这里的调整按当前高度与新高度之差进行，已调整过的结果可以再次调整。

use super::*;

/// 卡片的内边距上限（逻辑像素），与排版时一致。
const CARD_PAD: f32 = 8.0;

fn is_grower(row: &PageRow) -> bool {
    matches!(row.kind, RowKind::Container { grow: true, .. })
}

/// 块的顶层行中 grow 容器的序号。
fn grower(laid: &Laid) -> Option<usize> {
    laid.rows.iter().position(is_grower)
}

/// 把 `left` 取整后平分成 `count` 份，余数归最后一份。
fn shares(left: f32, count: usize) -> impl Iterator<Item = f32> {
    let each = (left / count.max(1) as f32).floor();
    (0..count).map(move |at| match at + 1 == count {
        true => left - each * (count - 1) as f32,
        false => each,
    })
}

/// 把 `rows[at]` 处的 grow 容器定为高度 `h`，并按新的内部高度调整其内容中的 grow 容器，
/// 返回高度的变化量。`place` 是这一列的容器路径和深度。
fn set_height(
    rows: &mut [PageRow],
    anchors: &mut [Position],
    place: (&[u16; MAX_DEPTH], usize),
    at: usize,
    h: f32,
) -> f32 {
    let (route, depth) = place;
    let old = rows[at].h;
    let own = rows[at].anchor.filter(|&a| {
        anchors.get(usize::from(a)).is_some_and(|pos| {
            pos.route == *route && (pos.row as usize + 1 >= at && pos.row as usize <= at)
        })
    });
    if let Some(a) = own {
        anchors[usize::from(a)].h = h;
    }
    if at > 0
        && matches!(rows[at - 1].kind, RowKind::Activation(_))
        && rows[at - 1].anchor == rows[at].anchor
    {
        rows[at - 1].h = h;
    }
    rows[at].h = h;
    let RowKind::Container {
        card,
        pad,
        content,
        middle,
        ..
    } = &mut rows[at].kind
    else {
        return h - old;
    };
    if card.is_some() {
        *pad = CARD_PAD.min(((h - 1.0) / 2.0).max(0.0));
    }
    let mut inner = *route;
    if depth < MAX_DEPTH {
        inner[depth] = at as u16 + 1;
    }
    let room = (h - 2.0 * *pad).max(0.0);
    if depth < MAX_DEPTH && content.rows.iter().any(is_grower) {
        let content = Arc::make_mut(content);
        content.h = fit_rows(
            &mut content.rows,
            anchors,
            (&inner, depth + 1),
            (content.h, room),
        );
        content.bounds = Laid::bounds(&content.rows);
    }
    if let Some(applied) = middle.as_mut()
        && depth < MAX_DEPTH
    {
        let want = ((room - content.h) / 2.0).floor().max(0.0);
        let delta = want - *applied;
        if delta != 0.0 {
            let content = Arc::make_mut(content);
            content.rows.iter_mut().for_each(|row| row.y += delta);
            content.bounds = Laid::bounds(&content.rows);
            for pos in anchors.iter_mut().filter(|pos| pos.route == inner) {
                pos.y += delta;
            }
            *applied = want;
        }
    }
    h - old
}

/// 一列行 `rows` 当前总高 `total`，把可用高度 `avail` 中其余行用剩的部分平分给其中的 grow 容器，
/// 返回调整后的总高。有标识的节点的位置按路径 `place` 在 `anchors` 中一并调整。
fn fit_rows(
    rows: &mut [PageRow],
    anchors: &mut [Position],
    place: (&[u16; MAX_DEPTH], usize),
    (total, avail): (f32, f32),
) -> f32 {
    let growers: Vec<usize> = (0..rows.len()).filter(|&at| is_grower(&rows[at])).collect();
    let current: f32 = growers.iter().map(|&at| rows[at].h).sum();
    let natural = total - current;
    let sizes: Vec<f32> = shares((avail - natural).max(0.0), growers.len()).collect();
    let mut shift = 0.0;
    let mut shifts = Vec::with_capacity(growers.len());
    for at in 0..rows.len() {
        rows[at].y += shift;
        if let Some(k) = growers.iter().position(|&g| g == at) {
            shift += set_height(rows, anchors, place, at, sizes[k]);
            shifts.push((at, shift));
        }
    }
    if shifts.iter().any(|&(_, shift)| shift != 0.0) {
        for pos in anchors.iter_mut().filter(|pos| pos.route == *place.0) {
            let before = shifts.partition_point(|&(at, _)| at < pos.row as usize);
            if let Some(&(_, shift)) = before.checked_sub(1).and_then(|k| shifts.get(k)) {
                pos.y += shift;
            }
        }
    }
    total + shift
}

/// 块是否含顶层的 grow 容器。
pub(super) fn grows(block: &TopBlock) -> bool {
    grower(&block.laid).is_some()
}

/// 把 `height` 中其余块用剩的高度平分给含 grow 容器的块，重排各块的位置，返回总高度。
/// `ends` 是各块首尾节点的间距类别。
pub(super) fn fit_blocks(blocks: &mut [TopBlock], ends: &[(Gap, Gap)], height: f32) -> f32 {
    let at: Vec<(usize, usize)> = (blocks.iter().enumerate())
        .filter_map(|(i, block)| Some((i, grower(&block.laid)?)))
        .collect();
    let taken: f32 = blocks.iter().map(|block| block.laid.h).sum();
    let natural = taken
        - (at.iter())
            .map(|&(i, row)| blocks[i].laid.rows[row].h)
            .sum::<f32>();
    let gaps: f32 = ends.windows(2).map(|w| between(w[0].1, w[1].0)).sum();
    let sizes: Vec<f32> = shares((height - natural - gaps).max(0.0), at.len()).collect();
    for (&(i, row), size) in at.iter().zip(sizes) {
        if blocks[i].laid.rows[row].h == size {
            continue;
        }
        let laid = Arc::make_mut(&mut blocks[i].laid);
        set_height(
            &mut laid.rows,
            &mut laid.anchors,
            (&[0; MAX_DEPTH], 0),
            row,
            size,
        );
        laid.h = size;
        laid.bounds = Laid::bounds(&laid.rows);
    }
    let mut y = 0.0;
    for (i, block) in blocks.iter_mut().enumerate() {
        if i > 0 {
            y += between(ends[i - 1].1, ends[i].0);
        }
        block.y = y;
        y += block.laid.h;
    }
    y
}
