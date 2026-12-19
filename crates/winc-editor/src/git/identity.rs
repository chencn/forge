//! 远端仓库的提交者身份：远端主机和仓库都没有设置姓名或邮箱时，提交借用本机 Git 配置中的。

use std::sync::atomic::Ordering;

use super::*;

/// 借用的身份写入的环境变量：作者和提交者的姓名、邮箱各一个，只对一次提交生效。
const NAME_VARS: [&str; 2] = ["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"];
/// 同 [`NAME_VARS`]，邮箱的两个变量。
const EMAIL_VARS: [&str; 2] = ["GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"];

impl Git {
    /// 设置远端主机上的仓库没有提交者的姓名或邮箱时，提交是否借用本机 Git 配置中的，各个副本
    /// 共用该设置。仓库或那台主机自己设置了的项仍然使用。
    pub fn borrow_identity(&self, on: bool) {
        self.identity.store(on, Ordering::Relaxed);
    }

    /// 返回在仓库 `root` 中提交时要加上的环境变量：开启了 [`Git::borrow_identity`]、仓库在远端
    /// 主机上，且那里的 Git 配置缺少姓名或邮箱时，缺少的一项取本机 Git 配置中的。其余情况为空。
    ///
    /// 那台主机上为用户设置的变量（见 `winc_backend::remote::env`）中已有对应的变量时同样算作
    /// 设置了。本机也没有设置的项不加。要等远端应答，在后台线程上调用。
    pub(super) fn borrowed_identity(&self, root: &Path) -> Vec<(&'static str, String)> {
        if !self.identity.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let Some(at) = winc_backend::locate(root) else {
            return Vec::new();
        };
        let host = winc_backend::remote::env(&at.target);
        let set_on_host =
            |vars: &[&str]| host.iter().any(|(name, _)| vars.contains(&name.as_str()));
        let mut command = self.command(root);
        command
            .args(["config", "--get-regexp", r"^user\.(name|email)$"])
            .stderr(Stdio::null());
        // 两项都没有时 `git config` 以 1 退出，输出为空，同样按没有设置处理。
        let Ok(output) = process::run(&mut command, Vec::new(), SHOW_TIMEOUT, &Cancel::default())
        else {
            return Vec::new();
        };
        let output = String::from_utf8_lossy(&output.stdout);
        let has = |key: &str| {
            (output.lines()).any(|line| {
                line.split_once(' ')
                    .is_some_and(|(k, v)| k.eq_ignore_ascii_case(key) && !v.trim().is_empty())
            })
        };
        let mut env = Vec::new();
        for (key, vars) in [("user.name", NAME_VARS), ("user.email", EMAIL_VARS)] {
            if has(key) || set_on_host(&vars) {
                continue;
            }
            if let Some(value) = self.local_config(key) {
                env.extend(vars.map(|var| (var, value.clone())));
            }
        }
        env
    }

    /// 返回本机 Git 配置（用户的全局配置，其次是系统配置）中 `key` 的值，没有设置或本机没有
    /// `git` 时返回 `None`。不读任何仓库的配置。
    fn local_config(&self, key: &str) -> Option<String> {
        if !self.local {
            return None;
        }
        ["--global", "--system"].into_iter().find_map(|scope| {
            let mut command = self.shell.command(&self.program);
            if self.msys {
                msys::set_options(&mut command);
            }
            command
                .args(["config", scope, "--get", key])
                .stderr(Stdio::null());
            let output = process::run(&mut command, Vec::new(), SHOW_TIMEOUT, &Cancel::default());
            let output = output.ok().filter(|output| output.status.success())?;
            let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            (!value.is_empty()).then_some(value)
        })
    }
}
