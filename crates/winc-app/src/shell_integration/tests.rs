//! 右键菜单和文件类型登记的测试：用内存里的注册表代替系统的。

use std::collections::BTreeMap;
use std::path::Path;

use winc_i18n::Locale;

use super::registry::*;

/// 内存里的注册表：（是否全机之下，注册表项）到各个值；数字写成十进制的文字。
#[derive(Default)]
struct Fake(BTreeMap<(bool, String), BTreeMap<String, String>>);

impl Fake {
    /// 返回当前用户之下 `key` 中名为 `name` 的值。
    fn value(&self, key: &str, name: &str) -> Option<&str> {
        let values = self.0.get(&(false, key.to_owned()))?;
        values.get(name).map(String::as_str)
    }

    /// 在全机之下登记右键菜单，如同 MSI 安装的那样。
    fn with_machine_menu(mut self) -> Fake {
        for class in MENU_CLASSES {
            let key = format!(r"{}\command", menu_key(class));
            self.0.entry((true, key)).or_default();
        }
        self
    }
}

impl Registry for Fake {
    fn has_key(&self, machine: bool, key: &str) -> bool {
        self.0.contains_key(&(machine, key.to_owned()))
    }

    fn has_value(&self, key: &str, name: &str) -> bool {
        self.value(key, name).is_some()
    }

    fn set_text(&mut self, key: &str, name: &str, data: &str) {
        let values = self.0.entry((false, key.to_owned())).or_default();
        values.insert(name.to_owned(), data.to_owned());
    }

    fn set_number(&mut self, key: &str, name: &str, data: u32) {
        if let Some(values) = self.0.get_mut(&(false, key.to_owned())) {
            values.insert(name.to_owned(), data.to_string());
        }
    }

    fn delete_value(&mut self, key: &str, name: &str) {
        if let Some(values) = self.0.get_mut(&(false, key.to_owned())) {
            values.remove(name);
        }
    }

    fn delete_tree(&mut self, key: &str) {
        let under = format!(r"{key}\");
        self.0
            .retain(|(machine, k), _| *machine || !(k == key || k.starts_with(&under)));
    }

    fn delete_if_empty(&mut self, key: &str) {
        let under = format!(r"{key}\");
        let children = self.0.keys().any(|(m, k)| !*m && k.starts_with(&under));
        let entry = (false, key.to_owned());
        if !children && self.0.get(&entry).is_some_and(BTreeMap::is_empty) {
            self.0.remove(&entry);
        }
    }
}

/// 测试用的菜单：程序在带空格的目录里，文字是中文的。
fn menu() -> Menu<'static> {
    let (file, folder) = menu_labels(Locale::ZhCn);
    Menu {
        exe: Path::new(r"C:\Program Files\Forge\forge.exe"),
        file,
        folder,
    }
}

#[test]
fn a_machine_wide_menu_is_hidden_rather_than_removed() {
    let mut registry = Fake::default().with_machine_menu();
    assert!(menu_on(&registry));

    // 全机之下的登记改不了：在当前用户之下遮住它，不另写一份。
    set_menu(&mut registry, None, false);
    assert!(!menu_on(&registry));
    for class in MENU_CLASSES {
        let key = menu_key(class);
        assert_eq!(registry.value(&key, "LegacyDisable"), Some(""));
        assert!(registry.has_key(true, &format!(r"{key}\command")));
        assert!(!registry.has_key(false, &format!(r"{key}\command")));
    }

    set_menu(&mut registry, Some(&menu()), false);
    assert!(menu_on(&registry));
    for class in MENU_CLASSES {
        let key = menu_key(class);
        assert_eq!(registry.value(&key, "LegacyDisable"), None);
        assert_eq!(registry.value(&key, ""), None);
    }
}

#[test]
fn listing_the_file_types_keeps_other_programs_entries() {
    let mut registry = Fake::default();
    registry.0.entry((false, CHOICES.to_owned())).or_default();
    let json = r"Software\Classes\.JSON\OpenWithProgids";
    registry.set_text(json, "other.json", "");
    assert!(!types_on(&registry));

    set_types(&mut registry, true);
    assert!(types_on(&registry));
    for kind in FILE_TYPES {
        let (key, name) = listing(kind);
        assert_eq!(registry.value(&key, &name), Some(""), "{kind}");
    }
    assert_eq!(registry.value(CHOICES, "FileTypes"), Some("1"));

    // 去掉：只删本应用的那一项，别的程序的留着；空了的项一并去掉。
    set_types(&mut registry, false);
    assert!(!types_on(&registry));
    assert_eq!(registry.value(json, "other.json"), Some(""));
    assert_eq!(registry.value(json, "forge.JSON"), None);
    assert!(!registry.has_key(false, r"Software\Classes\.MD\OpenWithProgids"));
    assert!(!registry.has_key(false, r"Software\Classes\.MD"));
    // 记为关：安装程序默认会列入，升级时据此保持关着。
    assert_eq!(registry.value(CHOICES, "FileTypes"), Some("0"));
}

#[test]
fn registering_default_apps_writes_no_default_program() {
    let mut registry = Fake::default();
    let exe = Path::new(r"C:\Portable\forge.exe");
    register_default_apps(&mut registry, exe, capability_description(Locale::EnUs));

    // 默认程序记在 `Software\Classes\.<扩展名>` 下，登记不能写到那里。
    assert!(
        registry
            .0
            .keys()
            .all(|(_, key)| !key.starts_with(r"Software\Classes\."))
    );
    let files = format!(r"{CAPABILITIES}\FileAssociations");
    assert_eq!(registry.value(&files, ".txt"), Some("forge.file"));
    let command = registry.value(r"Software\Classes\forge.file\shell\open\command", "");
    assert_eq!(command, Some(r#""C:\Portable\forge.exe" "%1""#));
}
