//! 按目标登记远端连接，跟踪连接状态并处理断开。

use super::*;

pub(super) static CONNECTION_EPOCH: AtomicU64 = AtomicU64::new(0);

/// 连接登记或状态变化的序号。
pub fn connection_epoch() -> u64 {
    CONNECTION_EPOCH.load(Ordering::Acquire)
}

/// 返回有效连接的序号及是否停滞。
pub fn connection_state(target: &Target) -> Option<(u64, bool)> {
    let all = CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    let link = &all.as_ref()?.get(target)?.link;
    (!link.closed()).then(|| (link.serial, link.stalled.load(Ordering::Relaxed)))
}

/// 进程中已建立的连接，按连接目标登记。
pub(super) static CONNECTIONS: Mutex<Option<HashMap<Target, Arc<Connection>>>> = Mutex::new(None);

/// 正在建立的连接所用的 `ssh` 主机，每个 [`Connecting`] 一项。
static CONNECTING: Mutex<Vec<Target>> = Mutex::new(Vec::new());

/// 一次正在建立的连接，从登录之前持有到 [`register`] 之后：其间不结束它可能复用的 `ssh`。
#[derive(Debug)]
pub struct Connecting(Option<Target>);

impl Connecting {
    /// 记下开始建立到 `target` 的连接。
    pub fn begin(target: &Target) -> Self {
        let host = target.ssh_target();
        let mut all = CONNECTING.lock().unwrap_or_else(PoisonError::into_inner);
        all.extend(host.clone());
        Self(host)
    }
}

impl Drop for Connecting {
    fn drop(&mut self) {
        let mut all = CONNECTING.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = all.iter().position(|host| Some(host) == self.0.as_ref()) {
            all.swap_remove(at);
        }
    }
}

/// 是否正在建立经 `ssh` 主机 `host` 的连接。
pub(super) fn connecting_to(host: &Target) -> bool {
    let all = CONNECTING.lock().unwrap_or_else(PoisonError::into_inner);
    all.contains(host)
}

/// 登记到 `target` 的连接，此后该目标的虚拟路径经它访问；已有的连接被替换并断开，经它的
/// 端口转发随之停止。
/// 返回弱引用，供只属于这条连接的后台任务使用，不延长连接的寿命。
pub fn register(target: Target, connection: Connection) -> std::sync::Weak<Connection> {
    if let Some(host) = target.ssh_target() {
        let _ = connection.link.ssh_host.set(host);
    }
    let connection = Arc::new(connection);
    let registered = Arc::downgrade(&connection);
    let mut connections = CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    forward::stop_forwards(Some(&target));
    let replaced = connections
        .get_or_insert_with(HashMap::new)
        .insert(target, connection);
    CONNECTION_EPOCH.fetch_add(1, Ordering::Release);
    drop(connections);
    if let Some(replaced) = replaced {
        replaced.shutdown_in_background();
    }
    registered
}

/// 断开到 `target` 的连接并停止它的端口转发；没有连接时没有效果。
///
/// 不等待断开完成。正在进行的请求随后以 [`io::ErrorKind::BrokenPipe`] 结束，远端仍在运行的
/// 命令被强制结束。
pub fn disconnect(target: &Target) {
    let mut connections = CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    forward::stop_forwards(Some(target));
    let removed = connections.as_mut().and_then(|all| all.remove(target));
    CONNECTION_EPOCH.fetch_add(1, Ordering::Release);
    drop(connections);
    if let Some(removed) = removed {
        removed.shutdown_in_background();
    }
}

/// 断开全部连接；其余同 [`disconnect`]。
pub fn disconnect_all() {
    let mut connections = CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    forward::stop_forwards(None);
    let removed = connections.take();
    CONNECTION_EPOCH.fetch_add(1, Ordering::Release);
    drop(connections);
    for connection in removed.into_iter().flat_map(HashMap::into_values) {
        connection.shutdown_in_background();
    }
}

/// 是否有到 `target` 的可用连接：已登记，且没有中断。
pub fn is_connected(target: &Target) -> bool {
    connection_to(target).is_some()
}

/// 返回到 `target` 的可用连接的弱引用，没有时返回 `None`。重新连接后得到的是另一个连接，记下的
/// 主机信息可以据此判断是否过期。
pub fn connection_to(target: &Target) -> Option<std::sync::Weak<Connection>> {
    let connections = CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    (connections.as_ref())
        .and_then(|all| all.get(target))
        .filter(|connection| !connection.link.closed())
        .map(Arc::downgrade)
}

/// 是否到 `target` 的连接上有请求在等待，而对端已有 20 秒没有任何动静：网络多半已经
/// 停滞，`ssh` 还没有判定连接中断。连接仍然保留，对端恢复应答后随即为假。
pub fn is_stalled(target: &Target) -> bool {
    let connections = CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    (connections.as_ref())
        .and_then(|all| all.get(target))
        .is_some_and(|connection| {
            !connection.link.closed() && connection.link.stalled.load(Ordering::Relaxed)
        })
}

/// 是否有保存已把内容全部发给 `target`，而 20 秒后仍没有结果：对端的磁盘多半没有响应。连接本身
/// 可能仍在应答其他请求，[`is_stalled`] 此时为假。保存有了结果后随即为假。
pub fn is_save_overdue(target: &Target) -> bool {
    let connections = CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    (connections.as_ref())
        .and_then(|all| all.get(target))
        .is_some_and(|connection| {
            let waiting = connection.link.waiting.lock();
            waiting.unwrap_or_else(PoisonError::into_inner).overdue > 0
        })
}

/// 返回到 `target` 的连接至今发出的请求数；没有连接时为 0。
///
/// 每个请求要等一次网络往返，往返次数决定了延迟较高的连接上各项操作的快慢；用于测量和测试。
pub fn requests(target: &Target) -> u64 {
    let connections = CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    (connections.as_ref())
        .and_then(|all| all.get(target))
        .map_or(0, |connection| connection.link.sent.load(Ordering::Relaxed))
}

/// 返回有可用连接的各个目标，按名字排序。
pub fn connected() -> Vec<Target> {
    let connections = CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut targets: Vec<Target> = (connections.iter().flatten())
        .filter(|(_, connection)| !connection.link.closed())
        .map(|(target, _)| target.clone())
        .collect();
    targets.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    targets
}

/// 返回到 `target` 的连接。
///
/// # Errors
///
/// 当前线程不允许等待（见 [`forbid_blocking`]）时返回 [`io::ErrorKind::WouldBlock`]；没有到
/// 该目标的连接时返回 [`io::ErrorKind::NotConnected`]。
pub(crate) fn connection(target: &Target) -> io::Result<Arc<Connection>> {
    if BLOCKING_FORBIDDEN.get() {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let connections = CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    (connections.as_ref())
        .and_then(|all| all.get(target))
        .cloned()
        .ok_or_else(|| unavailable(Unavailable::NotConnected))
}
