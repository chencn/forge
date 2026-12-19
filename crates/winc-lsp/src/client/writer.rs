//! 发送协议消息并管理进程。阻塞读取标准错误并按需等待时限，使阻塞写入不会妨碍关闭进程。

mod interactive;

use std::fmt::Write as _;
use std::io::{BufWriter, Read, Write};
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError};

use crate::transport::{self, Control, Exit, Launch, Process, Setup, Spawned};
use crate::{SyncKind, json};

use super::*;

/// 全文同步合并相邻改动的等待时间（120 毫秒）。
///
/// 每收到同一文档的新版本即替换待发送的快照并重新计时。按键间隔短于 120 毫秒时，
/// 即每分钟 500 次以上的连续输入，只序列化一次全文，服务器在输入停顿 120 毫秒后收到新内容。
/// 查询、保存、关闭文档和应答工作区编辑之前，先发送待同步的全文。
const DEBOUNCE: Duration = Duration::from_millis(120);
/// 写入线程正常结束后检查进程退出的间隔（20 毫秒）。
///
/// 仅在已发送退出通知、等待子进程回收的关闭阶段使用，空闲期间不会触发。
/// 发现退出的延迟至多 20 毫秒，短于关闭时限 `SHUTDOWN_TIMEOUT`。
const EXIT_POLL: Duration = Duration::from_millis(20);
/// 进程结束前后等待读写线程排空管道的最长时间（200 毫秒）。
///
/// 进程结束后管道中剩余的数据不超过管道缓冲区的容量，读完只需从内存复制，耗时远小于此值。
/// 时限只在其他进程仍持有管道时到达，此时放弃等待，不再阻塞关闭。
const DRAIN_WAIT: Duration = Duration::from_millis(200);

/// 启动服务器及读取、标准错误和监控线程，然后在当前线程写入消息并等待后台回收进程。
///
/// # Errors
///
/// 准备或启动进程、创建线程、传输消息或关闭连接失败时返回错误。
pub(super) fn process(
    setup: Setup,
    launch: impl FnOnce() -> io::Result<Launch>,
    send: Sender<Input>,
    recv: &Receiver<Input>,
    shared: &Arc<Shared>,
) -> io::Result<()> {
    let Setup {
        root,
        uri,
        options,
        settings: _,
        watch: watching,
        process_id,
        initialize_timeout: _,
    } = setup;
    let folder = folder(&root, &uri);
    let initialize = initialize(&uri, &folder, options.as_deref(), watching, process_id);
    if lock(&shared.state).stopping {
        return Ok(());
    }
    let launch = launch()?;
    if lock(&shared.state).stopping {
        return Ok(());
    }
    let Spawned {
        stdin,
        stdout,
        stderr,
        control: process,
    } = match launch {
        Launch::Command(mut command) => {
            let process = Process::spawn(command.current_dir(&root)).inspect_err(|_| {
                lock(&shared.state).failure = Some(Failure::Launch);
            })?;
            local(process).inspect_err(|_| {
                lock(&shared.state).failure = Some(Failure::Transport);
            })?
        }
        Launch::Spawned(spawned) => spawned,
    };
    {
        let mut state = lock(&shared.state);
        state.pid = process.id();
        state.failure = Some(Failure::Transport);
    }

    let read_shared = Arc::clone(shared);
    let read_send = send.clone();
    let reader = std::thread::Builder::new()
        .name("winc-lsp-reader".into())
        .spawn(move || {
            let watch = watching.then_some(root.as_path());
            let result = reader::run(stdout, &read_send, &read_shared, watch, &folder);
            let _ = read_send.send(Input::Closed(result));
        })?;
    let stderr_shared = Arc::clone(shared);
    let stderr_reader = std::thread::Builder::new()
        .name("winc-lsp-stderr".into())
        .spawn(move || read_stderr(stderr, &stderr_shared))?;
    let watch_shared = Arc::clone(shared);
    let watcher = std::thread::Builder::new()
        .name("winc-lsp-watch".into())
        .spawn(move || watch(process, &send, &watch_shared))?;

    let result = run(BufWriter::new(stdin), &initialize, recv, shared);
    lock(&shared.state).writer_done = Some(result.is_ok());
    shared.notify.notify_all();
    let watched = watcher
        .join()
        .map_err(|_| io::Error::other("Language server watcher failed"))?;
    if watched
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::TimedOut)
    {
        lock(&shared.state).failure = Some(Failure::Timeout);
    }
    if wait_stderr_closed(shared) {
        let _ = stderr_reader.join();
    }
    if reader.is_finished() {
        let _ = reader.join();
    }
    match (watched, result) {
        (Err(watch), Err(write)) if watch.to_string() != write.to_string() => {
            Err(io::Error::new(watch.kind(), format!("{watch}\n{write}")))
        }
        (watch, write) => watch.and(write),
    }
}

