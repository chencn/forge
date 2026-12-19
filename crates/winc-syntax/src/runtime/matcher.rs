//! 局部构造的锚定匹配表。

use std::sync::Mutex;

use regex_automata::hybrid::dfa::{Cache, DFA};
use regex_automata::nfa::thompson;
use regex_automata::util::syntax;
use regex_automata::{Anchored, Input, MatchKind};

use crate::definition::{Mode, Program};

/// 单个匹配器的缓存容量。
const CACHE_BYTES: usize = 64 * 1024;
/// 单个自动机允许的状态数据大小。
const NFA_BYTES: usize = 64 * 1024;
/// 每种语言的匹配器数上限。
const MATCHERS: usize = 64;

#[derive(Debug)]
pub(super) struct Matcher {
    dfa: DFA,
    cache: Mutex<Option<Cache>>,
}

impl Matcher {
    fn build(patterns: &[&str], at: &str, match_kind: MatchKind) -> Result<Self, String> {
        let dfa = DFA::builder()
            .configure(
                DFA::config()
                    .match_kind(match_kind)
                    .cache_capacity(CACHE_BYTES),
            )
            .thompson(
                thompson::Config::new()
                    .nfa_size_limit(Some(NFA_BYTES))
                    .utf8(false),
            )
            .syntax(
                syntax::Config::new()
                    .unicode(false)
                    .utf8(false)
                    .nest_limit(64),
            )
            .build_many(patterns)
            .map_err(|error| {
                let mut cause: &dyn std::error::Error = &error;
                while let Some(next) = cause.source() {
                    cause = next;
                }
                format!("{at}: {cause}")
            })?;
        Ok(Self {
            dfa,
            cache: Mutex::new(None),
        })
    }

    /// 返回最长匹配的终点。进入匹配状态时，终点在刚读取的字节之前。
    pub(super) fn find(
        &self,
        bytes: &[u8],
        start: usize,
        end: usize,
        fuel: &mut usize,
    ) -> Option<(usize, usize)> {
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let cache = cache.get_or_insert_with(|| self.dfa.create_cache());
        let input = Input::new(bytes).range(start..end).anchored(Anchored::Yes);
        let mut state = self.dfa.start_state_forward(cache, &input).ok()?;
        let mut last = None;
        for (offset, &byte) in bytes[start..end].iter().enumerate() {
            *fuel = fuel.checked_sub(1)?;
            state = self.dfa.next_state(cache, state, byte).ok()?;
            if state.is_match() {
                last = Some((
                    start + offset,
                    self.dfa.match_pattern(cache, state, 0).as_usize(),
                ));
            } else if state.is_dead() || state.is_quit() {
                return last;
            }
        }
        state = if let Some(&next) = bytes.get(end) {
            self.dfa.next_state(cache, state, next).ok()?
        } else {
            self.dfa.next_eoi_state(cache, state).ok()?
        };
        if state.is_match() {
            last = Some((end, self.dfa.match_pattern(cache, state, 0).as_usize()));
        }
        last
    }
}

#[derive(Debug)]
pub(super) struct MatchMode {
    variants: [Option<(Matcher, Vec<usize>)>; 2],
    pub(super) parts: Vec<[Option<Matcher>; 2]>,
    conditional: bool,
}

impl MatchMode {
    pub(super) fn find(
        &self,
        bytes: &[u8],
        at: usize,
        limit: usize,
        value: bool,
        fuel: &mut usize,
    ) -> Option<(usize, usize)> {
        let (matcher, rules) = self.variants[usize::from(self.conditional && value)].as_ref()?;
        let (end, pattern) = matcher.find(bytes, at, limit, fuel)?;
        (end > at).then_some((end, rules[pattern]))
    }
}

pub(super) fn compile(program: &Program) -> Result<Vec<MatchMode>, String> {
    let mut left = MATCHERS;
    let mut build = |patterns: &[&str], at: &str, kind| {
        left = left
            .checked_sub(1)
            .ok_or_else(|| format!("{at}: too many matchers"))?;
        Matcher::build(patterns, at, kind)
    };
    program
        .modes
        .iter()
        .map(|mode| compile_mode(mode, &mut build))
        .collect()
}

fn compile_mode(
    mode: &Mode,
    build: &mut impl FnMut(&[&str], &str, MatchKind) -> Result<Matcher, String>,
) -> Result<MatchMode, String> {
    let patterns: Vec<_> = mode
        .rules
        .iter()
        .map(|rule| match (&rule.lead_re, &rule.ahead_re) {
            (None, None) => rule.body.0.clone(),
            (lead, ahead) => format!(
                "(?:{})(?:{})(?:{})",
                lead.as_deref().unwrap_or(""),
                rule.body.0,
                ahead.as_deref().unwrap_or(""),
            ),
        })
        .collect();
    for (rule, pattern) in mode.rules.iter().zip(&patterns) {
        let matcher = Matcher::build(&[pattern], &rule.body.1, MatchKind::All)?;
        if matcher.find(b"", 0, 0, &mut 1).is_some() {
            return Err(format!("{}: regex can match empty text", rule.body.1));
        }
    }
    let conditional = mode.rules.iter().any(|rule| rule.when.is_some());
    let mut variants = [None, None];
    for (index, value) in [false, true]
        .into_iter()
        .take(if conditional { 2 } else { 1 })
        .enumerate()
    {
        let chosen: Vec<_> = mode
            .rules
            .iter()
            .enumerate()
            .filter_map(|(index, rule)| rule.when.is_none_or(|when| when == value).then_some(index))
            .collect();
        if !chosen.is_empty() {
            let patterns: Vec<_> = chosen
                .iter()
                .map(|&index| patterns[index].as_str())
                .collect();
            variants[index] = Some((build(&patterns, &mode.at, MatchKind::All)?, chosen));
        }
    }
    let parts = mode
        .rules
        .iter()
        .map(|rule| {
            let lead = rule.lead_re.as_deref();
            let body = (lead.is_some() || rule.ahead_re.is_some()).then_some(rule.body.0.as_str());
            let mut compile_part = |pattern: Option<&str>| {
                pattern
                    .map(|pattern| build(&[pattern], &rule.body.1, MatchKind::LeftmostFirst))
                    .transpose()
            };
            Ok([compile_part(lead)?, compile_part(body)?])
        })
        .collect::<Result<_, String>>()?;
    Ok(MatchMode {
        variants,
        parts,
        conditional,
    })
}
