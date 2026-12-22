//! 协议消息的类型与解码。只取界面用到的字段，其余忽略。

use crate::json::Value;

/// 一次应答中列表条目的上限（1000）：更多的条目不解码，避免一次显示上百万个数组元素。
pub const MAX_ITEMS: usize = 1000;
/// 变量的值和一次输出的文字保留的字节上限（64 KiB）。
const MAX_TEXT: usize = 64 << 10;

/// 向适配器发出的请求。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Request {
    /// 交换双方的能力。
    Initialize,
    /// 启动程序。
    Launch,
    /// 附加到运行中的程序。
    Attach,
    /// 设置一个文件中的全部断点。
    SetBreakpoints,
    /// 设置在哪些异常处停下。
    SetExceptionBreakpoints,
    /// 断点已设置完，可以开始运行。
    ConfigurationDone,
    /// 列出线程。
    Threads,
    /// 列出线程的调用栈。
    StackTrace,
    /// 列出一个栈帧中的变量分组。
    Scopes,
    /// 列出一组变量，或一个变量的成员。
    Variables,
    /// 继续运行。
    Continue,
    /// 暂停。
    Pause,
    /// 单步跳过。
    Next,
    /// 单步进入。
    StepIn,
    /// 单步跳出。
    StepOut,
    /// 结束会话。
    Disconnect,
}

impl Request {
    /// 返回协议中的命令名。
    pub(super) fn command(self) -> &'static str {
        match self {
            Self::Initialize => "initialize",
            Self::Launch => "launch",
            Self::Attach => "attach",
            Self::SetBreakpoints => "setBreakpoints",
            Self::SetExceptionBreakpoints => "setExceptionBreakpoints",
            Self::ConfigurationDone => "configurationDone",
            Self::Threads => "threads",
            Self::StackTrace => "stackTrace",
            Self::Scopes => "scopes",
            Self::Variables => "variables",
            Self::Continue => "continue",
            Self::Pause => "pause",
            Self::Next => "next",
            Self::StepIn => "stepIn",
            Self::StepOut => "stepOut",
            Self::Disconnect => "disconnect",
        }
    }
}

/// 适配器交来的事件。
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// 请求的应答，失败时是适配器的说明。
    Reply {
        /// 请求的编号。
        id: super::RequestId,
        /// 应答的内容。
        result: Result<Reply, String>,
    },
    /// 可以设置断点了。
    Initialized,
    /// 程序停下。
    Stopped {
        /// 停下的线程，适配器没有说明时为 `None`。
        thread: Option<i64>,
        /// 停下的原因，例如 `breakpoint`、`step`、`exception`。
        reason: String,
        /// 给用户看的说明，例如异常的内容。
        text: Option<String>,
    },
    /// 程序继续运行。
    Continued,
    /// 程序或适配器的输出。
    Output {
        /// 输出的文字，包括其中的换行。
        text: String,
        /// 是否来自标准错误。
        error: bool,
    },
    /// 断点的状态改变。
    Breakpoint(Breakpoint),
    /// 程序以此退出码退出。
    Exited(i64),
    /// 调试结束。
    Terminated,
    /// 请求在终端中启动程序，须应答（[`super::Client::answer`]）。
    RunInTerminal(RunInTerminal),
    /// 请求为另一个进程开始会话，须应答。
    StartDebugging(StartDebugging),
    /// 连接已关闭，带有说明，适配器没有说明就退出时为空字符串。
    Closed(Option<String>),
}

/// 请求的应答中的内容。
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// 没有内容。
    Done,
    /// 适配器的能力。
    Capabilities(Capabilities),
    /// 各断点的状态，顺序与请求中的断点相同。
    Breakpoints(Vec<Breakpoint>),
    /// 线程。
    Threads(Vec<Thread>),
    /// 调用栈，最内层在前。
    Frames(Vec<Frame>),
    /// 变量分组。
    Scopes(Vec<Scope>),
    /// 变量。
    Variables(Vec<Variable>),
}

/// 适配器支持的可选请求。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capabilities {
    /// 支持 [`Request::ConfigurationDone`]。
    pub configuration_done: bool,
}

/// 一个断点的状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Breakpoint {
    /// 适配器给出的编号，用于之后的状态改变。
    pub id: Option<i64>,
    /// 是否已经生效。
    pub verified: bool,
}

/// 一个线程。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    /// 编号。
    pub id: i64,
    /// 名字。
    pub name: String,
}

/// 调用栈中的一个栈帧。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// 编号，程序继续运行后失效。
    pub id: i64,
    /// 函数名。
    pub name: String,
    /// 源文件在适配器所在主机上的路径，没有源文件时为 `None`。
    pub path: Option<String>,
    /// 行号，从 0 起。
    pub line: usize,
}

