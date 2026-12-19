//! 保存：内容与返回的文件信息、已有文件属性的保留、退回原地写入的条件，以及失败时不留痕迹。

use std::path::PathBuf;

use super::*;
use crate::{Target, virtual_path};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("winc-backend-save-{}", std::process::id()))
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn in_memory() -> SaveOptions<'static> {
    SaveOptions {
        in_memory: true,
        ..SaveOptions::default()
    }
}

/// 目录中的文件名，用于确认没有留下临时文件。
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_failed_write_leaves_the_file_and_the_folder_untouched() {
    let dir = scratch("failed");
    let file = dir.join("note.txt");
    std::fs::write(&file, "old").unwrap();
    let error = save(&file, &SaveOptions::default(), |out| {
        out.write_all(b"partial")?;
        Err(io::Error::other("stop"))
    })
    .unwrap_err();
    assert!(matches!(error, SaveError::Io(_)), "{error}");
    assert_eq!(std::fs::read(&file).unwrap(), b"old");
    assert_eq!(names(&dir), ["note.txt"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_in_place_preference_and_the_callback_apply_to_existing_files_only() {
    let dir = scratch("options");
    let file = dir.join("note.txt");
    let called = std::cell::Cell::new(0);
    let callback = |target: &Path, temp: &Path| {
        assert!(target.ends_with("note.txt") && temp.exists() && temp != target);
        called.set(called.get() + 1);
        Ok(())
    };
    let options = SaveOptions {
        before_replace: Some(&callback),
        ..SaveOptions::default()
    };
    // 新文件没有可复制的属性，不调用回调。
    save(&file, &options, |out| out.write_all(b"one")).unwrap();
    assert_eq!(called.get(), 0);
    save(&file, &options, |out| out.write_all(b"two")).unwrap();
    assert_eq!(called.get(), 1);

    // 回调失败时放弃保存，不留临时文件。
    let failing = |_: &Path, _: &Path| Err(io::Error::other("stop"));
    let options = SaveOptions {
        before_replace: Some(&failing),
        ..SaveOptions::default()
    };
    assert!(save(&file, &options, |out| out.write_all(b"three")).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"two");
    assert_eq!(names(&dir), ["note.txt"]);

    // 原地写入不经过临时文件，也不调用回调。
    let options = SaveOptions {
        prefer_in_place: true,
        before_replace: Some(&callback),
        ..in_memory()
    };
    save(&file, &options, |out| out.write_all(b"four")).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"four");
    assert_eq!(called.get(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn virtual_paths_need_a_connection() {
    let file = virtual_path(&Target::new("unconnected-save").unwrap(), b"/tmp/note.txt");
    let error = save(&file, &in_memory(), |out| out.write_all(b"x")).unwrap_err();
    let SaveError::Io(error) = error else {
        panic!("{error}");
    };
    assert_eq!(error.kind(), io::ErrorKind::NotConnected);
}

/// 指向尚不存在的文件的符号链接：在它指向的位置新建，链接本身保留。
#[cfg(unix)]
#[test]
fn saving_through_a_dangling_link_creates_its_target() {
    let dir = scratch("dangling");
    let (link, hop, target) = (dir.join("link"), dir.join("hop"), dir.join("sub/real.txt"));
    std::fs::create_dir(dir.join("sub")).unwrap();
    // 两层链接，第二层用相对路径。
    std::os::unix::fs::symlink(&hop, &link).unwrap();
    std::os::unix::fs::symlink("sub/real.txt", &hop).unwrap();
    save(&link, &in_memory(), |out| out.write_all(b"hello")).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"hello");
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert!(std::fs::symlink_metadata(&hop).unwrap().is_symlink());

    // 成环的链接解析不出目标：按原路径处理，不无限循环。
    let (a, b) = (dir.join("a"), dir.join("b"));
    std::os::unix::fs::symlink(&b, &a).unwrap();
    std::os::unix::fs::symlink(&a, &b).unwrap();
    assert_eq!(link_target(&a), None);
    let _ = std::fs::remove_dir_all(&dir);
}
