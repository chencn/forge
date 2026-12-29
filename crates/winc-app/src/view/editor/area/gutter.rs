//! 一行在行号栏里的部分：行号、Git 改动标记、逐行追溯、书签和问题圆点、`.http` 文件发送请求的
//! 按钮和折叠箭头。

use winc_i18n::t;

use super::*;

impl Screen<'_> {
    /// 行号；有光标的行颜色深一些。
    ///
    /// `number` 是复用的缓冲区。
    pub(super) fn draw_number(&self, frame: &mut Frame<'_>, row: &Row<'_>, number: &mut String) {
        let (p, gutter, line) = (&*self.app.palette, self.gutter, row.line);
        number.clear();
        // 相对行号：当前行显示行号，其余各行显示与当前行的距离。
        let shown = match self.relative {
            true if line != self.caret_line => line.abs_diff(self.caret_line),
            _ => line + 1,
        };
        let _ = write!(number, "{shown}");
        let number_x = gutter.right() - GUTTER_PADDING - number.len() as f32 * self.cell;
        let number_color =
            if line == self.caret_line || self.extra_carets.iter().any(|c| c.0 == line) {
                p.gutter_text_current
            } else {
                p.gutter_text
            };
        frame.text(
            Font::mono(self.app.fonts.code),
            (number_x, row.gutter_baseline),
            number,
            number_color,
            gutter,
        );
    }

    /// Git 改动：新增、修改的行在行号右边一道细色条（自动换行时遮住这一行的所有段），删掉的
    /// 地方在两行之间绘制一个朝右的小三角。
    ///
    /// 颜色取差异视图的柔和色；卡片打开着的那一处、鼠标指着的那一处绘制宽一些。
    pub(super) fn draw_change_marks(&self, frame: &mut Frame<'_>, row: &Row<'_>) {
        let (app, p, gutter, lh) = (self.app, &*self.app.palette, self.gutter, self.lh);
        let (line, y, hunks) = (row.line, row.y, self.hunks);
        let line_numbers = app.line_numbers_shown();
        let mark_x = mark_x(gutter, line_numbers);
        // 隐藏行号时允许高亮的删除三角伸入左侧文字留白，裁切边界止于文字起点。
        let clip = if line_numbers {
            gutter
        } else {
            Rect {
                w: gutter.w + app.text_pad(),
                ..gutter
            }
        };
        // 改动按位置排好，二分找到第一处可能落在这一行的，不用每行从头数。
        let skip = hunks.partition_point(|h| h.new.start + h.new.len().max(1) <= line);
        for (i, h) in hunks
            .iter()
            .enumerate()
            .skip(skip)
            .take_while(|(_, h)| h.new.start <= line)
        {
            let shade = diff::hunk_shade(p, h);
            let lit = app.pointer.hover == Hover::ChangeMark(i) || self.open == Some(i);
            if h.new.is_empty() {
                if h.new.start == line {
                    draw_deleted_mark(frame, (mark_x, y), shade.mark, lit, clip);
                }
            } else if h.new.contains(&line) {
                let height = lh * row.breaks.rows() as f32;
                // 一块的第一行和最后一行上下各缩进 1 逻辑像素，相邻的两块不连成一条。
                let top = if line == h.new.start { 1.0 } else { 0.0 };
                let bottom = if line + 1 == h.new.end { 1.0 } else { 0.0 };
                let w = if lit { MARK_W + 1.0 } else { MARK_W };
                let bar = Rect::new(mark_x, y + top, w, height - top - bottom);
                frame.rect_clipped(bar, 0.0, shade.mark, clip);
            }
        }
        // 删掉的是文件末尾的几行：三角绘制在最后一行的底下。
        if line + 1 == self.doc.text().line_count()
            && let Some((i, h)) = hunks.iter().enumerate().next_back()
            && h.new.is_empty()
            && h.new.start > line
        {
            let lit = app.pointer.hover == Hover::ChangeMark(i) || self.open == Some(i);
            let mark = diff::hunk_shade(p, h).mark;
            draw_deleted_mark(frame, (mark_x, y + lh), mark, lit, clip);
        }
    }

    /// 逐行追溯：每一行写日期和作者，同一次提交连着的后几行淡显；左边一道按新旧深浅的色条，
    /// 鼠标指着的那一次提交的几行铺一层底色，字深一些。
    pub(super) fn draw_blame(&self, frame: &mut Frame<'_>, row: &Row<'_>) {
        let (Some(blame), Some(ages)) = (self.blame, self.ages) else {
            return;
        };
        let gutter = self.gutter;
        let column = Rect::new(gutter.x, gutter.y, self.blame_w, gutter.h);
        let height = self.lh * row.breaks.rows() as f32;
        let cx = (blame, ages, self.blame_hover);
        let label = (row.gutter_y, row.line.checked_sub(1));
        draw_blame_cell(
            self.app,
            frame,
            cx,
            row.line,
            column,
            (row.y, height, Some(label)),
        );
    }

    /// 行 `line` 有断点或书签，行号左侧的位置已被占用。
    pub(super) fn marked(&self, line: usize) -> bool {
        self.doc.bookmarks().contains(line) || self.has_breakpoint(line)
    }

    /// 行 `line` 有要显示的断点。
    pub(super) fn has_breakpoint(&self, line: usize) -> bool {
        self.breakpoints
            && self
                .doc
                .bookmarks()
                .breakpoints()
                .binary_search(&line)
                .is_ok()
    }

    /// 断点和书签绘制在行号左侧的空白处（开着逐行追溯时在那一栏右边），同一行两者都有时只画断点，
    /// 都没有时画 LaTeX 的错误红点。鼠标指着可以设置断点的位置时画一个淡的断点。
    pub(super) fn draw_bookmark(&self, frame: &mut Frame<'_>, row: &Row<'_>) {
        if self.has_breakpoint(row.line) {
            let path = self.doc.path.as_deref();
            let rejected = path.is_some_and(|path| self.app.breakpoint_rejected(path, row.line));
            let center = self.bookmark_center(row);
            icons::breakpoint(
                frame,
                center,
                !rejected,
                self.app.palette.error,
                self.gutter,
            );
        } else if self.doc.bookmarks().contains(row.line) {
            let center = self.bookmark_center(row);
            icons::bookmark(frame, center, self.app.palette.accent, self.gutter);
        } else if self.problems.binary_search(&row.line).is_ok() {
            self.draw_problem_dot(frame, row, self.app.palette.error);
        } else if self.breakpoints && self.app.pointer.hover == Hover::Breakpoint(row.line) {
            let color = self.app.palette.error;
            let center = self.bookmark_center(row);
            icons::breakpoint(
                frame,
                center,
                true,
                color.alpha(color.a * 0.35),
                self.gutter,
            );
        }
    }

    /// 在书签栏位置显示可执行操作，并返回灯泡的命中框。
    ///
    /// 灯泡占用问题圆点的位置：该行有诊断时按其中最严重的一条着色，与圆点的颜色相同，没有诊断时
    /// 用强调色。
    pub(super) fn draw_quick_fix(&self, frame: &mut Frame<'_>, row: &Row<'_>) -> Rect {
        let at = self.bookmark_center(row);
        let line = row.line..row.line + 1;
        let worst = (self.doc.diagnostics(line))
            .map(|(_, diagnostic)| diagnostic.severity)
            .max_by_key(|&severity| severity_rank(severity));
        let p = &*self.app.palette;
        let color = worst.map_or(p.accent, |severity| severity_color(p, severity));
        icons::quick_fix(frame, at, color, self.gutter);
        Rect::new(
            at.0 - GUTTER_PADDING / 2.0,
            row.gutter_y,
            GUTTER_PADDING,
            self.lh,
        )
        .intersect(self.gutter)
    }

    /// 返回本行书签的中心：行号左侧的空白处，开着逐行追溯时在那一栏右边。
    fn bookmark_center(&self, row: &Row<'_>) -> (f32, f32) {
        (
            self.gutter.x + self.blame_w + GUTTER_PADDING / 2.0 + 1.0,
            row.gutter_y + self.lh / 2.0,
        )
    }

    /// 在书签的位置绘制颜色为 `color`、直径为 [`PROBLEM_DOT`] 的问题圆点，返回圆点所在的一格
    /// （宽 [`GUTTER_PADDING`]、高一行），供悬停时显示说明。
    pub(super) fn draw_problem_dot(
        &self,
        frame: &mut Frame<'_>,
        row: &Row<'_>,
        color: Color,
    ) -> Rect {
        let center = self.bookmark_center(row);
        let r = PROBLEM_DOT / 2.0;
        let dot = Rect::new(center.0 - r, center.1 - r, PROBLEM_DOT, PROBLEM_DOT);
        frame.rect_clipped(dot, r, color, self.gutter);
        Rect::new(
            self.gutter.x + self.blame_w,
            row.gutter_y,
            GUTTER_PADDING,
            self.lh,
        )
        .intersect(self.gutter)
    }

    /// `.http` 文件中请求行的发送按钮，位于书签的位置（该行有书签时不画），位置记入 `hits`。
    ///
    /// 发送中的请求转动（关闭动画效果时是静止的停止方块），点击即取消；刚结束的请求显示结果
    /// （成功为对勾，失败为叉），随后淡回发送按钮。
    pub(super) fn draw_http_run(&self, frame: &mut Frame<'_>, row: &Row<'_>, hits: &mut LineHits) {
        use crate::app::editor::http::RunMark;

        let Some(requests) = &self.http_requests else {
            return;
        };
        if requests.binary_search(&row.line).is_err() || self.marked(row.line) {
            return;
        }
        let (app, p, gutter) = (self.app, &*self.app.palette, self.gutter);
        let button = Rect::new(
            gutter.x + self.blame_w,
            row.gutter_y,
            GUTTER_PADDING,
            self.lh,
        );
        if app.pointer.hover == Hover::HttpRun(row.line) {
            frame.rect_clipped(button.inset(1.0, 1.0), RADIUS_ROW, p.hover, gutter);
        }
        let center = (button.x + button.w / 2.0, button.y + button.h / 2.0);
        let mark = (self.http_mark)
            .filter(|&(line, _)| line == row.line)
            .map(|(_, mark)| mark);
        match mark {
            Some(RunMark::Running) if app.animations_on() => {
                icons::spinner(frame, center, 4.0, icons::spin_turn(), p.git_added, gutter);
            }
            Some(RunMark::Running) => {
                let stop = Rect::new(center.0 - 3.5, center.1 - 3.5, 7.0, 7.0);
                frame.rect_clipped(stop, 1.0, p.git_added, gutter);
            }
            Some(RunMark::Done { ok, shown }) => {
                frame.with_opacity(1.0 - shown, |frame| {
                    icons::play_solid(frame, center, p.git_added, gutter);
                });
                frame.with_opacity(shown, |frame| match ok {
                    true => icons::check(frame, center, 8.0, p.git_added, gutter),
                    false => icons::close(frame, center, 7.0, p.error, gutter),
                });
            }
            None => icons::play_solid(frame, center, p.git_added, gutter),
        }
        hits.push((button.intersect(gutter), row.line));
    }

    /// 折叠箭头：已折叠的行、鼠标在行号栏上时可折叠的行，以及动画中转动的那一个。
    pub(super) fn draw_fold_arrow(&self, frame: &mut Frame<'_>, row: &Row<'_>) {
        let line = row.line;
        let turn = self
            .turning
            .filter(|&(at, _)| at == line)
            .map(|(_, open)| open);
        if row.collapsed || turn.is_some() || self.foldable.contains(&line) {
            let gutter = self.gutter;
            let column = fold_column(gutter);
            // 折叠箭头位于行号栏中靠近文本的一侧，远离行号。
            let center = (
                column.x + column.w / 2.0 + 1.0,
                row.gutter_y + self.lh / 2.0,
            );
            // 展开时朝下，折叠时朝右，动画中在两者之间转动。
            let open = turn.unwrap_or(if row.collapsed { 0.0 } else { 1.0 });
            let angle = open * std::f32::consts::FRAC_PI_2;
            icons::chevron_turned(frame, center, 6.0, angle, self.app.palette.text_dim, gutter);
        }
    }
}