/// 取出本机子进程的三个管道，与进程一起作为已启动的服务器。
///
/// # Errors
///
/// 进程缺少某个管道时返回错误。
fn local(mut process: Process) -> io::Result<Spawned> {
    let missing = |name: &str| io::Error::other(format!("Missing server {name}"));
    let stdin = process.0.stdin.take().ok_or_else(|| missing("stdin"))?;
    let stdout = process.0.stdout.take().ok_or_else(|| missing("stdout"))?;
    let stderr = process.0.stderr.take().ok_or_else(|| missing("stderr"))?;
    Ok(Spawned {
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        stderr: Box::new(stderr),
        control: Box::new(process),
    })
}

/// 阻塞读取服务器的标准错误，保留末尾不超过上限的字节，到达文件末尾后通知监控线程。
fn read_stderr(mut stderr: impl Read, shared: &Shared) {
    /// 每次读取标准错误的缓冲区大小（8 KiB）。
    ///
    /// 取标准库 `BufReader` 目前的默认容量。标准错误只用于保留日志，不需要更大的单次读取。
    const CHUNK: usize = 8 << 10;
    let mut buffer = [0; CHUNK];
    loop {
        match stderr.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                let mut log = lock(&shared.log);
                let excess = (log.len() + n).saturating_sub(LOG_BYTES);
                log.drain(..excess);
                log.extend(&buffer[..n]);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    lock(&shared.state).stderr_closed = true;
    shared.notify.notify_all();
}

/// 监控普通请求、握手时限以及进程退出状态，空闲时阻塞等待条件变量。
///
/// 写入线程结束、标准错误关闭、请求入队或发起关闭时通过条件变量唤醒。
/// 握手到期或写入失败时终止并回收进程。
fn watch(mut process: Box<dyn Control>, send: &Sender<Input>, shared: &Shared) -> io::Result<()> {
    let mut checked_stderr = false;
    loop {
        #[cfg(test)]
        shared.watch_wakeups.fetch_add(1, Ordering::Relaxed);

        let now = Instant::now();
        shared.expire(send, now);

        let (deadline, writer_done, check_stderr) = {
            let state = lock(&shared.state);
            let check_stderr = state.stderr_closed && !checked_stderr;
            (state.deadline, state.writer_done, check_stderr)
        };

        if deadline.is_some_and(|until| until <= now) {
            process.kill();
            let _ = process.wait();
            return stop_watcher(
                send,
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Language server lifecycle timed out",
                ),
            );
        }

        if check_stderr || writer_done.is_some() {
            if check_stderr {
                checked_stderr = true;
            }
            match process.try_wait() {
                Ok(Some(status)) => {
                    // 服务器留下的进程可能仍持有输出管道，使读取线程等不到文件结束。
                    process.kill();
                    return finish_exited(status, writer_done, send, shared);
                }
                Ok(None) if writer_done == Some(false) => {
                    // 输出管道可先于退出状态到达，短暂等待以保留进程的实际退出码。
                    std::thread::sleep(EXIT_POLL);
                    if let Ok(Some(status)) = process.try_wait() {
                        process.kill();
                        return finish_exited(status, writer_done, send, shared);
                    }
                    process.kill();
                    let _ = process.wait();
                    return Ok(());
                }
                Ok(None) => {}
                Err(error) => return stop_watcher(send, error),
            }
        }

        let mut state = lock(&shared.state);
        if (state.stderr_closed && !checked_stderr)
            || (state.writer_done.is_some() && writer_done.is_none())
        {
            continue;
        }
        let now = Instant::now();
        let next_pending = state.pending.values().map(|p| p.deadline).min();
        let next_deadline = match (state.deadline, next_pending) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if next_deadline.is_some_and(|until| until <= now) {
            continue;
        }
        let wait = if state.writer_done == Some(true) {
            let until = *state.deadline.get_or_insert_with(|| now + SHUTDOWN_TIMEOUT);
            Some(EXIT_POLL.min(until.saturating_duration_since(now)))
        } else {
            next_deadline.map(|until| until.saturating_duration_since(now))
        };
        let _state = match wait {
            Some(duration) => wait_timeout(&shared.notify, state, duration),
            None => {
                #[cfg(test)]
                shared.watch_idle.store(true, Ordering::Release);
                let guard = wait_condvar(&shared.notify, state);
                #[cfg(test)]
                shared.watch_idle.store(false, Ordering::Release);
                guard
            }
        };
    }
}

