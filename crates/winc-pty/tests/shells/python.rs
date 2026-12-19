//! Python 项目内环境的启动测试：配置加载后的解释器选择、环境还原和项目脚本的执行边界。

use super::*;

fn project(t: &Temp, name: &str) -> PathBuf {
    let root = t.0.join("项目 with space ' $value");
    let venv = root.join(name);
    std::fs::create_dir_all(venv.join("bin")).unwrap();
    std::fs::write(venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    let python = venv.join("bin/python");
    write_script(&python, "#!/bin/sh\nprintf 'project-python\\n'\n");
    // 自动加载只调整环境；即使激活文件含有副作用也不读取。
    std::fs::write(venv.join("bin/activate"), "echo PROJECT_SCRIPT_EXECUTED\n").unwrap();
    root
}

fn start(shell: &str, t: &Temp, root: &Path, extra: &[(&str, &str)]) -> Option<Shell> {
    let program = find(shell)?;
    let mut client = Client::start();
    client.spawn_shell_in(
        1,
        &program,
        false,
        env(&t.home(), extra),
        &t.0.join("shell"),
        root,
    );
    client.send(ToHelper::Resize {
        tab: 1,
        size: winc_pty::protocol::Size {
            cols: 240,
            rows: 100,
            width: 1920,
            height: 1600,
        },
    });
    Some(Shell {
        client,
        blocks: Vec::new(),
        opens: Vec::new(),
    })
}

#[test]
fn project_environment_is_loaded_after_user_config_and_can_be_deactivated() {
    for shell in ["bash", "zsh", "fish"] {
        let t = Temp::new(&format!("python-{shell}"));
        let root = project(&t, ".venv");
        let startup = match shell {
            "bash" => "home/.bashrc",
            "zsh" => "home/.zshrc",
            _ => "home/.config/fish/config.fish",
        };
        let config = if shell == "fish" {
            "set -gx PATH /usr/bin /bin\ncd /\n"
        } else {
            "export PATH=/usr/bin:/bin\nPS1='python> '\ncd /\n"
        };
        t.write(startup, config);
        let Some(mut sh) = start(shell, &t, &root, &[("PYTHONHOME", "/old/python")]) else {
            continue;
        };
        let block = sh.run(
            "printenv VIRTUAL_ENV; command -v python; python; printenv PYTHONHOME || echo unset",
        );
        let expected = format!(
            "{}\n{}\nproject-python\nunset",
            root.join(".venv").display(),
            root.join(".venv/bin/python").display()
        );
        assert_eq!(sh.output(&block), expected, "{shell}");
        assert!(!sh.client.text().contains("PROJECT_SCRIPT_EXECUTED"));
        let block = sh.run(
            "deactivate; printenv VIRTUAL_ENV || echo unset; printenv PYTHONHOME; printenv PATH",
        );
        assert_eq!(
            sh.output(&block),
            "unset\n/old/python\n/usr/bin:/bin",
            "{shell}"
        );
        let block = sh.run("printenv VIRTUAL_ENV || echo still-unset");
        assert_eq!(sh.output(&block), "still-unset", "{shell}");
    }
}

#[test]
fn an_environment_the_user_did_not_allow_is_not_loaded() {
    for shell in ["bash", "zsh", "fish"] {
        let t = Temp::new(&format!("python-declined-{shell}"));
        let root = project(&t, ".venv");
        let Some(mut sh) = start(shell, &t, &root, &[("WINC_PYTHON", "0")]) else {
            continue;
        };
        let block = sh.run("printenv VIRTUAL_ENV || echo no-environment");
        assert_eq!(sh.output(&block), "no-environment", "{shell}");
        let block = sh.run("command -v python || echo no-python");
        assert!(
            !sh.output(&block).contains(root.to_str().unwrap()),
            "{shell}"
        );
        // 这个变量只给集成脚本读，不留在 shell 的环境里。
        let block = sh.run("printenv WINC_PYTHON || echo unset");
        assert_eq!(sh.output(&block), "unset", "{shell}");
    }
}
