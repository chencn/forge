//! 按需启动的语言服务器客户端和调试器客户端（[`dap`]）。进程、消息编码与解码均在后台线程运行。

mod client;
pub mod dap;
mod json;
mod position;
mod protocol;
mod rpc;
mod server;
mod transport;

pub use client::{
    Client, DocumentChanges, Event, Failure, RemoteChange, RemoteFiles, RemoteReport, RemoteWatch,
    Request, RequestError, RequestId, Response,
};
pub use position::{Change, Position, PositionEncoding, Range};
pub use protocol::*;
pub use rpc::{Body, Ended, ExitHandle, Incoming, Peer};
pub use server::{
    RootFs, RootMarkers, RootPick, file_path, file_uri, language_id, path_uri, root_info, uri_path,
};
pub use transport::{Control, Exit, Launch, OutputReader, Setup, Spawned};
