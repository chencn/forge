//! 客户端协议测试，使用管道模拟服务器，并验证进程失去响应时的清理。

use std::io::{BufReader, PipeWriter, pipe};
use std::path::Path;
#[cfg(unix)]
use std::process::Command;
use std::sync::mpsc::Receiver;

use crate::json::Value;
#[cfg(unix)]
use crate::transport::{LOG_BYTES, Launch, Setup};
use crate::{PositionEncoding, Range, transport};

use super::*;

/// 等待单条消息或唤醒的测试时限（5 秒）。
///
/// 为线程调度及关闭握手留出时间，测试失败时也能结束等待。
const WAIT: Duration = Duration::from_secs(5);
/// 文档请求共用的测试 URI（`file:///work/a.rs`）。
///
/// 使用固定 URI，使消息与事件中的文档标识可以直接对照，无需访问磁盘。
const URI: &str = "file:///work/a.rs";
/// 初始化及目录查询共用的测试工作区（`file:///work`）。
///
/// 以协议对象保存，便于直接比较两种消息中的目录字段。
const FOLDER: &str = r#"{"uri":"file:///work","name":"work"}"#;

/// 通过一对管道收发协议消息的测试服务器。
struct Fake {
    /// 向客户端标准输出读取端写入的管道。
    output: PipeWriter,
    /// 从客户端收到的消息。经线程转发，以便测试为等待设置时限。
    messages: Receiver<String>,
}

impl Fake {
    /// 连接读写线程和测试服务器，收到并检查客户端的初始化请求。
    fn start() -> (Client, Self, Receiver<()>) {
        Self::start_at(Path::new("/work"))
    }

    /// 同 [`Fake::start`]，服务器根目录为 `root`：文件监视以它为相对模式的起点。
    fn start_at(root: &Path) -> (Client, Self, Receiver<()>) {
        let root = root.to_path_buf();
        let (wake, wakes) = mpsc::channel();
        let (client, input) = Client::channel(
            move || {
                let _ = wake.send(());
            },
            INITIALIZE_TIMEOUT,
        );
        let (server_in, client_out) = pipe().unwrap();
        let (client_in, server_out) = pipe().unwrap();
        let send = client.send.clone();
        let shared = Arc::clone(&client.shared);
        std::thread::spawn(move || {
            let files = files::FileWatch::new(
                root,
                "file:///work",
                None,
                send.clone(),
                Arc::clone(&shared),
            );
            let result = reader::run(client_in, &send, &shared, files, FOLDER);
            let _ = send.send(Input::Closed(result));
        });
        let shared = Arc::clone(&client.shared);
        std::thread::spawn(move || {
            let result = writer::run(
                client_out,
                &writer::initialize("file:///work", FOLDER, None, Some(1)),
                &input,
                &shared,
            );
            shared.finish(result.err().map(|err| err.to_string()));
        });
        let (messages, received) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(server_in);
            let mut body = Vec::new();
            while matches!(
                transport::read(&mut reader, &mut body).unwrap(),
                transport::Frame::Message
            ) {
                let message = std::str::from_utf8(&body).unwrap().to_owned();
                if messages.send(message).is_err() {
                    break;
                }
            }
        });
        let fake = Self {
            output: server_out,
            messages: received,
        };
        let initialize = fake.receive("initialize");
        let params = params(&initialize);
        assert_eq!(
            params.field("workspaceFolders").unwrap().0,
            format!("[{FOLDER}]")
        );
        assert_eq!(
            params
                .field("capabilities")
                .unwrap()
                .field("general")
                .unwrap()
                .field("positionEncodings")
                .unwrap()
                .0,
            r#"["utf-32","utf-16"]"#
        );
        let text = params
            .field("capabilities")
            .unwrap()
            .field("textDocument")
            .unwrap();
        let tags = text
            .field("publishDiagnostics")
            .and_then(|v| v.field("tagSupport"))
            .and_then(|v| v.field("valueSet"))
            .unwrap();
        assert_eq!(tags.0, "[1,2]");
        let actions = text.field("codeAction").unwrap();
        for flag in ["isPreferredSupport", "disabledSupport"] {
            assert!(actions.field(flag).is_some_and(Value::is_true), "{flag}");
        }
        assert!(actions.field("codeActionLiteralSupport").is_some());
        (client, fake, wakes)
    }

    /// 向客户端发送带帧头的 JSON 消息。
    fn send(&mut self, body: &str) {
        transport::write(&mut self.output, body).unwrap();
    }

    /// 用指定的能力应答初始化请求，并等候客户端的就绪通知。
    fn initialize(&mut self, capabilities: &str) {
        self.send(&format!(
            r#"{{"jsonrpc":"2.0","id":0,"result":{{"capabilities":{capabilities}}}}}"#
        ));
        self.receive("initialized");
    }

    /// 返回下一条客户端消息，核对其方法名为 `method`。
    fn receive(&self, method: &str) -> String {
        let message = self.messages.recv_timeout(WAIT).unwrap();
        let value = Value::parse(&message).unwrap();
        assert_eq!(
            value.field("method").and_then(Value::string).as_deref(),
            Some(method)
        );
        message
    }

    /// 返回下一条客户端响应，核对标识的 JSON 原文为 `id`。
    fn response(&self, id: &str) -> String {
        let message = self.messages.recv_timeout(WAIT).unwrap();
        assert_eq!(Value::parse(&message).unwrap().field("id").unwrap().0, id);
        message
    }
}

