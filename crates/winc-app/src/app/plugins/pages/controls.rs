//! 页面控件的取值、步长和标签内的临时改动。

use super::{NodeKind, PageState, PageTree, PluginPage};
use std::collections::HashMap;
use std::sync::Arc;
use winc_config::Json;

/// 范围滑块上限的焦点键后缀。
pub(crate) const HIGH: &str = "\u{1}hi";

/// 控件左侧的文字、悬停提示和可用状态。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Caption {
    /// 左侧文字。
    pub label: String,
    /// 悬停提示。
    pub tip: Option<Arc<str>>,
    /// 禁用时不接收输入。
    pub disabled: bool,
}

impl Caption {
    pub(super) fn chars(&self) -> usize {
        self.label.chars().count() + self.tip.as_ref().map_or(0, |s| s.chars().count())
    }
}

/// 输入框接受的文字类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum InputKind {
    /// 普通文字。
    Text,
    /// 遮蔽文字。
    Password,
    /// 整数。
    Int,
    /// 浮点数。
    Float,
}

/// 输入框声明由插件自行处理的按键，按 [`InputKeys::NAMES`] 的顺序逐位保存。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) struct InputKeys(u8);

impl InputKeys {
    /// 可以声明的按键名。
    pub(crate) const NAMES: [&'static str; 6] =
        ["up", "down", "tab", "shift+tab", "enter", "escape"];

    /// 读取按键名列表，含未知的名称时为 `None`，重复的名称只算一次。
    pub(crate) fn from_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let mut bits = 0;
        for name in names {
            bits |= 1 << Self::NAMES.iter().position(|known| *known == name)?;
        }
        Some(Self(bits))
    }

    /// 是否声明了按键 `name`。
    pub(crate) fn has(self, name: &str) -> bool {
        Self::NAMES
            .iter()
            .position(|known| *known == name)
            .is_some_and(|at| self.0 & (1 << at) != 0)
    }
}

/// 选项的排列和选择方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SelectKind {
    /// 下拉菜单。
    Dropdown,
    /// 动作菜单（无勾选状态，点击项即触发）。
    Menu,
    /// 单选钮。
    Radio,
    /// 单选列表。
    List,
    /// 多选列表。
    Multi,
    /// 分段按钮。
    Buttons,
}

/// 有限数值，按位比较和散列。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Number(u64);

impl Number {
    /// 保存数值，正负零统一为零。
    pub(crate) fn new(n: f64) -> Self {
        Self(if n == 0.0 { 0 } else { n.to_bits() })
    }

    /// 取出数值。
    pub(crate) fn get(self) -> f64 {
        f64::from_bits(self.0)
    }
}

/// 滑块和播放控件共用的刻度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Scale {
    /// 起点。
    pub min: Number,
    /// 终点。
    pub max: Number,
    /// 相邻刻度的间距。
    pub step: Number,
}

impl Scale {
    /// 将位置吸附到离起点整数步的刻度，保留两端。
    pub(crate) fn snap(self, n: f64) -> Number {
        let (min, max, step) = (self.min.get(), self.max.get(), self.step.get());
        if n <= min {
            return self.min;
        }
        if n >= max {
            return self.max;
        }
        let ticks = ((n - min) / step).round();
        let value = ticks.mul_add(step, min);
        self.round(value, min)
    }

    /// 根据原值和步长的小数位数消除浮点累加的尾差。
    pub(in crate::app::plugins) fn round(self, value: f64, origin: f64) -> Number {
        let factor = 10f64.powi(self.decimals().max(decimals(origin)) as i32);
        let rounded = if (value * factor).abs() < (1u64 << 52) as f64 {
            (value * factor).round() / factor
        } else {
            value
        };
        Number::new(rounded.clamp(self.min.get(), self.max.get()))
    }

    /// 读数保留步长和两个端点所需的小数位数。
    pub(crate) fn decimals(self) -> usize {
        decimals(self.step.get())
            .max(decimals(self.min.get()))
            .max(decimals(self.max.get()))
    }

    /// 将数值换成从起点算起的比例。
    pub(crate) fn fraction(self, value: Number) -> f32 {
        ((value.get() - self.min.get()) / (self.max.get() - self.min.get())).clamp(0.0, 1.0) as f32
    }
}