/// 逐行追溯中提交时间的范围（Unix 秒）：最旧的提交色条最淡，最新的最深。
pub(in crate::view) fn blame_ages(blame: &Blame) -> (i64, i64) {
    let times = blame
        .commits
        .iter()
        .filter(|c| !c.uncommitted)
        .map(|c| c.time);
    (times.clone().min().unwrap_or(0), times.max().unwrap_or(0))
}

/// 逐行追溯一栏 `column` 中第 `line` 行的一格：色条从 `bar_y` 起高 `bar_h`（自动换行时跨几个
/// 显示行）；`label` 是（日期和作者写在哪一行，上方紧挨着显示的是哪一行），与上方的行是同一次
/// 提交时淡显，为 `None` 时不写（自动换行的后几段）。`cx` 是（追溯结果，提交时间的范围，鼠标
/// 所指的提交）。编辑区和差异的追溯一栏共用。
pub(in crate::view) fn draw_blame_cell(
    app: &App,
    frame: &mut Frame<'_>,
    (blame, (oldest, newest), hover): (&Blame, (i64, i64), Option<u32>),
    line: usize,
    column: Rect,
    (bar_y, bar_h, label): (f32, f32, Option<(f32, Option<usize>)>),
) {
    let (p, lh, x, w) = (&*app.palette, app.fonts.line_height, column.x, column.w);
    let Some(&index) = blame.lines.get(line) else {
        return;
    };
    let Some(commit) = blame.commits.get(index as usize) else {
        return;
    };
    let strength = if commit.uncommitted || newest == oldest {
        1.0
    } else {
        (commit.time - oldest) as f32 / (newest - oldest) as f32
    };
    let hue = if commit.uncommitted {
        p.diff_modified.mark
    } else {
        p.git_lane(blame_color_slot(&commit.oid))
    };
    let band = Rect::new(x, bar_y, w, bar_h);
    // 按提交哈希分配克制的多色柔底与色条：不同提交一眼可区分，同时仍以明暗体现提交新旧。
    let tint = if hover == Some(index) {
        p.hover
    } else {
        hue.alpha(hue.a * (0.08 + 0.07 * strength))
    };
    frame.rect_clipped(band, 0.0, tint, column);
    let bar_color = if commit.uncommitted {
        hue
    } else {
        hue.alpha(hue.a * (0.45 + 0.5 * strength))
    };
    frame.rect_clipped(
        Rect::new(x + 6.0, bar_y, 3.0, bar_h),
        0.0,
        bar_color,
        column,
    );
    let Some((label_y, above)) = label else {
        return;
    };
    let follows = above.is_some_and(|above| blame.lines.get(above) == Some(&index));
    if above.is_some() && !follows {
        frame.rect_clipped(
            Rect::new(x, bar_y, w, 1.0),
            0.0,
            p.separator.alpha(p.separator.a * 0.45),
            column,
        );
    }
    let color = match (hover == Some(index), follows) {
        (true, _) => p.text,
        (false, false) => p.text_muted,
        (false, true) => p.text_dim,
    };
    let band = Rect::new(x, label_y, w, lh);
    let clip = Rect::new(x + 14.0, label_y, w - 22.0, lh).intersect(column);
    if commit.uncommitted {
        let text = t!("editor-blame-uncommitted");
        ui_text_small(frame, app, x + 14.0, band, text, color, clip);
        return;
    }
    let date = crate::app::git::log::date_text(commit.time, commit.offset);
    // 作者从固定的列开始，按最宽的数字留出日期的位置。
    let date_w = frame.measure(Font::ui(app.fonts.ui_small), "0000/00/00");
    ui_text_small(frame, app, x + 14.0, band, &date, color, clip);
    let author_x = x + 14.0 + date_w + 8.0;
    let room = (clip.right() - author_x).max(0.0);
    let author = crate::view::ellipsize(frame, &commit.author, app.fonts.ui_small, room);
    ui_text_small(frame, app, author_x, band, &author, color, clip);
}

/// 按提交哈希稳定映射到调色板序号，使同一提交在各栏保持同一色相。
fn blame_color_slot(oid: &str) -> u8 {
    let mut hash: u32 = 2_166_136_261;
    for byte in oid.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    hash as u8
}