/// 等待一次唤醒，然后取走已排队的客户端事件。
fn events(client: &Client, wakes: &Receiver<()>) -> Vec<Event> {
    wakes.recv_timeout(WAIT).unwrap();
    client.drain()
}

/// 提取测试消息中的参数对象。
fn params(message: &str) -> Value<'_> {
    Value::parse(message).unwrap().field("params").unwrap()
}

#[test]
fn reader_validates_the_whole_frame_and_keeps_first_rpc_fields() {
    let (client, _input) = Client::channel(|| {}, INITIALIZE_TIMEOUT);
    let mut frames = Vec::new();
    let valid = r#"{
        "params":{"type":3,"message":"ready","method":"ignored"},
        "m\u0065thod":"window/logMessage","method":"ignored",
        "jsonrpc":"2.0","jsonrpc":"1.0"
    }"#;
    transport::write(&mut frames, valid).unwrap();
    let invalid = r#"{
        "jsonrpc":"2.0","method":"window/logMessage","params":{"type":3,"message":"invalid"},
        "extra":[1,]
    }"#;
    transport::write(&mut frames, invalid).unwrap();
    let files = files::FileWatch::new(
        "/work".into(),
        "file:///work",
        None,
        client.send.clone(),
        Arc::clone(&client.shared),
    );
    reader::run(
        frames.as_slice(),
        &client.send,
        &client.shared,
        files,
        FOLDER,
    )
    .unwrap();
    assert!(
        matches!(&client.drain()[..], [Event::Log(log), Event::Log(skipped)]
        if log.message == "ready" && skipped.kind == 2 && !skipped.show)
    );
}

