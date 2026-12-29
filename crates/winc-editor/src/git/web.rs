//! 远程仓库的网页：由远程地址得出仓库的网址，再拼出提交、分支的网页链接。

/// 托管远程仓库的平台，决定网页链接的写法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forge {
    /// `github.com` 与自建的 GitHub Enterprise。
    GitHub,
    /// `gitlab.com` 与自建的 GitLab。
    GitLab,
    /// `bitbucket.org`。
    Bitbucket,
    /// Gitea、Forgejo（`codeberg.org`）。
    Gitea,
}

impl Forge {
    /// 设置中写的平台名（`github`、`gitlab`、`bitbucket`、`gitea`，不区分大小写）。
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "github" => Some(Self::GitHub),
            "gitlab" => Some(Self::GitLab),
            "bitbucket" => Some(Self::Bitbucket),
            "gitea" | "forgejo" => Some(Self::Gitea),
            _ => None,
        }
    }
}

/// 远程仓库的网页：平台和仓库首页的网址（`https://host/owner/repo`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebRepo {
    /// 托管仓库的平台。
    pub forge: Forge,
    /// 仓库首页的网址，末尾不带 `/`。
    pub base: String,
}

impl WebRepo {
    /// 由远程地址 `url` 得出仓库的网页；`forges` 给出自建平台的域名对应哪种平台，其余按域名
    /// 判断，认不出的按 GitHub 的写法。
    ///
    /// 支持 `https://[user@]host[:port]/owner/repo[.git]`、`ssh://[user@]host[:port]/owner/repo`
    /// 和 `user@host:owner/repo`；本地路径、`file://` 地址没有网页，返回 `None`。
    pub fn of(url: &str, forges: impl Fn(&str) -> Option<Forge>) -> Option<Self> {
        let url = url.trim();
        // 网页的协议：http 的远程沿用 http，其余（https、SSH）都是 https。
        let web = if url.starts_with("http://") {
            "http"
        } else {
            "https"
        };
        let (host, path) = match url.split_once("://") {
            Some((scheme, rest)) => {
                if !matches!(scheme, "https" | "http" | "ssh" | "git" | "git+ssh") {
                    return None;
                }
                let (authority, path) = rest.split_once('/')?;
                let host = authority.rsplit('@').next()?;
                // 网页不在 SSH 的端口上：只有 http(s) 保留端口。
                let host = match scheme {
                    "https" | "http" => host,
                    _ => host.split(':').next()?,
                };
                (host, path)
            }
            None => {
                let (authority, path) = url.split_once(':')?;
                let host = authority.rsplit('@').next()?;
                if host.is_empty() || host.contains(['/', '\\']) || path.starts_with('/') {
                    return None;
                }
                (host, path)
            }
        };
        let host = super::hosts::forge_host(host);
        let path = path.trim_end_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path).trim_matches('/');
        if host.is_empty() || !path.contains('/') {
            return None;
        }
        let name = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
        let forge = forges(&name).unwrap_or_else(|| match name.as_str() {
            "bitbucket.org" => Forge::Bitbucket,
            "codeberg.org" => Forge::Gitea,
            _ if name.contains("gitlab") => Forge::GitLab,
            _ if name.contains("gitea") || name.contains("forgejo") => Forge::Gitea,
            _ => Forge::GitHub,
        });
        Some(Self {
            forge,
            base: format!("{web}://{host}/{path}"),
        })
    }

    /// 提交 `oid` 的网页。
    pub fn commit(&self, oid: &str) -> String {
        let at = match self.forge {
            Forge::GitHub | Forge::Gitea => "commit",
            Forge::GitLab => "-/commit",
            Forge::Bitbucket => "commits",
        };
        format!("{}/{at}/{}", self.base, encode(oid))
    }

    /// 远程分支 `branch`（不带远程名）的网页。
    pub fn branch(&self, branch: &str) -> String {
        let at = match self.forge {
            Forge::GitHub => "tree",
            Forge::GitLab => "-/tree",
            Forge::Bitbucket => "src",
            Forge::Gitea => "src/branch",
        };
        format!("{}/{at}/{}", self.base, encode(branch))
    }
}

/// 把分支名、提交号写进网址的路径：保留 `/`，其余不是字母、数字和 `-._~` 的字节按百分号编码。
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}