fn decimals(n: f64) -> usize {
    n.to_string()
        .split_once('.')
        .map_or(0, |(_, tail)| tail.len())
}

/// 滑块的一个或两个取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Thumbs {
    /// 单值或下限。
    pub lo: Number,
    /// 范围滑块的上限。
    pub hi: Option<Number>,
}

impl Thumbs {
    /// 移动一个滑钮，不越过另一个滑钮。
    pub(crate) fn move_to(&mut self, scale: Scale, high: bool, n: f64) {
        if high && self.hi.is_some() {
            self.hi = Some(scale.snap(n.max(self.lo.get())));
        } else {
            self.lo = scale.snap(self.hi.map_or(n, |hi| n.min(hi.get())));
        }
    }

    /// 发给插件的数值或上下限。
    pub(crate) fn json(self) -> Json {
        let lo = Json::Number(self.lo.get());
        match self.hi {
            Some(hi) => Json::Array(vec![lo, Json::Number(hi.get())]),
            None => lo,
        }
    }
}

/// 页面控件的参数和当前值。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Widget {
    /// 勾选框或按下后保持的按钮。
    Check {
        /// 勾选状态。
        value: bool,
        /// 是否显示为切换按钮。
        toggle: bool,
    },
    /// 选择框，单选时至多一个选中项。
    Select {
        /// 排列和选择方式。
        kind: SelectKind,
        /// 选项文字。
        options: Arc<[String]>,
        /// 选项可选分组名（与 `options` 等长），用于下拉菜单分组显示。
        groups: Option<Arc<[Option<String>]>>,
        /// 升序的不重复序号。
        selected: Vec<u16>,
        /// 下拉菜单是否按当前值定宽并省去边框，其他排列方式恒为假。
        compact: bool,
        /// 紧凑下拉菜单当前值之前的图标。
        icon: Option<super::ButtonImage>,
        /// 下拉菜单是否在控件上方展开，其他排列方式恒为假。
        up: bool,
    },
    /// 水平或垂直的滑块。
    Slider {
        /// 滑动范围和步长。
        scale: Scale,
        /// 滑钮位置。
        value: Thumbs,
        /// 是否纵向排列。
        vertical: bool,
        /// 是否显示读数。
        readout: bool,
    },
    /// 按固定间隔递增的数值。
    Play {
        /// 播放范围和步长。
        scale: Scale,
        /// 当前读数。
        value: Number,
        /// 递增间隔（毫秒）。
        interval: u32,
        /// 是否正在播放。
        playing: bool,
        /// 到达终点后是否回到起点。
        repeat: bool,
        /// 是否显示重复播放按钮。
        show_repeat: bool,
    },
}

impl Widget {
    /// 控件重绘可以改变当前值和外观，但待发送的旧值必须仍表示同一个选项或刻度。
    fn same_domain(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::Check { .. }, Self::Check { .. }) => true,
            (
                Self::Select { kind, options, .. },
                Self::Select {
                    kind: other,
                    options: new,
                    ..
                },
            ) => kind == other && (Arc::ptr_eq(options, new) || options == new),
            (Self::Slider { scale, .. }, Self::Slider { scale: other, .. }) => {
                scale == other && self.range() == next.range()
            }
            (Self::Play { scale, .. }, Self::Play { scale: other, .. }) => scale == other,
            _ => false,
        }
    }

    /// 是否有两个可分别聚焦的滑钮。
    pub(crate) fn range(&self) -> bool {
        matches!(
            self,
            Self::Slider {
                value: Thumbs { hi: Some(_), .. },
                ..
            }
        )
    }
}

/// 标签内的临时取值和多选列表的光标。
#[derive(Debug, Clone, Default)]
pub(crate) struct Controls {
    /// 按标识保存的本地取值。
    pub patches: HashMap<Arc<str>, Widget>,
    /// 正在拖动的滑块标识。
    pub drag: Option<Arc<str>>,
    /// 各多选列表当前高亮的项。
    pub cursors: HashMap<Arc<str>, u16>,
}

