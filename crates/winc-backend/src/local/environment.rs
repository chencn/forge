//! 新启动的本机子进程所用的环境变量。
//!
//! Windows 上进程的环境在启动时确定，之后系统和用户的环境变量改变时不会更新，因此每次重新读取
//! 系统记录的环境，与继承来的环境合并。

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::OnceLock;

/// 环境变量列表，元素为（名字，值）。
type Vars = Vec<(OsString, OsString)>;

/// 返回新启动的本机子进程所用的环境变量。
///
/// Windows 上是继承来的环境与系统当前记录的系统、用户环境变量合并的结果，读取失败时只用继承来的
/// 环境。启动 Winc 的程序临时设置的变量和加入 `PATH` 的目录保留不变。第一次调用时记下系统的记录，
/// 之后据此判断哪些变量有变化，因此进程启动时应先调用一次。其他平台上就是继承来的环境。
pub fn environment() -> Vec<(OsString, OsString)> {
    static AT_START: OnceLock<Option<Vars>> = OnceLock::new();
    let inherited = std::env::vars_os().collect();
    let mut initialized = false;
    let start = AT_START.get_or_init(|| {
        initialized = true;
        recorded()
    });
    let fresh;
    let now = if initialized {
        start.as_ref()
    } else {
        fresh = recorded();
        fresh.as_ref()
    };
    match now {
        Some(now) => merge(inherited, start.as_ref().unwrap_or(now), now),
        None => inherited,
    }
}

/// 把系统记录的变化合并到继承来的环境 `vars`：`start` 是进程启动时的记录，`now` 是当前的记录。
///
/// 继承来的值与 `start` 相同的变量改用 `now` 的值，`now` 中已没有的去掉。值不同的是启动 Winc 的
/// 程序设置的，保留，其中 `PATH` 逐个目录合并（[`merge_path`]）。继承来的环境缺少的变量按 `now`
/// 补上。
fn merge(mut vars: Vars, start: &Vars, now: &Vars) -> Vars {
    for (name, value) in now {
        let old = value_of(start, name);
        match vars.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            None => vars.push((name.clone(), value.clone())),
            Some((_, own)) if old == Some(own) => own.clone_from(value),
            Some((_, own)) if name.eq_ignore_ascii_case("PATH") => {
                *own = merge_path(own, old.unwrap_or_default(), value);
            }
            Some(_) => {}
        }
    }
    vars.retain(|(name, value)| {
        value_of(now, name).is_some() || value_of(start, name) != Some(value)
    });
    vars
}

/// 返回 `vars` 中变量 `name` 的值，名字不区分大小写。
fn value_of<'a>(vars: &'a Vars, name: &OsStr) -> Option<&'a OsStr> {
    vars.iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_os_str())
}

/// 合并 `PATH`：去掉 `own` 中 `start` 有而 `now` 没有的目录，补上 `now` 有而 `own` 没有的目录，
/// 其余目录的顺序不变。
///
/// 补上的目录紧跟在 `now` 中排在它前面的目录之后。目录不区分大小写，忽略末尾的分隔符。
fn merge_path(own: &OsStr, start: &OsStr, now: &OsStr) -> OsString {
    let split = |path: &OsStr| -> Vec<(OsString, PathBuf)> {
        std::env::split_paths(path)
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(|dir| {
                let key = dir.components().as_path().as_os_str().to_ascii_lowercase();
                (key, dir)
            })
            .collect()
    };
    let has = |dirs: &[(OsString, PathBuf)], key: &OsStr| dirs.iter().any(|(k, _)| k == key);
    let (start, now) = (split(start), split(now));
    let mut dirs = split(own);
    dirs.retain(|(key, _)| has(&now, key) || !has(&start, key));

    // 排在最前的目录没有前一个可参照，放在第一个来自系统记录的目录之前。
    let first = dirs.iter().position(|(key, _)| has(&now, key));
    let mut at = first.unwrap_or(dirs.len());
    for (key, dir) in now {
        match dirs.iter().rposition(|(k, _)| *k == key) {
            Some(index) => at = at.max(index + 1),
            None => {
                dirs.insert(at, (key, dir));
                at += 1;
            }
        }
    }
    std::env::join_paths(dirs.into_iter().map(|(_, dir)| dir)).unwrap_or_else(|_| own.to_owned())
}

/// 返回系统当前记录的系统和用户环境变量，读取失败时返回 `None`。
#[cfg(windows)]
#[allow(unsafe_code)] // 读取系统记录的环境只能调用系统接口
fn recorded() -> Option<Vars> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
    use windows_sys::Win32::System::Environment::{
        CreateEnvironmentBlock, DestroyEnvironmentBlock,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token = std::ptr::null_mut();
    let access = TOKEN_QUERY | TOKEN_DUPLICATE;
    // SAFETY: 当前进程的伪句柄始终有效，`token` 是可写的输出位置。
    if unsafe { OpenProcessToken(GetCurrentProcess(), access, &raw mut token) } == 0 {
        return None;
    }
    let mut block = std::ptr::null_mut();
    // SAFETY: `token` 刚打开，带有所需的权限，之后不再使用。`block` 是可写的输出位置。
    let created = unsafe {
        let created = CreateEnvironmentBlock(&raw mut block, token, 0);
        CloseHandle(token);
        created
    };
    if created == 0 {
        return None;
    }

    let mut vars = Vars::new();
    let mut entry = block.cast_const().cast::<u16>();
    loop {
        // SAFETY: 环境块由以 0 结尾的 UTF-16 字符串依次组成，以空字符串结束，`entry` 指向其中
        // 一个字符串的开头。
        let text = unsafe {
            let len = (0..).take_while(|&i| *entry.add(i) != 0).count();
            std::slice::from_raw_parts(entry, len)
        };
        if text.is_empty() {
            break;
        }
        // 名字为空的不是普通的环境变量。
        if let Some(eq) = text
            .iter()
            .position(|&c| c == u16::from(b'='))
            .filter(|&eq| eq > 0)
        {
            let (name, value) = (&text[..eq], &text[eq + 1..]);
            vars.push((OsString::from_wide(name), OsString::from_wide(value)));
        }
        // SAFETY: 跳过字符串和结尾的 0，仍在环境块之内。
        entry = unsafe { entry.add(text.len() + 1) };
    }
    // SAFETY: `block` 由 `CreateEnvironmentBlock` 分配，内容已复制，之后不再使用。
    unsafe { DestroyEnvironmentBlock(block) };
    Some(vars)
}

/// 其他平台没有这样的记录。
#[cfg(not(windows))]
fn recorded() -> Option<Vars> {
    None
}

#[cfg(test)]
mod tests;
