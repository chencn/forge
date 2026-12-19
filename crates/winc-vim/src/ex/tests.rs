use super::*;

fn address(base: Base, offset: isize, moves: bool) -> Address {
    Address {
        base,
        offset,
        moves,
    }
}

#[test]
fn ranges_are_split_into_addresses() {
    let line = parse("2,$-1d x").unwrap();
    assert_eq!((line.cmd, line.bang, line.args), (Cmd::Delete, false, "x"));
    assert_eq!(
        line.addresses,
        [
            address(Base::Number(2), 0, false),
            address(Base::Last, -1, false)
        ]
    );

    let line = parse("%s/a/b/g").unwrap();
    assert_eq!((line.cmd, line.args), (Cmd::Substitute, "/a/b/g"));
    assert_eq!(line.addresses.len(), 2);

    let line = parse("'a;+2 y").unwrap();
    assert_eq!(
        line.addresses,
        [
            address(Base::Mark('a'), 0, true),
            address(Base::Current, 2, false)
        ]
    );

    let line = parse("/one/,?two\\?x?+ j!").unwrap();
    assert_eq!((line.cmd, line.bang), (Cmd::Join, true));
    assert_eq!(
        line.addresses,
        [
            address(Base::Forward("one".into()), 0, false),
            address(Base::Backward("two?x".into()), 1, false)
        ]
    );

    // 分隔符一侧省略的地址是当前行。
    let line = parse(",3>").unwrap();
    assert_eq!(line.cmd, Cmd::ShiftRight(1));
    assert_eq!(
        line.addresses,
        [
            address(Base::Current, 0, false),
            address(Base::Number(3), 0, false)
        ]
    );
    assert_eq!(parse("'").unwrap_err(), Message::BadRange);
}
