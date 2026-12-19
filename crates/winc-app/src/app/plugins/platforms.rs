//! 根据程序所在主机选择插件适用的系统。

use std::path::Path;

use winc_backend::remote::{self, Host};
use winc_config::plugin::{Platform, Platforms};
use winc_editor::format::ToolPlace;

pub(in crate::app) fn program_platform(folder: Option<&Path>) -> Option<Platform> {
    let place = folder.map_or(ToolPlace::Local, ToolPlace::of);
    platform_on(&place, remote::host)
}

/// 返回运行命令的主机的处理器架构。WSL 与本机相同，远端主机由连接时的引导脚本得知。
pub(in crate::app) fn program_arch(folder: Option<&Path>) -> Option<&'static str> {
    match folder.map_or(ToolPlace::Local, ToolPlace::of) {
        ToolPlace::Local | ToolPlace::Wsl(_) => Some(std::env::consts::ARCH),
        ToolPlace::Remote(target) => remote::arch(&target),
    }
}

fn platform_on(
    place: &ToolPlace,
    host: impl FnOnce(&winc_backend::Target) -> Option<Host>,
) -> Option<Platform> {
    match place {
        ToolPlace::Local => Some(Platform::LOCAL),
        ToolPlace::Wsl(_) => Some(Platform::Linux),
        ToolPlace::Remote(target) => remote_platform(host(target)),
    }
}

fn remote_platform(host: Option<Host>) -> Option<Platform> {
    match host {
        Some(Host::Macos) => Some(Platform::Macos),
        Some(Host::Linux) => Some(Platform::Linux),
        Some(Host::Windows(_)) => Some(Platform::Windows),
        Some(Host::Unix) | None => None,
    }
}

pub(in crate::app) fn matches_platform(platforms: Platforms, platform: Option<Platform>) -> bool {
    platform.map_or_else(
        || platforms.includes(Platforms::UNIX),
        |os| platforms.contains(os),
    )
}

pub(super) fn platform_status(platforms: Platforms) -> Option<String> {
    if platforms.contains(Platform::LOCAL) {
        return None;
    }
    let mut names = platforms.iter().map(Platform::name);
    let first = names.next()?;
    Some(match names.next() {
        Some(second) => winc_i18n::t!(
            "settings-plugin-platforms-two",
            first = first,
            second = second
        ),
        None => winc_i18n::t!("settings-plugin-platforms-one", first = first),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_platform_follows_local_wsl_and_remote_hosts() {
        assert_eq!(program_platform(None), Some(Platform::LOCAL));
        let wsl = ToolPlace::Wsl("Ubuntu".to_owned());
        assert_eq!(platform_on(&wsl, |_| panic!()), Some(Platform::Linux));
        let place = ToolPlace::Remote(winc_backend::Target::new("example.org").unwrap());
        for (host, expected) in [
            (Some(Host::Linux), Some(Platform::Linux)),
            (Some(Host::Macos), Some(Platform::Macos)),
            (
                Some(Host::Windows(remote::Shell::Posix)),
                Some(Platform::Windows),
            ),
            (None, None),
        ] {
            assert_eq!(platform_on(&place, |_| host), expected);
        }
        assert!(matches_platform(Platforms::UNIX, None));
        assert!(matches_platform(Platforms::ALL, None));
    }
}
