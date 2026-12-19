//! 提交信息模板（`commit.template`）：提交信息框为空时填入模板，提交时去掉来自模板的注释行。
//!
//! 提交信息经标准输入交给 `git`，并且只整理空白（见 [`Git::commit_with`]），`#` 开头的行会原样
//! 进入提交。因此只去掉与模板中某个注释行相同的行，用户自己写的 `#42 …` 这样的行保留。

use super::*;

/// 当前仓库的提交信息模板，以及这一轮提交是否已经填过。
#[derive(Debug, Default)]
pub(in crate::app) struct Template {
    /// 模板的内容（见 [`Git::commit_template`]），没有配置、尚未读到时为 `None`。
    text: Option<String>,
    /// 这一轮提交已经填过模板：用户清空以后不再填，提交成功或换仓库后重新开始。
    shown: bool,
}

impl CommitState {
    /// 记下读到的提交信息模板 `text`。
    pub(in crate::app) fn set_template(&mut self, text: Option<String>) {
        self.template.text = text;
    }

    /// 提交成功：下一次提交信息框为空时重新填入模板。
    pub(in crate::app) fn template_used(&mut self) {
        self.template.shown = false;
    }

    /// 返回要提交的信息：去掉来自模板的注释行以及首尾的空白。
    pub(in crate::app) fn commit_message(&self) -> String {
        let template = self.template.text.as_deref();
        let kept: Vec<&str> = kept_lines(self.message.text(), template).collect();
        kept.join("\n").trim().to_owned()
    }

    /// 提交信息是否等于没写：去掉来自模板的注释行后只剩空白，或者与模板相同、没有改动。
    pub(in crate::app) fn message_unwritten(&self) -> bool {
        unwritten(self.message.text(), self.template.text.as_deref())
    }

    /// 文字 `text` 作为提交信息是否等于没写，规则同 [`CommitState::message_unwritten`]。
    pub(in crate::app) fn unwritten_text(&self, text: &str) -> bool {
        unwritten(text, self.template.text.as_deref())
    }
}

impl App {
    /// 提交信息框为空时填入提交信息模板，光标放在开头。
    ///
    /// 这一轮提交填过一次后不再填，用户清空的信息不会被换回模板。修改上一次提交、并入历史提交、
    /// 正在提交，以及合并、变基等操作进行中时不填：这些情况的提交信息另有来源。
    pub(in crate::app::git) fn prefill_commit_template(&mut self) {
        let commit = &self.git.commit;
        let Some(text) = commit.template.text.clone() else {
            return;
        };
        let operation = self.git.status.as_ref().and_then(|s| s.operation);
        let held = commit.amend || commit.into.is_some() || commit.busy || operation.is_some();
        if held || commit.template.shown || !commit.message.text().trim().is_empty() {
            return;
        }
        let commit = &mut self.git.commit;
        commit.template.shown = true;
        commit.message.set_text(&text);
        commit.message.set_caret(0, false);
        self.request_redraw();
    }
}

/// 行 `line` 是否来自模板 `template` 的注释行：以 `#` 开头，并且与模板中的某一行相同（忽略行尾
/// 空白）。
fn template_comment(line: &str, template: Option<&str>) -> bool {
    let line = line.trim_end();
    line.starts_with('#') && template.is_some_and(|t| t.lines().any(|c| c.trim_end() == line))
}

/// 返回 `text` 中除去来自模板的注释行以后的各行。
fn kept_lines<'a>(
    text: &'a str,
    template: Option<&'a str>,
) -> impl Iterator<Item = &'a str> + Clone + 'a {
    text.lines()
        .filter(move |line| !template_comment(line, template))
}

/// 返回 `text` 中除去来自模板的注释行和空行以后的各行，行尾空白已去掉。
fn content_lines<'a>(
    text: &'a str,
    template: Option<&'a str>,
) -> impl Iterator<Item = &'a str> + Clone + 'a {
    kept_lines(text, template)
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
}

/// 提交信息 `text` 是否等于没写：去掉来自模板 `template` 的注释行后只剩空白，或者其余各行与
/// 模板的各行相同（`git` 同样拒绝提交没有改动过的模板）。逐行比较，不分配内存。
fn unwritten(text: &str, template: Option<&str>) -> bool {
    let lines = content_lines(text, template);
    if lines.clone().next().is_none() {
        return true;
    }
    template.is_some_and(|t| lines.eq(content_lines(t, Some(t))))
}
