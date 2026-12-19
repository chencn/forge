//! 提交的分支和标签徽章、作者头像。
//!
//! 徽章由提交的引用逐个生成（当前分支、本地分支、远程分支、标签），再按可用宽度排成一行；
//! 排不下的收成「+N」。头像按邮箱哈希取调色板里的颜色，同一个作者的颜色固定。

use super::*;
use crate::icons::RefMark;

/// 一个引用徽章。
#[derive(Debug, Clone, PartialEq)]
pub(in crate::view::git) struct Badge {
    /// 远程名前缀（纯远程分支的 `origin/`），以更淡的字色绘制，与分支名主体区分。
    pub prefix: Option<String>,
    /// 徽章上的文字主体。
    pub text: String,
    /// 底色。
    pub fill: Color,
    /// 文字和图标的颜色。
    pub ink: Color,
    /// 前缀文字的颜色。
    pub prefix_ink: Color,
    /// 文字前面的图标，表明引用的种类；收起的「+N」没有图标。
    pub mark: Option<RefMark>,
    /// 对应 `commit.labels()` 中的下标；收起的「+N」为 `None`。
    pub label_index: Option<usize>,
    /// 名称是否经过截短（用于悬停提示完整名称）。
    pub truncated: bool,
}

impl Badge {
    /// 返回徽章中文字部分（前缀 + 主体）的宽度（逻辑像素）。
    fn text_width(&self, frame: &mut Frame<'_>, size: f32) -> f32 {
        let prefix = self
            .prefix
            .as_deref()
            .map_or(0.0, |p| frame.measure(Font::ui(size), p));
        prefix + frame.measure(Font::ui(size), &self.text)
    }

    /// 返回徽章的总宽度（逻辑像素）：文字加两侧留白，有图标时再加图标的位置。
    pub(super) fn total_width(&self, frame: &mut Frame<'_>, size: f32) -> f32 {
        self.text_width(frame, size) + self.pad()
    }

    /// 返回徽章中文字以外的宽度（逻辑像素）。
    pub(super) fn pad(&self) -> f32 {
        BADGE_PAD + self.mark.map_or(0.0, |_| BADGE_MARK)
    }
}

/// 徽章中文字两侧留白的总和（逻辑像素），两侧各一半。
const BADGE_PAD: f32 = 12.0;
/// 徽章中图标占的宽度（逻辑像素）：图标宽 9，与文字相隔 3。
const BADGE_MARK: f32 = 12.0;

/// 将远程分支名（如 `origin/feat`）拆为 `(Some("origin/"), "feat")`；非远程或不含 `/` 时前缀为 `None`。
pub(super) fn split_remote(name: &str) -> (Option<String>, String) {
    match name.split_once('/') {
        Some((rem, branch)) => (Some(format!("{rem}/")), branch.to_owned()),
        None => (None, name.to_owned()),
    }
}

/// 将带可选远程前缀的文字适配到可用宽度 `avail`（逻辑像素）内，返回 `(前缀, 主体, 是否截短)`。
///
/// 前缀之外仍留得下可读分支名时保留远程前缀并对主体做中间省略；空间极窄时整体中间省略。
pub(super) fn fit_prefixed(
    frame: &mut Frame<'_>,
    prefix: Option<&str>,
    text: &str,
    size: f32,
    avail: f32,
) -> (Option<String>, String, bool) {
    let pfx_w = prefix.map_or(0.0, |p| frame.measure(Font::ui(size), p));
    if pfx_w + frame.measure(Font::ui(size), text) <= avail {
        return (prefix.map(str::to_owned), text.to_owned(), false);
    }
    if let Some(pfx) = prefix {
        if avail - pfx_w >= 44.0 {
            return (
                Some(pfx.to_owned()),
                ellipsize(frame, text, size, avail - pfx_w).into_owned(),
                true,
            );
        }
        let full = format!("{pfx}{text}");
        return (
            None,
            ellipsize(frame, &full, size, avail).into_owned(),
            true,
        );
    }
    (None, ellipsize(frame, text, size, avail).into_owned(), true)
}

