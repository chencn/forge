//! 括号和引号的自动配对设置。

/// 可独立控制自动配对的字符组。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoPair {
    /// 括号：圆括号、方括号和花括号。
    Brackets,
    /// 引号：双引号、单引号和反引号。
    Quotes,
    /// Markdown 中的中文括号和引号。
    Cjk,
}

impl AutoPair {
    /// 全部字符组，顺序与设置页一致。
    pub const ALL: [Self; 3] = [Self::Brackets, Self::Quotes, Self::Cjk];

    /// 返回带节名的配置键。
    pub const fn key(self) -> &'static str {
        self.keys().1
    }

    /// 返回节内的键名和带节名的键名。
    pub(super) const fn keys(self) -> (&'static str, &'static str) {
        macro_rules! keys {
            ($name:literal) => {
                ($name, concat!("editor.", $name))
            };
        }
        match self {
            Self::Brackets => keys!("autoPairBrackets"),
            Self::Quotes => keys!("autoPairQuotes"),
            Self::Cjk => keys!("autoPairCjk"),
        }
    }
}

/// 各字符组的配置值，未设置时默认开启。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AutoPairs([Option<bool>; AutoPair::ALL.len()]);

impl AutoPairs {
    /// 返回该字符组是否开启自动配对。
    pub fn enabled(self, pair: AutoPair) -> bool {
        self.0[pair as usize].unwrap_or(true)
    }

    /// 设置该字符组的开关，传入 `None` 时恢复默认。
    pub fn set(&mut self, pair: AutoPair, enabled: Option<bool>) {
        self.0[pair as usize] = enabled;
    }

    /// 返回该字符组在配置中写明的值；没有写时为 `None`。
    pub(super) fn configured(self, pair: AutoPair) -> Option<bool> {
        self.0[pair as usize]
    }
}