impl Controls {
    /// 整页渲染时清除全部改动，局部替换只清除被替换的子树。拖动期间保留滑钮位置。
    pub(in crate::app::plugins) fn rendered(&mut self, tree: &PageTree, root: Option<&str>) {
        self.cursors.retain(|id, cursor| {
            matches!(tree.find(id).map(|n| &n.kind), Some(NodeKind::Control(_, Widget::Select {
                kind: SelectKind::Multi, options, ..
            })) if usize::from(*cursor) < options.len())
        });
        self.patches.retain(|id, patch| {
            let Some(node) = tree.find(id) else {
                return false;
            };
            if root.is_some_and(|root| !tree.under(root, id)) {
                return true;
            }
            if self.drag.as_ref() != Some(id) {
                return false;
            }
            let NodeKind::Control(caption, rendered) = &node.kind else {
                return false;
            };
            let Widget::Slider { scale, value, .. } = patch else {
                return false;
            };
            let Widget::Slider {
                scale: new_scale,
                value: new_value,
                ..
            } = rendered
            else {
                return false;
            };
            if caption.disabled || new_value.hi.is_some() != value.hi.is_some() {
                return false;
            }
            // 刻度改变时保留拖动位置，并将两个滑钮限制在新范围内。
            if *scale != *new_scale {
                value.lo = new_scale.snap(value.lo.get());
                value.hi = value.hi.map(|n| new_scale.snap(n.get()));
            }
            let saved = *value;
            *patch = rendered.clone();
            if let Widget::Slider { value, .. } = patch {
                *value = saved;
            }
            true
        });
        if self
            .drag
            .as_ref()
            .is_some_and(|id| !self.patches.contains_key(id))
        {
            self.drag = None;
        }
    }
}

impl PluginPage {
    /// 在发布新树之前对比两棵树，事件本身不需要持有原控件或选项列表。
    pub(in crate::app::plugins) fn keeps_change(
        &self,
        tree: &PageTree,
        id: &str,
        removed: Option<&str>,
    ) -> bool {
        let Some(next) = tree.find(id) else {
            return false;
        };
        match &next.kind {
            NodeKind::Control(caption, widget) => {
                !caption.disabled && self.widget(id).is_some_and(|old| old.same_domain(widget))
            }
            NodeKind::Tabs {
                accordion, titles, ..
            } => {
                let PageState::Ready(old) = &self.state else {
                    return false;
                };
                let Some(NodeKind::Tabs {
                    accordion: previous,
                    titles: names,
                    ..
                }) = old.find(id).map(|node| &node.kind)
                else {
                    return false;
                };
                previous == accordion && (removed == Some(id) || names == titles)
            }
            NodeKind::Tree(_) => true,
            _ => false,
        }
    }

    /// 标签删除后，排队的选择已按剩余子项重新编号。
    pub(in crate::app::plugins) fn accepts_change(
        &self,
        id: &str,
        property: &str,
        value: &Json,
    ) -> bool {
        if property != "selected" {
            return self.widget(id).is_some();
        }
        let PageState::Ready(tree) = &self.state else {
            return false;
        };
        let (accordion, children) = match tree.find(id).map(|n| &n.kind) {
            Some(NodeKind::Tabs {
                accordion,
                children,
                ..
            }) => (accordion, children),
            Some(NodeKind::Tree(items)) => {
                return value.as_str().is_none_or(|id| items.find(id).is_some());
            }
            _ => return false,
        };
        value
            .as_number()
            .is_some_and(|n| n >= 0.0 && n < children.len() as f64 && n.fract() == 0.0)
            || (matches!(value, Json::Null) && (*accordion || children.len() == 0))
    }

    /// 显示在页面上的当前选项，下拉菜单关闭时没有单独的选项行。
    pub(crate) fn option_cursor(&self, id: &str) -> Option<u16> {
        let Widget::Select { kind, selected, .. } = self.widget(id)? else {
            return None;
        };
        match kind {
            SelectKind::Dropdown | SelectKind::Menu => None,
            SelectKind::Multi if self.controls.cursors.contains_key(id) => {
                self.controls.cursors.get(id).copied()
            }
            _ => Some(selected.first().copied().unwrap_or(0)),
        }
    }

    /// 按标识查找可操作控件，优先使用本标签的临时取值。
    pub(crate) fn widget(&self, id: &str) -> Option<&Widget> {
        let PageState::Ready(tree) = &self.state else {
            return None;
        };
        let NodeKind::Control(caption, widget) = &tree.find(id)?.kind else {
            return None;
        };
        (!caption.disabled).then(|| self.controls.patches.get(id).unwrap_or(widget))
    }
}