/// 验证初始化、双向请求、取消、超时和正常关闭的消息次序与内容。
#[test]
fn pipe_rpc_lifecycle_requests_timeout_and_cancel() {
    let (mut client, mut server, wakes) = Fake::start();
    server.initialize(r#"{"positionEncoding":"utf-32","hoverProvider":true,"definitionProvider":true,"referencesProvider":true,"completionProvider":{"resolveProvider":true,"triggerCharacters":["."]}}"#);
    assert!(matches!(&events(&client, &wakes)[..], [Event::Ready(caps)]
        if caps.encoding == PositionEncoding::Utf32
            && caps.completion.as_ref().unwrap().trigger_characters == ["."]));

    for (id, method, parameters, field, expected) in [
        (
            r#""config\u002d1""#,
            "workspace/configuration",
            r#"{"items":[{},{}]}"#,
            "result",
            "[null,null]",
        ),
        (
            "5",
            "window/workDoneProgress/create",
            r#"{"token":1}"#,
            "result",
            "null",
        ),
        (
            "6",
            "client/registerCapability",
            r#"{"registrations":[]}"#,
            "result",
            "null",
        ),
        (
            "7",
            "workspace/workspaceFolders",
            "null",
            "result",
            r#"[{"uri":"file:///work","name":"work"}]"#,
        ),
        (
            "8",
            "unknown",
            "null",
            "error",
            r#"{"code":-32601,"message":"Method not found"}"#,
        ),
    ] {
        server.send(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{parameters}}}"#
        ));
        assert_eq!(
            Value::parse(&server.response(id))
                .unwrap()
                .field(field)
                .unwrap()
                .0,
            expected
        );
    }

    let pos = Position {
        line: 1,
        character: 2,
    };
    let request = |client: &mut Client, request, timeout| {
        client.request(URI.into(), 37, request, timeout).unwrap()
    };
    let hover = request(&mut client, Request::Hover(pos), WAIT);
    server.receive("textDocument/hover");
    let definition = request(&mut client, Request::Definition(pos), WAIT);
    server.receive("textDocument/definition");
    let refs = request(
        &mut client,
        Request::References {
            position: pos,
            include_declaration: true,
        },
        WAIT,
    );
    assert!(
        params(&server.receive("textDocument/references"))
            .field("context")
            .unwrap()
            .field("includeDeclaration")
            .unwrap()
            .is_true()
    );

    server.send(&format!(r#"{{"jsonrpc":"2.0","id":{definition},"result":[{{"targetUri":"{URI}","targetRange":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":5}}}},"targetSelectionRange":{{"start":{{"line":0,"character":1}},"end":{{"line":0,"character":2}}}}}}]}}"#));
    assert!(
        matches!(&events(&client, &wakes)[..], [Event::Response { id, uri, revision: 37, result: Ok(Response::Definition(locations)) }]
        if *id == definition && uri == URI && locations[0].selection.start.character == 1)
    );

    server.send(&format!(r#"{{"jsonrpc":"2.0","id":{hover},"result":{{"contents":[{{"language":"rust","value":"fn x()"}},"**文档**"]}}}}"#));
    assert!(
        matches!(&events(&client, &wakes)[..], [Event::Response { id, result: Ok(Response::Hover(Some(contents))), .. }]
        if *id == hover && contents.contents.len() == 2)
    );

    client.cancel(refs);
    assert_eq!(
        params(&server.receive("$/cancelRequest"))
            .field("id")
            .unwrap()
            .number(),
        Some(refs)
    );
    server.send(&format!(r#"{{"jsonrpc":"2.0","id":{refs},"result":[]}}"#));

    let completion = request(
        &mut client,
        Request::Completion {
            position: pos,
            trigger: CompletionTrigger::Character(".".into()),
        },
        WAIT,
    );
    let message = server.receive("textDocument/completion");
    assert_eq!(
        params(&message)
            .field("context")
            .unwrap()
            .field("triggerKind")
            .unwrap()
            .number(),
        Some(2)
    );
    server.send(&format!(r#"{{"jsonrpc":"2.0","id":{completion},"result":{{"isIncomplete":true,"items":[{{"label":"名称","data":{{"opaque":[0,1]}}}}]}}}}"#));
    let mut batch = events(&client, &wakes);
    assert_eq!(batch.len(), 1);
    let Event::Response {
        result: Ok(Response::Completion(Some(mut completion))),
        ..
    } = batch.pop().unwrap()
    else {
        panic!("expected completion");
    };
    assert!(completion.incomplete);
    let resolve = request(
        &mut client,
        Request::Resolve(Box::new(completion.items.pop().unwrap())),
        WAIT,
    );
    let message = server.receive("completionItem/resolve");
    assert_eq!(
        params(&message).field("data").unwrap().0,
        r#"{"opaque":[0,1]}"#
    );
    server.send(&format!(
        r#"{{"jsonrpc":"2.0","id":{resolve},"result":{{"label":"名称","detail":"详情"}}}}"#
    ));
    assert!(
        matches!(&events(&client, &wakes)[..], [Event::Response { result: Ok(Response::Resolved(item)), .. }]
        if item.detail.as_deref() == Some("详情"))
    );

    let timeout = request(&mut client, Request::Hover(pos), WAIT);
    server.receive("textDocument/hover");
    client.shared.expire(&client.send, Instant::now() + WAIT);
    assert_eq!(
        params(&server.receive("$/cancelRequest"))
            .field("id")
            .unwrap()
            .number(),
        Some(timeout)
    );
    assert!(
        matches!(&events(&client, &wakes)[..], [Event::Response { id, result: Err(RequestError::Timeout), .. }] if *id == timeout)
    );
    client.shutdown();
    server.receive("shutdown");
    server.send(r#"{"jsonrpc":"2.0","id":1,"result":null}"#);
    server.receive("exit");
    drop(server);
    assert!(matches!(
        &events(&client, &wakes)[..],
        [Event::Stopped { error: None }]
    ));
}

/// 验证文档通知的内容，以及全文同步合并同一文档的连续变更。
#[test]
fn document_notifications_and_debounced_full_sync() {
    let (client, mut server, wakes) = Fake::start();
    server.initialize(
        r#"{"textDocumentSync":{"openClose":true,"change":1,"save":{"includeText":true}}}"#,
    );
    assert!(
        matches!(&events(&client, &wakes)[..], [Event::Ready(caps)] if caps.encoding == PositionEncoding::Utf16)
    );
    let first = "文🙂\r\n";
    client.did_open(URI.into(), "rust".into(), 1, Rope::from_str(first));
    let open = server.receive("textDocument/didOpen");
    let doc = params(&open).field("textDocument").unwrap();
    assert_eq!(doc.field("text").unwrap().text().as_deref(), Some(first));
    assert_eq!(
        doc.field("languageId").unwrap().text().as_deref(),
        Some("rust")
    );
    client.did_change(
        URI.into(),
        2,
        DocumentChanges::Full(Rope::from_str("obsolete")),
    );
    client.did_change(URI.into(), 3, DocumentChanges::Full(Rope::from_str(first)));
    let change = server.receive("textDocument/didChange");
    let params = self::params(&change);
    assert_eq!(
        params
            .field("textDocument")
            .unwrap()
            .field("version")
            .unwrap()
            .number(),
        Some(3)
    );
    let change = params
        .field("contentChanges")
        .unwrap()
        .array()
        .unwrap()
        .next()
        .unwrap();
    assert_eq!(change.field("text").unwrap().text().as_deref(), Some(first));
    assert!(change.field("range").is_none());
    client.did_save(URI.into(), Some(Rope::from_str(first)));
    let save = server.receive("textDocument/didSave");
    assert_eq!(
        self::params(&save).field("text").unwrap().text().as_deref(),
        Some(first)
    );
    client.did_close(URI.into());
    server.receive("textDocument/didClose");
}

/// 重放线上增量改动并核对文本，随后检查全文重载通知。
#[test]
fn incremental_notifications_keep_change_order_and_allow_a_full_reload() {
    let (client, mut server, wakes) = Fake::start();
    server.initialize(r#"{"textDocumentSync":2}"#);
    events(&client, &wakes);
    let encoding = PositionEncoding::Utf16;
    let mut shadow = Rope::from_str("文🙂a\r\n末");
    let a = Position {
        line: 0,
        character: 1,
    };
    let b = Position {
        line: 0,
        character: 3,
    };
    let c = Position {
        line: 0,
        character: 4,
    };
    client.did_change(
        URI.into(),
        8,
        DocumentChanges::Incremental(vec![
            Change {
                range: Range { start: a, end: b },
                text: "先".into(),
            },
            Change {
                range: Range { start: b, end: b },
                text: "后".into(),
            },
            Change {
                range: Range { start: c, end: c },
                text: "🙂".into(),
            },
        ]),
    );
    let message = server.receive("textDocument/didChange");
    let changes = params(&message)
        .field("contentChanges")
        .unwrap()
        .array()
        .unwrap();
    let position = |value: Value<'_>| Position {
        line: value.field("line").unwrap().number().unwrap(),
        character: value.field("character").unwrap().number().unwrap(),
    };
    for change in changes {
        let range = change.field("range").unwrap();
        let range = encoding
            .char_range(
                &shadow,
                Range {
                    start: position(range.field("start").unwrap()),
                    end: position(range.field("end").unwrap()),
                },
            )
            .unwrap();
        shadow.remove(range.clone());
        shadow.insert(
            range.start,
            &change.field("text").unwrap().string().unwrap(),
        );
    }
    assert_eq!(shadow, "文先a后🙂\r\n末");
    client.did_change(
        URI.into(),
        9,
        DocumentChanges::Full(Rope::from_str("reload")),
    );
    let message = server.receive("textDocument/didChange");
    let item = params(&message)
        .field("contentChanges")
        .unwrap()
        .array()
        .unwrap()
        .next()
        .unwrap();
    assert!(item.field("range").is_none());
    assert_eq!(
        item.field("text").unwrap().text().as_deref(),
        Some("reload")
    );
}

/// 验证标准输入写满后仍能按时终止服务器，并保留有界的标准错误末尾。
#[cfg(unix)]
#[test]
fn a_stalled_process_is_killed_even_when_stdin_is_blocked() {
    let root = std::env::current_dir().unwrap();
    let (wake, wakes) = mpsc::channel();
    let client = Client::start(
        Setup::local(root, None).unwrap(),
        || {
            let mut command = Command::new("/bin/sh");
            command.args([
                "-c",
                r#"
            IFS=' ' read -r header length
            IFS= read -r blank
            /bin/dd bs=1 count="${length%?}" of=/dev/null 2>/dev/null
            result='{"jsonrpc":"2.0","id":0,"result":{"capabilities":{"textDocumentSync":2}}}'
            printf 'Content-Length: %s\r\n\r\n%s' "${#result}" "$result"
            /usr/bin/head -c 70000 /dev/zero >&2
            printf 'tail' >&2
            /bin/sleep 30
        "#,
            ]);
            Ok(Launch::Command(command))
        },
        move || {
            let _ = wake.send(());
        },
    )
    .unwrap();
    assert!(matches!(&events(&client, &wakes)[..], [Event::Ready(_)]));
    client.did_open(
        URI.into(),
        "rust".into(),
        1,
        Rope::from_str(&"x".repeat(2 << 20)),
    );
    client.shutdown();
    assert!(
        matches!(&events(&client, &wakes)[..], [Event::Stopped { error: Some(error) }] if error.contains("timed out"))
    );
    let stderr = client.stderr();
    assert_eq!(stderr.len(), LOG_BYTES);
    assert!(stderr.ends_with("tail"));
}

/// 类型层次结构两步查询：先准备项并保留 `data`，再查询父级类型并解码为跳转位置。
#[test]
fn type_hierarchy_supertypes_round_trip() {
    use crate::{InteractiveRequest, InteractiveResponse, NavigationKind};

    let (mut client, mut server, wakes) = Fake::start();
    server.initialize(r#"{"typeHierarchyProvider":true}"#);
    let caps = match events(&client, &wakes).pop().unwrap() {
        Event::Ready(caps) => caps,
        other => panic!("unexpected event: {other:?}"),
    };
    assert!(NavigationKind::Supertypes.supported(&caps));

    let pos = Position {
        line: 3,
        character: 6,
    };
    let prepare_id = client
        .request(
            URI.into(),
            1,
            Request::Interactive(InteractiveRequest::PrepareTypeHierarchy(pos)),
            Duration::from_secs(2),
        )
        .unwrap();
    let prepare_req = server.receive("textDocument/prepareTypeHierarchy");
    assert_eq!(
        Value::parse(&prepare_req)
            .unwrap()
            .field("id")
            .unwrap()
            .number::<i32>(),
        Some(prepare_id)
    );
    let raw_item = r#"{"name":"DiskStorage","kind":23,"uri":"file:///work/a.rs","range":{"start":{"line":3,"character":0},"end":{"line":5,"character":1}},"selectionRange":{"start":{"line":3,"character":6},"end":{"line":3,"character":17}},"data":{"token":42}}"#;
    server.send(&format!(
        r#"{{"jsonrpc":"2.0","id":{prepare_id},"result":[{raw_item}]}}"#
    ));
    let items = match events(&client, &wakes).pop().unwrap() {
        Event::Response {
            id,
            result: Ok(Response::Interactive(InteractiveResponse::TypeHierarchyItems(items))),
            ..
        } => {
            assert_eq!(id, prepare_id);
            items
        }
        other => panic!("unexpected event: {other:?}"),
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].name, "DiskStorage");

    let super_id = client
        .request(
            URI.into(),
            1,
            Request::Interactive(InteractiveRequest::TypeHierarchySupertypes(
                items.into_iter().next().unwrap(),
            )),
            Duration::from_secs(2),
        )
        .unwrap();
    let super_req = server.receive("typeHierarchy/supertypes");
    assert_eq!(
        params(&super_req)
            .field("item")
            .unwrap()
            .field("data")
            .unwrap()
            .field("token")
            .unwrap()
            .number::<u32>(),
        Some(42)
    );
    server.send(&format!(
        r#"{{"jsonrpc":"2.0","id":{super_id},"result":[{{"name":"Storage","kind":11,"uri":"file:///work/base.rs","range":{{"start":{{"line":0,"character":0}},"end":{{"line":4,"character":1}}}},"selectionRange":{{"start":{{"line":0,"character":10}},"end":{{"line":0,"character":17}}}}}}]}}"#
    ));
    match events(&client, &wakes).pop().unwrap() {
        Event::Response {
            id,
            result: Ok(Response::Interactive(InteractiveResponse::Locations(locations))),
            ..
        } => {
            assert_eq!(id, super_id);
            assert_eq!(locations.len(), 1);
            assert_eq!(locations[0].uri, "file:///work/base.rs");
            assert_eq!(locations[0].selection.start.line, 0);
            assert_eq!(locations[0].selection.start.character, 10);
            assert_eq!(locations[0].selection.end.character, 17);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}
