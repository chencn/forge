//! 在工作线程校验批注几何并按绘制顺序建立分区索引。

use super::*;
use std::collections::HashSet;

pub(super) type Point = (f64, f64);
pub(super) type Sample = (f64, f64, Option<f64>);
pub(super) const TOOLS: [&str; 9] = [
    "select",
    "pen",
    "highlighter",
    "line",
    "arrow",
    "rectangle",
    "ellipse",
    "text",
    "eraser",
];

pub(super) fn colour(value: &Json) -> Option<u32> {
    let hex = value.as_str()?.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

pub(super) fn scalar(value: &Json, min: f64, max: f64) -> Option<f64> {
    value.as_number().filter(|n| (min..=max).contains(n))
}

pub(super) fn integer(v: &Json, field: &str) -> Option<u64> {
    messages::integer(v.get(field), 0., messages::MAX_INTEGER)
}

#[derive(Clone)]
pub(super) struct Mark {
    pub id: Arc<str>,
    pub kind: &'static str,
    pub rgb: u32,
    pub opacity: f64,
    pub weight: f64,
    pub samples: Vec<Sample>,
    pub rect: [f64; 4],
    pub text: Arc<str>,
}

impl Mark {
    pub fn stroke(&self) -> bool {
        matches!(self.kind, "pen" | "highlighter")
    }
    pub fn line(&self) -> bool {
        matches!(self.kind, "arrow" | "line")
    }
    pub fn add(&mut self, (x, y, p): Sample) {
        let [a, b, w, h] = self.rect;
        self.rect = if self.samples.is_empty() {
            [x, y, 0., 0.]
        } else {
            [
                x.min(a),
                y.min(b),
                x.max(a + w) - x.min(a),
                y.max(b + h) - y.min(b),
            ]
        };
        self.samples.push((x, y, p));
    }
    pub fn bytes(&self) -> usize {
        256 + self.id.len() + self.text.len() + self.samples.capacity() * size_of::<Sample>()
    }
    fn read(v: &Json, page: geometry::Page) -> Option<Self> {
        let kind = *TOOLS
            .iter()
            .find(|&&k| v.get("kind").and_then(Json::as_str) == Some(k))?;
        let id = v.get("id")?.as_str()?;
        if !messages::valid_id(id) || matches!(kind, "select" | "eraser") {
            return None;
        }
        let mut mark = Self {
            kind,
            id: id.into(),
            rgb: colour(v.get("color")?)?,
            opacity: scalar(v.get("opacity")?, 0., 1.)?,
            weight: if kind == "text" {
                scalar(v.get("fontSize")?, 4., 512.)?
            } else {
                scalar(v.get("width")?, 0.25, 200.)?
            },
            samples: Vec::new(),
            rect: [0.; 4],
            text: Arc::from(""),
        };
        let coord = |val: &Json, max: f64| -> Option<f64> {
            scalar(val, -1e-6, max + 1e-6).map(|n| n.clamp(0., max))
        };
        let point = |a: &[Json]| {
            Some((
                coord(a.first()?, page.width)?,
                coord(a.get(1)?, page.height)?,
            ))
        };
        if mark.stroke() {
            let samples = v.get("points")?.as_array()?;
            if !(1..=4096).contains(&samples.len()) {
                return None;
            }
            mark.samples.reserve_exact(samples.len());
            for s in samples {
                let [x, y, p] = s.as_array()? else {
                    return None;
                };
                let p = if p == &Json::Null {
                    None
                } else {
                    Some(scalar(p, 0., 1.)?)
                };
                mark.add((coord(x, page.width)?, coord(y, page.height)?, p));
            }
        } else if mark.line() {
            for name in ["from", "to"] {
                let a = v.get(name)?.as_array()?;
                if a.len() != 2 {
                    return None;
                }
                let (x, y) = point(a)?;
                mark.add((x, y, None));
            }
        } else {
            let a = v.get("rect")?.as_array()?;
            let [_, _, w, h] = a else { return None };
            let (x, y) = point(a)?;
            mark.rect = [
                x,
                y,
                scalar(w, 0.001, page.width - x + 1e-6)?,
                scalar(h, 0.001, page.height - y + 1e-6)?,
            ];
            if kind == "text" {
                let text = v.get("text")?.as_str()?;
                if text.is_empty() || text.contains('\0') || text.chars().count() > 10000 {
                    return None;
                }
                mark.text = text.into()
            }
        }
        Some(mark)
    }
    pub fn json(&self) -> Json {
        let mut f = vec![
            ("kind", string(self.kind)),
            ("color", string(&format!("#{:06x}", self.rgb))),
            ("opacity", Json::Number(self.opacity)),
        ];
        if self.kind == "text" {
            f.extend([
                ("text", string(&self.text)),
                ("fontSize", Json::Number(self.weight)),
            ]);
        } else {
            f.push(("width", Json::Number(self.weight)))
        }
        if self.stroke() {
            f.push((
                "points",
                Json::Array(
                    self.samples
                        .iter()
                        .map(|&(x, y, p)| {
                            Json::Array(vec![
                                Json::Number(x),
                                Json::Number(y),
                                p.map_or(Json::Null, Json::Number),
                            ])
                        })
                        .collect(),
                ),
            ))
        } else if self.line() {
            for (name, &(x, y, _)) in ["from", "to"].into_iter().zip(&self.samples) {
                f.push((name, Json::Array(vec![Json::Number(x), Json::Number(y)])))
            }
        } else {
            f.push(("rect", Json::Array(self.rect.map(Json::Number).to_vec())))
        }
        Json::object(f)
    }
    fn hit(&self, (x, y): Point, t: f64, blocks: &[[f64; 4]]) -> bool {
        let [a, b, w, h] = self.rect;
        let t = t + if self.kind == "text" {
            0.
        } else {
            self.weight / 2.
        };
        if x < a - t || y < b - t || x > a + w + t || y > b + h + t {
            return false;
        }
        if self.samples.is_empty() {
            let (u, v) = ((x - a - w / 2.).abs(), (y - b - h / 2.).abs());
            return match self.kind {
                "ellipse" => ((2. * u / w).hypot(2. * v / h) - 1.).abs() * w.min(h) <= 2. * t,
                "rectangle" => u + t >= w / 2. || v + t >= h / 2.,
                _ => true,
            };
        }
        if self.samples.len() == 1 {
            return (x - a).hypot(y - b) <= t;
        }
        blocks
            .iter()
            .enumerate()
            .any(|(i, &[left, top, right, bottom])| {
                if x + t < left || x - t > right || y + t < top || y - t > bottom {
                    return false;
                }
                self.samples[i * 32..self.samples.len().min(i * 32 + 33)]
                    .windows(2)
                    .any(|pair| {
                        let (a, b, _) = pair[0];
                        let (dx, dy) = (pair[1].0 - a, pair[1].1 - b);
                        let k = (((x - a) * dx + (y - b) * dy) / (dx * dx + dy * dy).max(1e-15))
                            .clamp(0., 1.);
                        (x - a - k * dx).hypot(y - b - k * dy) <= t
                    })
            })
    }
}

#[derive(Default, Clone)]
pub(super) struct Layer {
    pub items: Vec<Arc<Mark>>,
    rows: [Vec<u16>; 16],
    segments: Vec<[f64; 4]>,
    starts: Vec<usize>,
    pub bytes: usize,
    pub next: Option<usize>,
}
fn band(y: f64, h: f64) -> usize {
    ((y / h * 16.) as usize).min(15)
}

impl Layer {
    fn index(&mut self, page: geometry::Page) -> Option<()> {
        if self.items.len() > 2048 {
            return None;
        }
        let mut ids = HashSet::new();
        self.segments = Vec::with_capacity(
            self.items
                .iter()
                .map(|m| m.samples.len().saturating_sub(1).div_ceil(32))
                .sum(),
        );
        self.starts = Vec::with_capacity(self.items.len() + 1);
        self.starts.push(0);
        self.bytes =
            1024 + self.segments.capacity() * 32 + self.starts.capacity() * size_of::<usize>();
        for row in &mut self.rows {
            row.clear()
        }
        for (i, m) in self.items.iter().enumerate() {
            self.bytes += m.bytes() + 96;
            if self.bytes > 8 << 20 || !ids.insert(&m.id) {
                return None;
            }
            for start in (0..m.samples.len().saturating_sub(1)).step_by(32) {
                let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
                for &(x, y, _) in &m.samples[start..m.samples.len().min(start + 33)] {
                    bounds = [
                        bounds[0].min(x),
                        bounds[1].min(y),
                        bounds[2].max(x),
                        bounds[3].max(y),
                    ];
                }
                self.segments.push(bounds);
            }
            self.starts.push(self.segments.len());
            let [_, y, _, h] = m.rect;
            for r in band(y - m.weight, page.height)..=band(y + h + m.weight, page.height) {
                self.rows[r].push(i as u16)
            }
        }
        Some(())
    }
    pub fn hit(&self, height: f64, point: Point, t: f64) -> Option<Arc<Mark>> {
        let range = band(point.1 - t, height)..=band(point.1 + t, height);
        let mut checked = [0_u64; 32];
        self.rows[range]
            .iter()
            .filter_map(|row| {
                row.iter().rev().find(|&&i| {
                    let i = i as usize;
                    let mask = 1_u64 << (i % 64);
                    if checked[i / 64] & mask != 0 {
                        return false;
                    }
                    checked[i / 64] |= mask;
                    self.items[i].hit(point, t, &self.segments[self.starts[i]..self.starts[i + 1]])
                })
            })
            .max()
            .map(|&i| self.items[i as usize].clone())
    }
    pub fn chunk(
        mut self,
        v: &Json,
        page: geometry::Page,
        version: u64,
        start: usize,
    ) -> Option<Self> {
        if integer(v, "version")? != version || self.items.len() != start {
            return None;
        }
        let objects = v.get("objects")?.as_array()?;
        if objects.len() + start > 2048 {
            return None;
        }
        for obj in objects {
            self.items.push(Arc::new(Mark::read(obj, page)?))
        }
        self.next = match v.get("next")? {
            Json::Null => None,
            n => Some(messages::integer(Some(n), (start + 1) as f64, 2048.)? as usize),
        };
        if self.next.is_some_and(|n| n != self.items.len()) {
            return None;
        }
        self.index(page)?;
        Some(self)
    }
    pub fn update(mut self, v: &Json, page: geometry::Page) -> Option<Self> {
        let remove = v
            .get("remove")?
            .as_array()?
            .iter()
            .map(Json::as_str)
            .collect::<Option<HashSet<_>>>()?;
        self.items.retain(|m| !remove.contains(&*m.id));
        let mut by_id: HashMap<_, _> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, m)| (m.id.clone(), i))
            .collect();
        for raw in v.get("put")?.as_array()? {
            let m = Arc::new(Mark::read(raw, page)?);
            if let Some(&i) = by_id.get(&m.id) {
                self.items[i] = m
            } else {
                by_id.insert(m.id.clone(), self.items.len());
                self.items.push(m)
            }
        }
        self.index(page)?;
        Some(self)
    }
}
