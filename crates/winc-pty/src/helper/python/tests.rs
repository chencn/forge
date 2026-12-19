//! Windows 环境加载的测试：候选顺序、大小写、无效环境和非交互式进程。

use super::*;
use std::path::PathBuf;

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("winc-pty-python-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn venv(&self, name: &str) {
        let root = self.0.join(name);
        std::fs::create_dir_all(root.join("Scripts")).unwrap();
        std::fs::write(root.join("pyvenv.cfg"), "home = C:\\Python\n").unwrap();
        std::fs::write(root.join("Scripts/python.exe"), []).unwrap();
    }

    fn activate(&self, program: &[u8], args: &[Vec<u8>], env: &mut Env) {
        activate(self.0.to_str().unwrap().as_bytes(), program, args, env);
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn value<'a>(env: &'a Env, name: &[u8]) -> Option<&'a [u8]> {
    env.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_slice())
}

#[test]
fn an_environment_the_user_did_not_allow_is_left_alone() {
    let t = Temp::new("declined");
    t.venv(".venv");
    let mut env = vec![
        (b"Path".to_vec(), b"C:\\Windows".to_vec()),
        (b"WINC_PYTHON".to_vec(), b"0".to_vec()),
    ];
    t.activate(br"C:\Windows\System32\cmd.exe", &[], &mut env);
    assert_eq!(value(&env, b"PATH"), Some(&b"C:\\Windows"[..]));
    assert_eq!(value(&env, b"VIRTUAL_ENV"), None);
    // 原生 shell 没有集成脚本删除这个变量，由辅助进程删除。
    assert_eq!(value(&env, b"WINC_PYTHON"), None);
}

/// 用户为项目选择的环境（虚拟环境或 conda 环境）取代启动目录中的环境，已有同类的活动环境时也换上。
#[test]
fn the_chosen_environment_replaces_the_one_in_the_folder() {
    let t = Temp::new("chosen");
    t.venv(".venv");
    t.venv("api-env");
    let conda = t.0.join("conda").join("envs").join("ml");
    std::fs::create_dir_all(conda.join("conda-meta")).unwrap();
    std::fs::write(conda.join("python.exe"), []).unwrap();
    let venv = t.0.join("api-env");
    // 每项：环境的目录、记下目录的变量、加入 `PATH` 的目录、记下名字的变量和名字。
    let cases = [
        (
            &venv,
            b"VIRTUAL_ENV".as_slice(),
            vec![venv.join("Scripts")],
            (b"VIRTUAL_ENV_PROMPT".as_slice(), b"(api-env) ".as_slice()),
        ),
        (
            &conda,
            b"CONDA_PREFIX",
            CONDA_DIRS.iter().map(|dir| conda.join(dir)).collect(),
            (b"CONDA_DEFAULT_ENV", b"ml"),
        ),
    ];
    for (root, key, dirs, (name, shown)) in cases {
        let root_text = root.to_str().unwrap();
        let mut env = vec![
            (b"PATH".to_vec(), b"C:\\Windows".to_vec()),
            (key.to_vec(), b"C:\\old".to_vec()),
            (b"WINC_PYTHON_ENV".to_vec(), root_text.as_bytes().to_vec()),
        ];
        t.activate(b"cmd.exe", &[], &mut env);
        let mut path: Vec<String> = (dirs.iter())
            .map(|dir| dir.to_str().unwrap().trim_end_matches('\\').to_owned())
            .collect();
        path.push("C:\\Windows".to_owned());
        assert_eq!(value(&env, b"PATH"), Some(path.join(";").as_bytes()));
        assert_eq!(value(&env, key), Some(root_text.as_bytes()));
        assert_eq!(value(&env, name), Some(shown));
        assert_eq!(value(&env, b"WINC_PYTHON_ENV"), None);
    }
}