/// 一个栈帧中的一组变量。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// 名字，例如 `Locals`。
    pub name: String,
    /// 变量的引用，程序继续运行后失效。
    pub reference: i64,
    /// 读取这一组的代价较大，只在用户展开时读取。
    pub expensive: bool,
}

/// 一个变量。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    /// 名字。
    pub name: String,
    /// 显示的值。
    pub value: String,
    /// 类型，适配器没有给出时为 `None`。
    pub kind: Option<String>,
    /// 成员的引用，没有成员时为 0。
    pub reference: i64,
}

/// 适配器的一个请求，应答时带回。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask {
    /// 请求的编号。
    pub(super) seq: u64,
    /// 命令名。
    pub(super) command: &'static str,
}

/// 为另一个进程开始会话的请求，新的会话使用与同一个适配器的另一个连接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartDebugging {
    /// 应答的对象。
    pub ask: Ask,
    /// 附加到运行中的程序，而不是启动程序。
    pub attach: bool,
    /// 会话的名字。
    pub name: String,
    /// 适配器等待连接的端口，没有说明时为 `None`。
    pub port: Option<u16>,
    /// 启动请求的参数，为 JSON 对象的原文。
    pub arguments: String,
}

/// 在终端中启动程序的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunInTerminal {
    /// 应答的对象。
    pub ask: Ask,
    /// 工作目录，空字符串表示不指定。
    pub cwd: String,
    /// 程序及其参数。
    pub args: Vec<String>,
    /// 另外设置的环境变量，值为 `None` 的要去掉。
    pub env: Vec<(String, Option<String>)>,
}

/// 读到的一条消息的解码结果。
pub(super) enum Decoded {
    /// 交由上层处理的事件或应答。
    Event(Event),
    /// 不支持或缺少必要参数的反向请求：协议层直接返回失败应答，避免适配器无限等待。
    Unsupported { seq: u64, command: String },
}

/// 解码一条消息，`pending` 按编号取出应答对应的请求。不认识或不完整的消息返回 `None`。
pub(super) fn decode(text: &str, pending: impl FnOnce(u64) -> Option<Request>) -> Option<Decoded> {
    let message = Value::parse_fields(text, |_, _| {})?;
    let body = message.field("body");
    match &*message.field("type")?.string()? {
        "response" => {
            let seq = message.field("request_seq")?.number()?;
            let request = pending(seq)?;
            let result = if message.field("success").is_some_and(Value::is_true) {
                Ok(reply(request, body))
            } else {
                Err(failure(message, body))
            };
            Some(Decoded::Event(Event::Reply {
                id: super::RequestId(seq),
                result,
            }))
        }
        "event" => event(&message.field("event")?.string()?, body).map(Decoded::Event),
        "request" => {
            let seq = message.field("seq")?.number()?;
            let command = text_of(message, "command")?;
            let arguments = message.field("arguments");
            match request(&command, seq, arguments) {
                Some(event) => Some(Decoded::Event(event)),
                None => Some(Decoded::Unsupported { seq, command }),
            }
        }
        _ => None,
    }
}

/// 解码适配器的请求 `command`。
fn request(command: &str, seq: u64, arguments: Option<Value<'_>>) -> Option<Event> {
    let arguments = arguments?;
    match command {
        "startDebugging" => {
            let configuration = arguments.field("configuration")?;
            Some(Event::StartDebugging(StartDebugging {
                ask: Ask {
                    seq,
                    command: "startDebugging",
                },
                attach: text_of(arguments, "request").as_deref() == Some("attach"),
                name: text_of(configuration, "name").unwrap_or_default(),
                port: (configuration.field("connect"))
                    .and_then(|connect| connect.field("port")?.number()),
                arguments: configuration.0.to_owned(),
            }))
        }
        "runInTerminal" => Some(Event::RunInTerminal(RunInTerminal {
            ask: Ask {
                seq,
                command: "runInTerminal",
            },
            cwd: text_of(arguments, "cwd").unwrap_or_default(),
            args: (arguments.field("args")?.array()?)
                .map(Value::text)
                .collect::<Option<_>>()?,
            env: (arguments.field("env").and_then(Value::object))
                .into_iter()
                .flatten()
                .filter_map(|(name, value)| Some((name.text()?, value.text())))
                .collect(),
        })),
        _ => None,
    }
}

