//! 在浏览器中打开远程仓库里的提交、分支，或复制其网页链接。

use winc_editor::git::{Branch, Forge, WebRepo};
use winc_i18n::t;

use super::branch::split_upstream;
use crate::app::{App, NoticeKind};

impl App {
    /// 远程 `remote` 的网页；`None` 时取当前分支上游所在的远程，其次是 `origin`，再次是第一个
    /// 远程。远程地址没有网页（本地路径）时为 `None`。
    pub(in crate::app) fn web_repo(&self, remote: Option<&str>) -> Option<WebRepo> {
        let upstream = (self.git.branches.iter())
            .find(|b| b.current && !b.remote)
            .and_then(|b| b.upstream.as_deref())
            .and_then(|u| split_upstream(u, &self.git.remotes))
            .map(|(remote, _)| remote);
        let list = &self.git.remote_list;
        let found = match remote.or(upstream) {
            Some(name) => list.iter().find(|r| r.name == name),
            None => (list.iter().find(|r| r.name == "origin")).or(list.first()),
        }?;
        let forges = &self.config.git_forges;
        WebRepo::of(&found.url, |host| {
            forges.get(host).and_then(|f| Forge::parse(f))
        })
    }

    /// 分支 `branch` 在远程仓库中的网页：远程分支就是它自己，本地分支是它的上游；本地分支没有
    /// 上游时为 `None`。
    pub(in crate::app) fn branch_web_link(&self, branch: &Branch) -> Option<String> {
        let tracked = match branch.remote {
            true => Some(branch.name.as_str()),
            false => branch.upstream.as_deref(),
        }?;
        let (remote, name) = split_upstream(tracked, &self.git.remotes)?;
        Some(self.web_repo(Some(remote))?.branch(name))
    }

    /// 在浏览器中打开网页链接 `url`，`copy` 为真时改为复制到剪贴板。
    pub(in crate::app) fn open_web_link(&mut self, url: String, copy: bool) {
        if copy {
            self.flash(t!("git-web-link-copied"));
            self.set_clipboard(url, false);
        } else if let Err(e) = crate::system::open_url(&url) {
            let reason = e.to_string();
            self.notify(
                NoticeKind::Error,
                t!("git-web-link-failed", error = reason.as_str()),
            );
        }
    }
}