/// 在子进程已退出时等待写入线程处理剩余消息，再按退出状态返回结果。
fn finish_exited(
    status: Exit,
    writer_done: Option<bool>,
    send: &Sender<Input>,
    shared: &Shared,
) -> io::Result<()> {
    if writer_done.is_none() {
        // 标准输出中可能还有已写完的消息，先由读取和写入线程处理。
        let until = Instant::now() + DRAIN_WAIT;
        let mut state = lock(&shared.state);
        while state.writer_done.is_none() {
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            state = wait_timeout(&shared.notify, state, remaining);
        }
        let still_running = state.writer_done.is_none();
        drop(state);
        if still_running {
            let _ = send.send(Input::Closed(Ok(())));
        }
    }
    let mut state = lock(&shared.state);
    state.code = status.code;
    if matches!(state.failure, Some(Failure::Transport)) {
        state.failure = Some(Failure::Exited)
    }
    drop(state);
    if status.success {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Language server exited with {}",
            status.text
        )))
    }
}

/// 进程结束后短暂等待标准错误线程读完管道中剩余的字节。
fn wait_stderr_closed(shared: &Shared) -> bool {
    let until = Instant::now() + DRAIN_WAIT;
    let mut state = lock(&shared.state);
    while !state.stderr_closed {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        state = wait_timeout(&shared.notify, state, remaining);
    }
    true
}

/// 把监控线程的错误传给写入线程，并保留原错误供线程结束时返回。
fn stop_watcher(send: &Sender<Input>, error: io::Error) -> io::Result<()> {
    let _ = send.send(Input::Closed(Err(io::Error::new(
        error.kind(),
        error.to_string(),
    ))));
    Err(error)
}

/// 等待合并相邻改动的一次全文同步。
struct FullChange {
    /// 全文快照对应的协议文档版本。
    version: i32,
    /// 当前待发送的全文快照。
    text: Rope,
    /// 没有后续改动时发送快照的时刻。
    deadline: Instant,
}

