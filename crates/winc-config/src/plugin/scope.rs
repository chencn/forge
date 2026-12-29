//! 解析条目时可用的清单信息，以及依赖设置、输入与权限的检查。

use super::issue::{Issue, Reason};
use super::permissions::invocations;
use super::variables::{shell_words, written};
use super::{
    Input, Permission, Platform, Platforms, ProblemPattern, Reference, Setting, permits,
    permits_direct, permits_tool, plain_program, references, relative_path,
};

/// 解析条目时可用的清单信息。设置与输入在其他贡献之前解析。
#[derive(Debug, Clone, Copy)]
pub(super) struct Scope<'a> {
    /// 顶层声明的系统，条目的 `platforms` 须在其中。
    pub platforms: Platforms,
    /// 顶层声明的权限。
    pub permissions: &'a [Permission],
    /// 有效的设置。
    pub settings: &'a [Setting],
    /// 有效的输入。
    pub inputs: &'a [Input],
    /// 清单顶层命名的问题模式。
    pub problem_patterns: &'a [(String, Option<Vec<ProblemPattern>>)],
    /// 条目是否为快速打开面板的来源，可以引用 `picker:` 变量。
    pub picker: bool,
}

/// 工具命令的种类，决定可以使用的占位符。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolKind {
    /// 语言服务器。
    Server,
    /// 格式化或修复命令。
    Formatter,
}

/// 引用所在的位置，决定只能作为整个参数引用的设置与输入能否出现。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    /// 不能出现，例如工作目录、环境变量与输出路径。
    Text,
    /// `args` 中的一项，须单独构成这一项。
    Item,
    /// 交给 shell 的命令行，须单独构成一个词。
    Words,
}

/// 是否是 `${file:nearest:<name>}` 可查找的名称：单个文件或目录名，符合插件路径各段的规则。
/// Windows 上 `C:` 这样的名称会换掉整个路径，设备名和 `:` 后的数据流名称也不是普通文件。
fn valid_marker(name: &str) -> bool {
    !name.contains('/') && relative_path(name).is_some()
}

