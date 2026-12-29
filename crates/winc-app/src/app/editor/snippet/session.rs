use std::ops::Range;

use winc_core::{Change, Selection, text::Lines};
use winc_editor::snippet::{Edit, Stop};
use winc_editor::{Document, normalize_newlines};

pub(super) struct Fragment {
    pub(super) range: Range<usize>,
    pub(super) stops: Vec<Stop>,
    pub(super) primary: bool,
}

pub(super) struct Level {
    pub(super) fragments: Vec<Fragment>,
    pub(super) version: Option<u64>,
    pub(super) current: u64,
}

impl Level {
    pub(super) fn next(&self, back: bool) -> u64 {
        let key = |n| (n == 0, n);
        let stops = self
            .fragments
            .iter()
            .flat_map(|f| &f.stops)
            .filter(|stop| stop.transform.is_none())
            .map(|stop| stop.number);
        if back {
            stops
                .filter(|&n| key(n) < key(self.current))
                .max_by_key(|&n| key(n))
                .unwrap_or(self.current)
        } else {
            stops
                .filter(|&n| key(n) > key(self.current))
                .min_by_key(|&n| key(n))
                .unwrap_or(0)
        }
    }

    pub(super) fn first(&self) -> u64 {
        self.fragments
            .iter()
            .flat_map(|f| &f.stops)
            .filter(|s| s.number != 0 && s.transform.is_none())
            .map(|s| s.number)
            .min()
            .unwrap_or(0)
    }

    pub(super) fn stops(&self) -> impl Iterator<Item = &Stop> {
        self.fragments
            .iter()
            .flat_map(|f| &f.stops)
            .filter(|s| s.number == self.current && s.transform.is_none())
    }

    pub(super) fn contains(&self, selection: Selection) -> bool {
        self.fragments.iter().flat_map(|f| &f.stops).any(|stop| {
            stop.transform.is_none()
                && stop.range.start <= selection.from()
                && selection.to() <= stop.range.end
        })
    }

    pub(super) fn selections(&self) -> (Vec<Selection>, usize) {
        let mut all = Vec::new();
        let mut primary = None;
        for fragment in &self.fragments {
            for stop in fragment
                .stops
                .iter()
                .filter(|s| s.number == self.current && s.transform.is_none())
            {
                if fragment.primary && primary.is_none() {
                    primary = Some(all.len());
                }
                let selection = if self.current == 0 {
                    Selection::point(stop.range.end)
                } else {
                    Selection::new(stop.range.start, stop.range.end)
                };
                all.push(selection);
            }
        }
        (all, primary.unwrap_or(0))
    }

    pub(super) fn mirrors(&self, selection: Selection) -> Option<(Vec<Selection>, usize)> {
        let stops: Vec<_> = self.stops().collect();
        if stops.len() < 2 {
            return None;
        }
        let primary = stops.iter().position(|stop| {
            stop.range.start <= selection.from() && selection.to() <= stop.range.end
        })?;
        let origin = stops[primary].range.start;
        let mirrored = stops
            .iter()
            .map(|stop| {
                let offset = |at| stop.range.end.min(stop.range.start + (at - origin));
                Selection::new(offset(selection.anchor), offset(selection.head))
            })
            .collect();
        Some((mirrored, primary))
    }

    pub(super) fn transforms(&self, doc: &Document) -> Vec<Change> {
        let mut changes = Vec::new();
        for fragment in &self.fragments {
            let text = doc.text();
            let Some(source) = fragment
                .stops
                .iter()
                .find(|s| s.number == self.current && s.transform.is_none())
            else {
                continue;
            };
            let value = text.substring(source.range.start, source.range.end);
            for stop in fragment.stops.iter().filter(|s| s.number == self.current) {
                let Some(transform) = &stop.transform else {
                    continue;
                };
                let removed = text.substring(stop.range.start, stop.range.end);
                let inserted = transform.apply(&value);
                let inserted = normalize_newlines(&inserted, doc.line_ending.as_str()).into_owned();
                if removed != inserted {
                    changes.push(Change {
                        start: stop.range.start,
                        removed,
                        inserted,
                    });
                }
            }
        }
        changes.sort_by_key(|c| std::cmp::Reverse(c.start));
        changes
    }

    pub(super) fn edit(&mut self, edit: Edit) -> bool {
        let Edit { start, removed, .. } = edit;
        let end = start + removed;
        for fragment in &mut self.fragments {
            if removed != 0
                && start <= fragment.range.start
                && end >= fragment.range.end
                && !fragment.stops.iter().any(|s| {
                    s.number == self.current
                        && s.transform.is_none()
                        && s.range.start <= start
                        && end <= s.range.end
                })
            {
                return false;
            }
            let active = fragment.stops.iter().position(|stop| {
                stop.number == self.current
                    && stop.transform.is_none()
                    && stop.range.start <= start
                    && end <= stop.range.end
            });
            let owns_edge = active.is_some();
            let mut i = 0;
            fragment.stops.retain_mut(|stop| {
                let index = i;
                i += 1;
                let current = stop.number == self.current;
                if removed > 0
                    && !current
                    && stop.number != 0
                    && start <= stop.range.start
                    && stop.range.end <= end
                    && !(stop.range.is_empty() && stop.range.start == end)
                {
                    return false;
                }
                let include = active == Some(index)
                    || stop.range.start < start && start < stop.range.end
                    || stop.transform.is_some()
                        && current
                        && stop.range.start == start
                        && stop.range.end == end;
                if stop.range.is_empty() && stop.range.start == start && !include {
                    if active.is_none_or(|active| index > active) {
                        stop.range = start + edit.inserted..start + edit.inserted;
                    }
                } else {
                    remap(&mut stop.range, edit, include);
                }
                true
            });
            remap(&mut fragment.range, edit, owns_edge);
        }
        true
    }
}

fn remap(range: &mut Range<usize>, edit: Edit, include: bool) {
    let end = edit.start + edit.removed;
    let shift = |at: usize| at - edit.removed + edit.inserted;
    if range.end < edit.start || range.end == edit.start && (edit.removed > 0 || !include) {
        return;
    }
    if range.start > end || range.start == end && (edit.removed > 0 || !include) {
        *range = shift(range.start)..shift(range.end);
        return;
    }
    if range.start > edit.start {
        range.start = edit.start;
    }
    range.end = if range.end < end {
        edit.start + edit.inserted
    } else {
        shift(range.end)
    };
}