/// 返回一个提交的各个引用徽章。
///
/// 当前分支铺强调色；和远程分支在同一个提交上（已经同步）的本地分支只画一个，后面写
/// 远程名；纯远程分支在多远程或详情/弹窗视图（`compact_remote` 为 `false`）时将远程前缀
/// （`origin/`）与分支名分层着色，单远程列表视图（`compact_remote` 为 `true`）时省略重复的
/// 远程前缀，由远程图标标识来源；标签用警告淡色。每个徽章前面有表明种类的图标。
pub(in crate::view::git) fn badges(
    p: &Palette,
    commit: &Commit,
    compact_remote: bool,
) -> Vec<Badge> {
    let soft = |c: Color| c.alpha(c.a * 0.16);
    commit
        .labels()
        .into_iter()
        .enumerate()
        .map(|(i, (r, remote))| {
            let (fill, ink, mark) = match r {
                Ref::Detached => (p.accent_fill, p.text_on_accent, RefMark::Commit),
                Ref::Head(_) => (p.accent_fill, p.text_on_accent, RefMark::Branch),
                Ref::Branch(_) => (soft(p.accent), p.accent, RefMark::Branch),
                Ref::Remote(_) => (soft(p.text_muted), p.text_muted, RefMark::Remote),
                Ref::Tag(_) => (soft(p.warning), p.warning, RefMark::Tag),
            };
            let (prefix, text, prefix_ink) = match r {
                Ref::Remote(name) => {
                    let (pfx, branch) = split_remote(name);
                    if compact_remote {
                        (None, branch, ink)
                    } else {
                        let pfx_ink = if pfx.is_some() { p.text_dim } else { ink };
                        (pfx, branch, pfx_ink)
                    }
                }
                _ => (None, r.label(remote), ink),
            };
            Badge {
                prefix,
                text,
                fill,
                ink,
                prefix_ink,
                mark: Some(mark),
                label_index: Some(i),
                truncated: false,
            }
        })
        .collect()
}

/// 把一行引用徽章排进宽度 `room`（逻辑像素），返回排好的徽章。
///
/// 空间足够时写全名；放不下时按均分宽度或 [`BADGE_MAX`]（取较大者）从中间省略，保留分支
/// 名称头尾以便区分同前缀的长分支；余下连 [`BADGE_MIN`] 都放不下时收成一个淡色的「+N」。
pub(in crate::view::git) fn fit_badges(
    app: &App,
    frame: &mut Frame<'_>,
    badges: &[Badge],
    room: f32,
) -> Vec<Badge> {
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    if badges_width(app, frame, badges) <= room {
        return badges.to_vec();
    }
    let share = (room - BADGE_GAP * badges.len().saturating_sub(1) as f32) / badges.len() as f32;
    let max = BADGE_MAX.max(share);
    let more_w = |frame: &mut Frame<'_>, n: usize| {
        frame.measure(Font::ui(size), &format!("+{n}")) + BADGE_PAD
    };
    let mut out = Vec::new();
    let mut used = 0.0;
    for (i, badge) in badges.iter().enumerate() {
        let left = badges.len() - i - 1;
        // 后面还有徽章时给「+N」留出地方。
        let reserve = if left > 0 {
            more_w(frame, left) + BADGE_GAP
        } else {
            0.0
        };
        let fits = (room - used - reserve).max(0.0).min(max);
        let full = badge.total_width(frame, size);
        if i > 0 && full.min(max) > fits && fits < BADGE_MIN {
            let soft = p.text_muted.alpha(p.text_muted.a * 0.16);
            out.push(Badge {
                prefix: None,
                text: format!("+{}", badges.len() - i),
                fill: soft,
                ink: p.text_muted,
                prefix_ink: p.text_muted,
                mark: None,
                label_index: None,
                truncated: true,
            });
            return out;
        }
        let avail = (fits - badge.pad()).max(0.0);
        let (prefix, text, truncated) =
            fit_prefixed(frame, badge.prefix.as_deref(), &badge.text, size, avail);
        let fitted = Badge {
            prefix,
            text,
            truncated,
            ..badge.clone()
        };
        used += fitted.total_width(frame, size) + BADGE_GAP;
        out.push(fitted);
    }
    out
}

/// [`fit_badges`] 排好的一行徽章的总宽（逻辑像素），不含最后一个后面的间隔。
pub(in crate::view::git) fn badges_width(
    app: &App,
    frame: &mut Frame<'_>,
    badges: &[Badge],
) -> f32 {
    let size = app.fonts.ui_small;
    let total: f32 = badges
        .iter()
        .map(|b| b.total_width(frame, size) + BADGE_GAP)
        .sum();
    (total - BADGE_GAP).max(0.0)
}

