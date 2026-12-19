use super::*;

#[test]
fn a_wire_path_must_be_absolute_and_free_of_nul() {
    for bad in [&b""[..], b"relative", b"/with\0nul"] {
        assert_eq!(parse(bad).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }
}

#[cfg(windows)]
#[test]
fn windows_paths_put_the_drive_first() {
    let path = |text: &str| Wire::Path(PathBuf::from(text));
    assert_eq!(parse(b"/").unwrap(), Wire::Root);
    assert_eq!(parse(b"/c:").unwrap(), path(r"C:\"));
    assert_eq!(parse(b"/C:/Users/me").unwrap(), path(r"C:\Users\me"));
    assert_eq!(
        parse(b"/UNC/server/share/dir").unwrap(),
        path(r"\\server\share\dir")
    );
    assert!(parse(b"/Users/me").is_err());
    assert!(parse(b"/UNC/server").is_err());

    assert_eq!(wire(Path::new(r"C:\")), b"/C:");
    assert_eq!(wire(Path::new(r"d:\Work\winc")), b"/D:/Work/winc");
    assert_eq!(wire(Path::new(r"\\?\C:\Users\me")), b"/C:/Users/me");
    assert_eq!(
        wire(Path::new(r"\\server\share\dir")),
        b"/UNC/server/share/dir"
    );
    assert_eq!(wire(Path::new(r"..\up\file")), b"../up/file");
    assert_eq!(wire(Path::new(r"\a b\c")), b"/a b/c");
}