/// 解码名为 `name` 的事件。
fn event(name: &str, body: Option<Value<'_>>) -> Option<Event> {
    Some(match name {
        "initialized" => Event::Initialized,
        "stopped" => {
            let body = body?;
            Event::Stopped {
                thread: body.field("threadId").and_then(Value::number),
                reason: text_of(body, "reason").unwrap_or_default(),
                text: text_of(body, "text").or_else(|| text_of(body, "description")),
            }
        }
        "continued" => Event::Continued,
        "output" => {
            let body = body?;
            let category = text_of(body, "category");
            if category.as_deref() == Some("telemetry") {
                return None;
            }
            Event::Output {
                text: cut(text_of(body, "output")?),
                error: category.as_deref() == Some("stderr"),
            }
        }
        "breakpoint" => Event::Breakpoint(breakpoint(body?.field("breakpoint")?)),
        "exited" => Event::Exited(body?.field("exitCode")?.number()?),
        "terminated" => Event::Terminated,
        _ => return None,
    })
}

/// 解码请求 `request` 的应答。缺少的列表按空列表处理。
fn reply(request: Request, body: Option<Value<'_>>) -> Reply {
    match request {
        Request::Initialize => {
            let has = |name| {
                body.and_then(|body| body.field(name))
                    .is_some_and(Value::is_true)
            };
            Reply::Capabilities(Capabilities {
                configuration_done: has("supportsConfigurationDoneRequest"),
            })
        }
        Request::SetBreakpoints => {
            Reply::Breakpoints(list(body, "breakpoints", |item| Some(breakpoint(item))))
        }
        Request::Threads => Reply::Threads(list(body, "threads", |item| {
            Some(Thread {
                id: item.field("id")?.number()?,
                name: text_of(item, "name").unwrap_or_default(),
            })
        })),
        Request::StackTrace => Reply::Frames(list(body, "stackFrames", |item| {
            let line: usize = item.field("line").and_then(Value::number).unwrap_or(0);
            let source = item.field("source").filter(|source| {
                // 带有引用编号的源码要向适配器读取，没有对应的文件。
                source
                    .field("sourceReference")
                    .and_then(Value::number::<i64>)
                    .unwrap_or(0)
                    == 0
            });
            Some(Frame {
                id: item.field("id")?.number()?,
                name: text_of(item, "name").unwrap_or_default(),
                path: source.and_then(|source| text_of(source, "path")),
                line: line.saturating_sub(1),
            })
        })),
        Request::Scopes => Reply::Scopes(list(body, "scopes", |item| {
            Some(Scope {
                name: text_of(item, "name").unwrap_or_default(),
                reference: item.field("variablesReference")?.number()?,
                expensive: item.field("expensive").is_some_and(Value::is_true),
            })
        })),
        Request::Variables => Reply::Variables(list(body, "variables", |item| {
            Some(Variable {
                name: text_of(item, "name").unwrap_or_default(),
                value: cut(text_of(item, "value").unwrap_or_default()),
                kind: text_of(item, "type").filter(|kind| !kind.is_empty()),
                reference: (item.field("variablesReference"))
                    .and_then(Value::number)
                    .unwrap_or(0),
            })
        })),
        _ => Reply::Done,
    }
}

/// 解码一个断点的状态。
fn breakpoint(item: Value<'_>) -> Breakpoint {
    Breakpoint {
        id: item.field("id").and_then(Value::number),
        verified: item.field("verified").is_some_and(Value::is_true),
    }
}

/// 返回失败的应答中给用户看的说明：优先用错误正文的格式串，其中的 `{名字}` 换成给出的值。
fn failure(message: Value<'_>, body: Option<Value<'_>>) -> String {
    let error = body.and_then(|body| body.field("error"));
    if let Some(error) = error
        && let Some(mut text) = text_of(error, "format").filter(|text| !text.is_empty())
    {
        for (name, value) in (error.field("variables").and_then(Value::object))
            .into_iter()
            .flatten()
        {
            if let (Some(name), Some(value)) = (name.string(), value.string()) {
                text = text.replace(&format!("{{{name}}}"), &value);
            }
        }
        return cut(text);
    }
    cut(text_of(message, "message").unwrap_or_default())
}

/// 解码 `body` 中名为 `name` 的数组，最多 [`MAX_ITEMS`] 项，略过无法解码的项。
fn list<T>(body: Option<Value<'_>>, name: &str, decode: impl Fn(Value<'_>) -> Option<T>) -> Vec<T> {
    (body
        .and_then(|body| body.field(name))
        .and_then(Value::array))
    .into_iter()
    .flatten()
    .take(MAX_ITEMS)
    .filter_map(decode)
    .collect()
}

/// 返回 `value` 中名为 `name` 的字符串。
fn text_of(value: Value<'_>, name: &str) -> Option<String> {
    value.field(name)?.text()
}

/// 把文字截短到 [`MAX_TEXT`]，不拆开字符。
fn cut(mut text: String) -> String {
    if text.len() > MAX_TEXT {
        let end = (0..=MAX_TEXT).rev().find(|&at| text.is_char_boundary(at));
        text.truncate(end.unwrap_or(0));
        text.shrink_to_fit();
    }
    text
}
