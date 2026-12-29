//! 协议编解码的往返测试：每种消息编码后解码应得到相同的值，坏数据必须报错。

use super::codec::kind;
use super::*;

fn sample_line() -> Line {
    Line {
        text: "a中b\u{301} ".into(),
        runs: vec![
            Run {
                start: 0,
                style: Style::default(),
            },
            Run {
                start: 1,
                style: Style {
                    fg: Color::Indexed(9),
                    bg: Color::Rgb(1, 2, 3),
                    underline_color: Color::Rgb(250, 0, 7),
                    attrs: Attrs(Attrs::BOLD | Attrs::ITALIC),
                    link: 3,
                },
            },
        ],
        wrapped: true,
        marks: Marks {
            flags: Marks::DONE | Marks::PROMPT,
            exit: -2,
            block: 70_000,
        },
    }
}

fn to_helper() -> Vec<ToHelper> {
    let size = Size {
        cols: 80,
        rows: 24,
        width: 1280,
        height: 768,
    };
    let remote = |event| ToHelper::Remote { tab: 9, event };
    vec![
        ToHelper::Spawn {
            tab: 7,
            program: Some(b"/bin/zsh".to_vec()),
            args: vec![b"-c".to_vec(), vec![0xff, 0]],
            login: true,
            cwd: "/tmp/目录".into(),
            env: vec![(b"PATH".to_vec(), b"/usr/bin".to_vec())],
            scrollback: 10_000,
            size,
            integration: Some(b"/Users/a/Library/Application Support/winc/shell".to_vec()),
            banner: Vec::new(),
            replay: b"\x1b[0;1mok\x1b[0m\r\n".to_vec(),
            record: Some("/tmp/记录/1".into()),
        },
        ToHelper::Spawn {
            tab: 8,
            program: None,
            args: vec![],
            login: false,
            cwd: vec![],
            env: vec![],
            scrollback: 0,
            size,
            integration: None,
            banner: b"\x1b[2m> run\x1b[0m\r\n".to_vec(),
            replay: Vec::new(),
            record: None,
        },
        ToHelper::Input {
            tab: 1,
            bytes: b"ls\r\x1b[A".to_vec(),
            rest: 7,
        },
        ToHelper::Resize { tab: 1, size },
        ToHelper::Credit { tab: 65535 },
        ToHelper::History {
            tab: 2,
            id: 9,
            start: 1 << 40,
            end: (1 << 40) + 50,
        },
        ToHelper::Output {
            tab: 2,
            id: 10,
            start: 3,
            end: 1 << 40,
        },
        ToHelper::Clear { tab: 3 },
        ToHelper::Record { tab: 4, save: true },
        ToHelper::Record {
            tab: 4,
            save: false,
        },
        ToHelper::Close { tab: 4 },
        ToHelper::Stop { tab: 4 },
        ToHelper::Theme(Theme {
            fg: [1, 2, 3],
            bg: [4, 5, 6],
            cursor: [7, 8, 9],
            palette: [[10, 11, 12]; 16],
        }),
        ToHelper::SpawnRemote {
            tab: 9,
            command: b"cd '/srv' && exec $SHELL -l".to_vec(),
            scrollback: 10_000,
            size,
            banner: Vec::new(),
            replay: b"ok\r\n".to_vec(),
            record: Some("/tmp/记录/2".into()),
        },
        remote(RemoteEvent::Output(vec![0xff, 0])),
        remote(RemoteEvent::Written(1 << 20)),
        remote(RemoteEvent::End(Some(-1))),
        remote(RemoteEvent::End(None)),
    ]
}