/// 执行初始化和关闭握手，处理操作通道中的消息，并按时发送已合并的全文改动。
///
/// # Errors
///
/// 握手失败、服务器提前关闭标准输出或传输错误时返回错误。
pub(super) fn run(
    mut output: impl Write,
    initialize: &str,
    recv: &Receiver<Input>,
    shared: &Shared,
) -> io::Result<()> {
    transport::write(&mut output, initialize)?;
    let mut caps: Option<Capabilities> = None;
    let mut full = HashMap::<String, FullChange>::new();
    let mut stopping = false;
    let mut exit_sent = false;
    let mut out = String::new();
    loop {
        let now = Instant::now();
        for (uri, change) in full.extract_if(|_, change| change.deadline <= now) {
            write_full(&mut output, &mut out, &uri, change)?;
        }
        let input = if let Some(deadline) = full.values().map(|c| c.deadline).min() {
            match recv.recv_timeout(deadline.saturating_duration_since(now)) {
                Ok(input) => input,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        } else {
            match recv.recv() {
                Ok(input) => input,
                Err(_) => return Ok(()),
            }
        };

        out.clear();
        match input {
            Input::Closed(result) => {
                if let Err(error) = result {
                    if matches!(
                        error.kind(),
                        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                    ) {
                        lock(&shared.state).failure = Some(Failure::Protocol);
                    }
                    return Err(error);
                }
                return if exit_sent {
                    Ok(())
                } else {
                    lock(&shared.state).failure = Some(Failure::Exited);
                    Err(io::Error::other("Language server closed its output"))
                };
            }
            Input::Initialized(result) if caps.is_none() => {
                let ready = result.map_err(|(kind, message)| {
                    lock(&shared.state).failure = Some(kind);
                    io::Error::other(message)
                })?;
                transport::write(
                    &mut output,
                    r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
                )?;
                let cleared = {
                    let mut state = lock(&shared.state);
                    state.resolve = ready
                        .completion
                        .as_ref()
                        .is_some_and(|options| options.resolve);
                    if !state.stopping {
                        state.deadline.take().is_some()
                    } else {
                        false
                    }
                };
                if cleared {
                    shared.notify.notify_one();
                }
                if stopping {
                    out.push_str(r#"{"jsonrpc":"2.0","id":1,"method":"shutdown"}"#);
                } else {
                    // 有些服务器只在收到设置变化的通知后才查询设置，因此写了设置时随即通知一次。
                    if lock(&shared.settings).is_some() {
                        configuration(&mut out, shared);
                    }
                    shared.push(Event::Ready(ready.clone()));
                }
                caps = Some(ready);
            }
            Input::Shutdown if !stopping => {
                stopping = true;
                full.clear();
                if caps.is_some() {
                    out.push_str(r#"{"jsonrpc":"2.0","id":1,"method":"shutdown"}"#);
                }
            }
            Input::ShutdownReply(result) if stopping && caps.is_some() && !exit_sent => {
                result.map_err(|(kind, message)| {
                    lock(&shared.state).failure = Some(kind);
                    io::Error::other(message)
                })?;
                out.push_str(r#"{"jsonrpc":"2.0","method":"exit"}"#);
                exit_sent = true;
            }
            Input::Reply(reply) if !exit_sent => out = reply,
            Input::Watched(message) if !stopping && caps.is_some() => out = message,
            Input::Configure if !stopping && caps.is_some() => configuration(&mut out, shared),
            Input::EditReply(id, result) if !exit_sent => {
                // 服务器收到应答后即认为文档已含该编辑。编辑可能涉及多个文档，
                // 因此先发出全部待同步的全文。
                for (uri, change) in full.drain() {
                    write_full(&mut output, &mut out, &uri, change)?;
                }
                out.clear();
                interactive::edit_reply(&mut out, id, result);
            }
            Input::Cancel(id) if !stopping => {
                let _ = write!(
                    out,
                    r#"{{"jsonrpc":"2.0","method":"$/cancelRequest","params":{{"id":{id}}}}}"#
                );
            }
            Input::Request { id, request } if !stopping => {
                let supported = caps.as_ref().is_some_and(|caps| supports(caps, &request));
                let mut state = lock(&shared.state);
                if supported {
                    let Some(pending) = state.pending.get_mut(&id) else {
                        continue;
                    };
                    pending.sent = true;
                    let uri = pending.uri.clone();
                    drop(state);
                    if let Some(change) = full.remove(&uri) {
                        write_full(&mut output, &mut out, &uri, change)?;
                        out.clear();
                    }
                    encode_request(&mut out, id, &uri, request);
                } else if let Some(pending) = state.pending.remove(&id) {
                    let empty = state.pending.is_empty();
                    drop(state);
                    if empty {
                        shared.notify.notify_one();
                    }
                    shared.push(pending.response(id, Err(RequestError::Unsupported)));
                }
            }
            input if !stopping => {
                if let Some(caps) = &caps {
                    sync(input, caps, &mut full, &mut output, &mut out)?;
                }
            }
            _ => {}
        }
        if !out.is_empty() {
            transport::write(&mut output, &out)?;
        }
    }
}

/// 写出设置已变化的通知，带上当前的设置；没有设置时为 `null`，服务器随后重新查询。
fn configuration(out: &mut String, shared: &Shared) {
    let settings = lock(&shared.settings);
    let _ = write!(
        out,
        r#"{{"jsonrpc":"2.0","method":"workspace/didChangeConfiguration","params":{{"settings":{}}}}}"#,
        settings.as_deref().unwrap_or("null")
    );
}

/// 判断协商结果是否允许发送该请求。补全详情还需要候选的原始字段。
fn supports(caps: &Capabilities, request: &Request) -> bool {
    match request {
        Request::Interactive(request) => request.supported(&caps.interactive),
        Request::Hover(_) => caps.hover,
        Request::Definition(_) => caps.definition,
        Request::Navigate(kind, _) => kind.method().is_some() && kind.supported(caps),
        Request::References { .. } => caps.references,
        Request::Completion { .. } => caps.completion.is_some(),
        Request::Resolve(item) => {
            item.original.is_some()
                && caps
                    .completion
                    .as_ref()
                    .is_some_and(|options| options.resolve)
        }
    }
}

/// 按协商的方式处理文档通知。输出缓冲区保留本次要发送的消息。
///
/// 保存或关闭文档之前，直接写出该文档待发送的全文，保持服务器接收的版本顺序。
fn sync(
    input: Input,
    caps: &Capabilities,
    full: &mut HashMap<String, FullChange>,
    output: &mut impl Write,
    out: &mut String,
) -> io::Result<()> {
    match input {
        Input::Open {
            uri,
            language,
            version,
            text,
        } if caps.sync.open_close => {
            out.push_str(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"#);
            json::string(out, &uri);
            out.push_str(r#","languageId":"#);
            json::string(out, &language);
            let _ = write!(out, r#","version":{version},"text":"#);
            rope(out, &text);
            out.push_str("}}}");
        }
        Input::Change {
            uri,
            version,
            changes,
        } => match (caps.sync.change, changes) {
            (SyncKind::Full, DocumentChanges::Full(text)) => {
                full.insert(
                    uri,
                    FullChange {
                        version,
                        text,
                        deadline: Instant::now() + DEBOUNCE,
                    },
                );
            }
            (SyncKind::Incremental, DocumentChanges::Full(text)) => {
                change_start(out, &uri, version);
                out.push_str(r#"{"text":"#);
                rope(out, &text);
                out.push_str("}]}}");
            }
            (SyncKind::Incremental, DocumentChanges::Incremental(changes))
                if !changes.is_empty() =>
            {
                change_start(out, &uri, version);
                for (index, change) in changes.into_iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    out.push_str(r#"{"range":{"start":"#);
                    position(out, change.range.start);
                    out.push_str(r#","end":"#);
                    position(out, change.range.end);
                    out.push_str(r#"},"text":"#);
                    json::string(out, &change.text);
                    out.push('}');
                }
                out.push_str("]}}");
            }
            _ => {}
        },
        Input::Save { uri, text } => {
            if let Some(change) = full.remove(&uri) {
                write_full(output, out, &uri, change)?;
                out.clear();
            }
            if let Some(include_text) = caps.sync.save {
                document(out, "textDocument/didSave", &uri, None);
                if let Some(text) = text.filter(|_| include_text) {
                    out.push_str(r#","text":"#);
                    rope(out, &text);
                }
                out.push_str("}}");
            }
        }
        Input::Close(uri) => {
            if let Some(change) = full.remove(&uri) {
                write_full(output, out, &uri, change)?;
                out.clear();
            }
            if caps.sync.open_close {
                document(out, "textDocument/didClose", &uri, None);
                out.push_str("}}");
            }
        }
        _ => {}
    }
    Ok(())
}

/// 复用 `out` 编码并立即发送一条带全文的变更通知。
fn write_full(
    output: &mut impl Write,
    out: &mut String,
    uri: &str,
    change: FullChange,
) -> io::Result<()> {
    out.clear();
    change_start(out, uri, change.version);
    out.push_str(r#"{"text":"#);
    rope(out, &change.text);
    out.push_str("}]}}");
    transport::write(output, out)
}

/// 追加文档变更通知的开头，写至改动数组的左方括号。
fn change_start(out: &mut String, uri: &str, version: i32) {
    out.push_str(
        r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"#,
    );
    json::string(out, uri);
    let _ = write!(out, r#","version":{version}}},"contentChanges":["#);
}

/// 追加带文档 URI 的消息开头。请求附带 `id`，参数对象留待调用方补全。
fn document(out: &mut String, method: &str, uri: &str, id: Option<RequestId>) {
    out.push_str(r#"{"jsonrpc":"2.0","#);
    if let Some(id) = id {
        let _ = write!(out, r#""id":{id},"#);
    }
    let _ = write!(
        out,
        r#""method":"{method}","params":{{"textDocument":{{"uri":"#
    );
    json::string(out, uri);
    out.push('}');
}

/// 将文档请求及其参数追加到输出缓冲区。补全详情请求保留候选的原始字段。
fn encode_request(out: &mut String, id: RequestId, uri: &str, request: Request) {
    let (method, pos) = match &request {
        Request::Interactive(request) => {
            interactive::encode(out, id, uri, request);
            return;
        }
        Request::Hover(pos) => ("textDocument/hover", *pos),
        Request::Definition(pos) => ("textDocument/definition", *pos),
        Request::Navigate(kind, pos) => match kind.method() {
            Some(method) => (method, *pos),
            None => return,
        },
        Request::References { position, .. } => ("textDocument/references", *position),
        Request::Completion { position, .. } => ("textDocument/completion", *position),
        Request::Resolve(item) => {
            if let Some(item) = &item.original {
                let _ = write!(
                    out,
                    r#"{{"jsonrpc":"2.0","id":{id},"method":"completionItem/resolve","params":{}}}"#,
                    &item.message[item.range.clone()]
                );
            }
            return;
        }
    };
    document(out, method, uri, Some(id));
    out.push_str(r#","position":"#);
    position(out, pos);
    match request {
        Request::References {
            include_declaration,
            ..
        } => {
            let _ = write!(
                out,
                r#","context":{{"includeDeclaration":{include_declaration}}}"#
            );
        }
        Request::Completion { trigger, .. } => {
            let kind = match &trigger {
                CompletionTrigger::Invoked => 1,
                CompletionTrigger::Character(_) => 2,
                CompletionTrigger::Incomplete => 3,
            };
            let _ = write!(out, r#","context":{{"triggerKind":{kind}"#);
            if let CompletionTrigger::Character(character) = trigger {
                out.push_str(r#","triggerCharacter":"#);
                json::string(out, &character);
            }
            out.push('}');
        }
        _ => {}
    }
    out.push_str("}}");
}

/// 向输出缓冲区追加一个协议行列位置。
fn position(out: &mut String, pos: Position) {
    let _ = write!(
        out,
        r#"{{"line":{},"character":{}}}"#,
        pos.line, pos.character
    );
}

/// 按块将全文追加为 JSON 字符串，避免先把全文复制到另一个字符串。
fn rope(out: &mut String, text: &Rope) {
    out.reserve(text.len_bytes() + 2);
    out.push('"');
    for chunk in text.chunks() {
        json::escape(out, chunk);
    }
    out.push('"');
}

/// 将根目录的 URI 和显示名编码成工作区目录对象。
fn folder(root: &Path, uri: &str) -> String {
    let mut out = String::from(r#"{"uri":"#);
    json::string(&mut out, uri);
    out.push_str(r#","name":"#);
    json::string(
        &mut out,
        &root
            .file_name()
            .unwrap_or(root.as_os_str())
            .to_string_lossy(),
    );
    out.push('}');
    out
}

/// 构造初始化请求，声明客户端支持的位置编码、工作区请求和文档功能。`options` 是服务器的初始化
/// 选项的 JSON 原文，`watch` 为是否由客户端监视文件，`process_id` 为告知服务器的客户端进程号，
/// 为 `None` 时写为 `null`。
pub(super) fn initialize(
    uri: &str,
    folder: &str,
    options: Option<&str>,
    watch: bool,
    process_id: Option<u32>,
) -> String {
    let mut out =
        String::from(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"processId":"#);
    match process_id {
        Some(id) => {
            let _ = write!(out, "{id}");
        }
        None => out.push_str("null"),
    }
    out.push_str(r#","rootUri":"#);
    json::string(&mut out, uri);
    let _ = write!(out, r#","workspaceFolders":[{folder}]"#);
    if let Some(options) = options {
        let _ = write!(out, r#","initializationOptions":{options}"#);
    }
    out.push_str(concat!(
        r#","capabilities":{"general":{"positionEncodings":["utf-32","utf-16"]},"#,
        r#""workspace":{"workspaceFolders":true,"configuration":true,"applyEdit":true,"workspaceEdit":{"documentChanges":true},"#,
        r#""didChangeWatchedFiles":{"dynamicRegistration":"#,
    ));
    out.push_str(if watch { "true" } else { "false" });
    out.push_str(concat!(
        r#","relativePatternSupport":true},"#,
        r#""semanticTokens":{"refreshSupport":true},"inlayHint":{"refreshSupport":true},"diagnostics":{"refreshSupport":true}},"#,
        r#""window":{"workDoneProgress":true,"showDocument":{"support":true}},"#,
        r#""textDocument":{"publishDiagnostics":{"versionSupport":true,"tagSupport":{"valueSet":[1,2]}},"#,
        r#""diagnostic":{"dynamicRegistration":false,"relatedDocumentSupport":false},"#,
        r#""definition":{"linkSupport":true},"implementation":{"linkSupport":true},"#,
        r#""declaration":{"linkSupport":true},"typeDefinition":{"linkSupport":true},"typeHierarchy":{"dynamicRegistration":false},"#,
        r#""documentSymbol":{"hierarchicalDocumentSymbolSupport":true},"#,
        r#""rename":{"prepareSupport":true},"documentHighlight":{},"#,
        r#""signatureHelp":{"contextSupport":true,"signatureInformation":{"documentationFormat":["plaintext","markdown"],"parameterInformation":{"labelOffsetSupport":true},"activeParameterSupport":true}},"#,
        r#""codeAction":{"isPreferredSupport":true,"disabledSupport":true,"dataSupport":true,"resolveSupport":{"properties":["edit"]},"codeActionLiteralSupport":{"codeActionKind":{"valueSet":["","quickfix","refactor","refactor.extract","refactor.inline","refactor.rewrite","source","source.organizeImports","source.fixAll"]}}},"#,
        r#""semanticTokens":{"requests":{"range":true,"full":{"delta":true}},"tokenTypes":["namespace","type","class","enum","interface","struct","typeParameter","parameter","variable","property","enumMember","event","function","method","macro","keyword","modifier","comment","string","number","regexp","operator","decorator","typeAlias","typedef","union","concept","builtinType"],"tokenModifiers":["declaration","definition","readonly","static","deprecated","abstract","async","modification","documentation","defaultLibrary"],"formats":["relative"]},"#,
        r#""hover":{"contentFormat":["markdown","plaintext"]},"#,
        r#""inlayHint":{"resolveSupport":{"properties":["tooltip","label.tooltip","label.location","textEdits"]}},"#,
        r#""completion":{"contextSupport":true,"completionItem":{"snippetSupport":true,"insertReplaceSupport":true,"labelDetailsSupport":true,"#,
        r#""documentationFormat":["markdown","plaintext"],"resolveSupport":{"properties":["documentation","detail","additionalTextEdits"]}}}}}}}"#,
    ));
    out
}
