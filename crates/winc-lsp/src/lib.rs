//! 按需启动的语言服务器客户端和调试器客户端（[`dap`]）。进程、消息编码与解码均在后台线程运行。

mod client;
pub mod dap;
mod json;
mod position;
mod protocol;
mod server;
mod transport;

pub use client::{
    Client, DocumentChanges, Event, Failure, Request, RequestError, RequestId, Response,
};
pub use position::{Change, Position, PositionEncoding, Range};
pub use protocol::*;
pub use server::{
    RootFs, SERVERS, Server, TYPESCRIPT_NATIVE, TYPESCRIPT_SERVER, auto_servers, file_path,
    file_uri, language_id, path_uri, root_for, root_markers, server_with_command, servers_for,
    settings_section, uri_path,
};
pub use transport::{Control, Exit, Launch, Setup, Spawned};