fn from_helper() -> Vec<FromHelper> {
    let size = Size {
        cols: 100,
        rows: 30,
        width: 1000,
        height: 600,
    };
    let remote = |request| FromHelper::Remote { tab: 9, request };
    vec![
        FromHelper::Hello {
            magic: MAGIC,
            version: VERSION,
            build: "0.1.81".into(),
        },
        FromHelper::Frame {
            tab: 1,
            frame: Frame {
                cols: 80,
                rows: 24,
                full: true,
                scroll: 2,
                lines: vec![(0, sample_line()), (23, Line::default())],
                cursor: Cursor {
                    row: 3,
                    col: 4,
                    shape: Some(CursorShape::Bar),
                    blink: Some(true),
                    visible: false,
                },
                modes: Modes(Modes::APP_CURSOR | Modes::MOUSE_SGR),
                keyboard: 1,
                history: (5, 99),
                cleared: 42,
            },
        },
        FromHelper::History {
            tab: 1,
            id: 3,
            start: 12,
            lines: vec![sample_line(), Line::default()],
            more: true,
        },
        FromHelper::Blocks {
            tab: 2,
            blocks: vec![
                Block {
                    id: 1,
                    prompt: 3,
                    command: 4,
                    output: Some(5),
                    end: Some(1 << 33),
                    exit: Some(-1),
                    duration: Some(12_400),
                    text: "cargo xtask test".into(),
                    cwd: b"/Users/a/winc".to_vec(),
                },
                Block {
                    id: 2,
                    prompt: 9,
                    command: 9,
                    ..Block::default()
                },
            ],
            early: true,
        },
        FromHelper::Blocks {
            tab: 3,
            blocks: vec![],
            early: false,
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Title("vim — 标题".into()),
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Cwd(b"/Users/a b".to_vec()),
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Bell,
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Notify {
                title: "构建".into(),
                body: "完成".into(),
            },
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Clipboard("复制".into()),
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Status(Some(crate::protocol::ProgramStatus {
                state: crate::protocol::StatusState::Blocked,
                kind: Some(crate::protocol::StatusKind::Question),
                progress: Some(40),
                app: Some("agent".into()),
                title: None,
                msg: Some("继续吗？".into()),
            })),
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Status(None),
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Link(2, "https://example.com".into()),
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Graphics(GraphicsEvent::Transmit {
                id: 7,
                format: ImageFormat::Png,
                compressed: false,
                width: 64,
                height: 32,
                data: vec![1, 2, 3, 4],
                placement: Some(ImagePlacement {
                    image_id: 7,
                    placement_id: 2,
                    alt: false,
                    line: 10,
                    col: 3,
                    cols: 8,
                    rows: 4,
                    fit_cells: true,
                    src_x: 0,
                    src_y: 0,
                    src_w: 64,
                    src_h: 32,
                    cell_x: 1,
                    cell_y: 2,
                    z: -1,
                }),
            }),
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Graphics(GraphicsEvent::Delete(ImageDelete::AtCell {
                alt: true,
                line: 4,
                col: 5,
                z: Some(2),
                free: true,
            })),
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Command(CommandMark::Done(Some(101))),
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Command(CommandMark::Done(None)),
        },
        FromHelper::Event {
            tab: 1,
            event: Event::Command(CommandMark::Output),
        },
        FromHelper::Event {
            tab: 2,
            event: Event::Open {
                path: b"/srv/\xff.rs".to_vec(),
                directory: false,
                line: 1 << 40,
                col: 5,
            },
        },
        FromHelper::Event {
            tab: 3,
            event: Event::Open {
                path: b"/srv/src".to_vec(),
                directory: true,
                line: 0,
                col: 0,
            },
        },
        FromHelper::Process {
            tab: 1,
            name: "cargo".into(),
        },
        FromHelper::Exited {
            tab: 1,
            code: 130,
            signal: None,
        },
        FromHelper::Exited {
            tab: 1,
            code: 143,
            signal: Some(15),
        },
        FromHelper::Disconnected { tab: 1 },
        FromHelper::Failed {
            tab: 1,
            reason: StartFailure::NotFound,
            program: "/bin/无".into(),
            error: String::new(),
        },
        FromHelper::Failed {
            tab: 2,
            reason: StartFailure::Refused,
            program: "sh".into(),
            error: "Permission denied".into(),
        },
        remote(RemoteRequest::Start {
            command: b"exec $SHELL -l".to_vec(),
            size,
        }),
        remote(RemoteRequest::Input(b"ls\r".to_vec())),
        remote(RemoteRequest::Resize(size)),
        remote(RemoteRequest::Read(7)),
        remote(RemoteRequest::Close),
    ]
}

/// 把所有消息编进一个字节流，再逐字节喂给解码器，解码结果必须与原消息相同。
fn round_trip<M: Message + PartialEq + std::fmt::Debug>(messages: &[M]) {
    let mut bytes = Vec::new();
    for message in messages {
        message.encode(&mut bytes);
    }

    let mut decoder = Decoder::default();
    let mut decoded = Vec::new();
    for byte in &bytes {
        decoder.push(std::slice::from_ref(byte));
        while let Some(message) = decoder.next_message::<M>().unwrap() {
            decoded.push(message);
        }
    }
    assert_eq!(&decoded, messages);

    // 一次性全部喂入时结果相同。
    let mut decoder = Decoder::default();
    decoder.push(&bytes);
    let mut decoded = Vec::new();
    while let Some(message) = decoder.next_message::<M>().unwrap() {
        decoded.push(message);
    }
    assert_eq!(&decoded, messages);
}

#[test]
fn messages_to_the_helper_round_trip() {
    round_trip(&to_helper());
}

#[test]
fn messages_from_the_helper_round_trip() {
    round_trip(&from_helper());
}

#[test]
fn bad_data_is_an_error_not_a_panic() {
    // 长度为 0 和超过上限的长度都必须报错。
    for head in [0u32, u32::MAX] {
        let mut decoder = Decoder::default();
        decoder.push(&head.to_le_bytes());
        assert!(decoder.next_message::<ToHelper>().is_err());
    }

    // 每条消息截掉末尾一个字节、多出一个字节或类型改错时都必须报错。
    for message in from_helper() {
        let mut bytes = Vec::new();
        message.encode(&mut bytes);
        let body = &bytes[4..];
        assert!(FromHelper::decode(&body[..body.len() - 1]).is_err());
        let mut longer = body.to_vec();
        longer.push(0);
        assert!(FromHelper::decode(&longer).is_err());
        let mut wrong = body.to_vec();
        wrong[0] = 200;
        assert!(FromHelper::decode(&wrong).is_err());
    }

    // 个数字段很大但后面没有数据时，不按个数分配内存。
    let mut body = vec![kind::LINES];
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&1u32.to_le_bytes());
    body.extend_from_slice(&0u64.to_le_bytes());
    body.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(FromHelper::decode(&body).is_err());
}