impl Scope<'_> {
    /// 返回键为 `key` 的设置。
    pub fn setting(&self, key: &str) -> Option<&Setting> {
        self.settings.iter().find(|setting| setting.key == key)
    }

    /// 返回键为 `key` 的输入。
    pub fn input(&self, key: &str) -> Option<&Input> {
        self.inputs.iter().find(|input| input.key == key)
    }

    /// 检查插件命令字段中的引用：设置与输入须已声明，`file:` 等变量须已知。`env` 为假时
    /// 不能引用机密设置或机密输入。
    pub fn command_references(&self, text: &str, env: bool) -> Result<(), Issue> {
        for reference in references(text).filter_map(|(_, reference)| reference) {
            let mark = |reason: Reason| Issue::from(reason).marking(&written(reference));
            let secret = match reference {
                Reference::Setting(key) => match self.setting(key) {
                    Some(setting) => setting.is_secret(),
                    None => return Err(mark(Reason::UnknownSetting(key.to_owned()))),
                },
                Reference::Input(key) => match self.input(key) {
                    Some(input) => input.is_secret(),
                    None => return Err(mark(Reason::UnknownInput(key.to_owned()))),
                },
                Reference::Context(variable) if variable.is_picker() && !self.picker => {
                    return Err(mark(Reason::PickerVariable(written(reference))));
                }
                Reference::Context(_) => false,
                Reference::Nearest(name) => {
                    if !valid_marker(name) {
                        return Err(mark(Reason::BadNearest(name.to_owned())));
                    }
                    false
                }
                Reference::Unknown(_) => {
                    return Err(mark(Reason::UnknownVariable(written(reference))));
                }
            };
            if secret && !env {
                return Err(mark(Reason::SecretReference));
            }
        }
        Ok(())
    }

    /// 检查只能作为整个参数引用的设置与输入只出现在 `place` 允许的位置。
    pub fn whole_references(&self, text: &str, place: Place) -> Result<(), Issue> {
        let words = if place == Place::Words {
            shell_words(text)
        } else {
            Vec::new()
        };
        let found = references(text).filter_map(|(_, reference)| reference);
        for (index, reference) in found.enumerate() {
            let whole = match reference {
                Reference::Setting(key) => self.setting(key).is_some_and(Setting::whole_only),
                Reference::Input(key) => self.input(key).is_some_and(Input::whole_only),
                _ => false,
            };
            let alone = match place {
                Place::Text => false,
                Place::Item => text == written(reference),
                Place::Words => words.get(index).copied().unwrap_or(false),
            };
            if whole && !alone {
                let name = written(reference);
                return Err(Issue::from(Reason::WholeArgument(name.clone())).marking(&name));
            }
        }
        Ok(())
    }

    /// 检查工具命令中的引用：只能引用已声明的非机密设置。
    pub fn tool_references(&self, text: &str, kind: ToolKind) -> Result<(), Issue> {
        for reference in references(text).filter_map(|(_, reference)| reference) {
            let mark = |reason: Reason| Issue::from(reason).marking(&written(reference));
            match reference {
                Reference::Setting(key) => match self.setting(key) {
                    Some(setting) if setting.is_secret() => {
                        return Err(mark(Reason::SecretReference));
                    }
                    Some(setting) if setting.whole_only() => {
                        return Err(mark(Reason::WholeArgument(written(reference))));
                    }
                    Some(_) => {}
                    None => return Err(mark(Reason::UnknownSetting(key.to_owned()))),
                },
                Reference::Unknown(_) => {
                    return Err(mark(Reason::UnknownVariable(written(reference))));
                }
                Reference::Input(_) | Reference::Context(_) | Reference::Nearest(_) => {
                    let name = written(reference);
                    return Err(mark(match kind {
                        ToolKind::Formatter => Reason::ToolVariable(name),
                        ToolKind::Server => Reason::ServerVariable(name),
                    }));
                }
            }
        }
        Ok(())
    }

    /// 检查权限是否覆盖命令行在 `platforms` 各系统上启动的程序。`shell` 为真时命令行交给
    /// shell 执行，否则直接启动。
    pub fn permitted(&self, line: &str, shell: bool, platforms: Platforms) -> Result<(), Issue> {
        let permit = if shell { permits } else { permits_tool };
        if platforms
            .iter()
            .all(|platform| permit(self.permissions, line, platform == Platform::Windows))
        {
            return Ok(());
        }
        let program = if shell {
            plain_program(line)
        } else {
            crate::split_tool_command(line, None)
                .ok()
                .and_then(|words| words.into_iter().next())
        };
        Err(match program {
            Some(program)
                if platforms.iter().any(|platform| {
                    let windows = platform == Platform::Windows;
                    invocations(self.permissions, &program, windows)
                        .next()
                        .is_some()
                }) =>
            {
                Reason::InvocationOnlyDirect(program)
            }
            Some(program) => Reason::Uncovered(program),
            None => Reason::UncoveredLine,
        }
        .into())
    }

    /// 检查权限是否覆盖以参数 `args` 不经 shell 直接启动的程序 `program`。
    pub fn permitted_direct(
        &self,
        program: &str,
        args: &[String],
        platforms: Platforms,
    ) -> Result<(), Issue> {
        if platforms.iter().all(|platform| {
            permits_direct(
                self.permissions,
                program,
                args,
                platform == Platform::Windows,
            )
        }) {
            return Ok(());
        }
        let expected = platforms.iter().find_map(|platform| {
            let windows = platform == Platform::Windows;
            invocations(self.permissions, program, windows).next()
        });
        Err(match expected {
            Some(start) => Reason::InvocationArgs(program.to_owned(), start.to_vec()),
            None => Reason::Uncovered(program.to_owned()),
        }
        .into())
    }
}