/// 从 `x` 起画 [`fit_badges`] 排好的一行徽章。
pub(in crate::view::git) fn draw_badges(
    app: &App,
    frame: &mut Frame<'_>,
    (x, row): (f32, Rect),
    badges: &[Badge],
    clip: Rect,
) {
    let mut x = x;
    for badge in badges {
        x = draw_badge(app, frame, (x, row), badge, clip).right() + BADGE_GAP;
    }
}

/// 在日志提交行中绘制一行徽章，并为每个徽章记录独立命中范围（`RefBadge` / `RefsMore`）和悬停高亮。
pub(super) fn draw_log_badges(
    app: &App,
    frame: &mut Frame<'_>,
    (x, row, row_index): (f32, Rect, usize),
    badges: &[Badge],
    clip: Rect,
    hits: &mut Vec<(Rect, LogTarget)>,
) {
    let mut x = x;
    let popover_oid = app.git.log.refs_popover.as_ref().map(|p| p.oid.as_str());
    let row_oid = app
        .log_view()
        .and_then(|v| v.commits.get(row_index))
        .map(|c| c.oid.as_str());
    let popover_here = popover_oid.is_some() && popover_oid == row_oid;
    for badge in badges {
        let rect = draw_badge(app, frame, (x, row), badge, clip);
        let target = match badge.label_index {
            Some(idx) => LogTarget::RefBadge(row_index, idx),
            None => LogTarget::RefsMore(row_index),
        };
        let active = app.pointer.hover == Hover::Log(target)
            || (badge.label_index.is_none() && popover_here);
        if active {
            frame.rect_clipped(rect, 4.0, badge.ink.alpha(badge.ink.a * 0.16), clip);
        }
        let hit = rect.intersect(clip);
        if hit.w > 0.0 && hit.h > 0.0 {
            hits.push((hit, target));
        }
        x = rect.right() + BADGE_GAP;
    }
}

/// 画一个圆角小徽章，高为行高减 6 逻辑像素、最多 18 逻辑像素（取自调参）；返回徽章矩形。
pub(super) fn draw_badge(
    app: &App,
    frame: &mut Frame<'_>,
    (x, row): (f32, Rect),
    badge: &Badge,
    clip: Rect,
) -> Rect {
    let size = app.fonts.ui_small;
    let w = badge.total_width(frame, size);
    let h = (row.h - 6.0).min(18.0);
    let rect = Rect::new(x, (row.y + (row.h - h) / 2.0).round(), w, h);
    frame.rect_clipped(rect, 4.0, badge.fill, clip);
    let mut text_x = x + BADGE_PAD / 2.0;
    if let Some(mark) = badge.mark {
        let center = (text_x + 4.5, rect.y + rect.h / 2.0);
        icons::ref_mark(frame, mark, center, badge.ink, clip);
        text_x += BADGE_MARK;
    }
    if let Some(prefix) = &badge.prefix {
        text_x = ui_text_small(frame, app, text_x, rect, prefix, badge.prefix_ink, clip);
    }
    ui_text_small(frame, app, text_x, rect, &badge.text, badge.ink, clip);
    rect
}

/// 作者的小头像：一个按邮箱取色的圆，里面是名字的第一个字。
///
/// 邮箱按 djb2 哈希（初值 5381、乘 33 再异或）取调色板里的颜色，同一个作者的颜色固定。
pub(super) fn draw_avatar(
    app: &App,
    frame: &mut Frame<'_>,
    commit: &Commit,
    (cx, cy): (f32, f32),
    clip: Rect,
) {
    let p = &*app.palette;
    let hash = commit
        .email
        .bytes()
        .fold(5381u32, |h, b| h.wrapping_mul(33) ^ u32::from(b));
    let (fill, ink) = p.badges[hash as usize % p.badges.len()];
    // 头像的半径（逻辑像素，取自调参）。
    let r = 7.0;
    frame.rect_clipped(Rect::new(cx - r, cy - r, 2.0 * r, 2.0 * r), r, fill, clip);
    let initial: String = commit
        .author
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default();
    let size = app.fonts.ui_small * 0.8;
    let w = frame.measure(Font::ui(size), &initial);
    let rect = Rect::new(cx - r, cy - r, 2.0 * r, 2.0 * r);
    caps_label(frame, app, size, (cx - w / 2.0, rect), &initial, ink, clip);
}
