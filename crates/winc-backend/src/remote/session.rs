//! 将有时限的请求固定在受理请求时的连接上。

use std::path::PathBuf;

use super::*;

/// 同一目标重新连接时，即使主机名不变也不复用先前的会话。
#[derive(Clone, Debug)]
pub struct Session {
    target: Target,
    connection: Arc<Connection>,
}

impl Session {
    /// 取得目标当前的连接，断开或停滞时返回空。
    pub fn capture(target: &Target) -> Option<Self> {
        let all = CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
        let connection = all.as_ref()?.get(target)?;
        if connection.link.closed() || connection.link.stalled.load(Ordering::Relaxed) {
            return None;
        }
        Some(Self {
            target: target.clone(),
            connection: Arc::clone(connection),
        })
    }

    /// 应答是否仍属于当前连接。
    pub fn current(&self) -> bool {
        let all = CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
        all.as_ref()
            .and_then(|all| all.get(&self.target))
            .is_some_and(|now| Arc::ptr_eq(now, &self.connection) && !now.link.closed())
    }

    /// 会话所在的主机系统。
    pub fn host(&self) -> Host {
        self.connection.host()
    }

    /// 首次查询成功后，在本连接内复用登录 shell 环境变量。
    pub fn login_env(
        &self,
        query: impl FnOnce() -> Option<Vec<(String, String)>>,
    ) -> Option<&[(String, String)]> {
        let env = &self.connection.link.login_env;
        if env.get().is_none() {
            let _ = env.set(query()?);
        }
        env.get().map(Vec::as_slice)
    }

    fn submit(
        &self,
        kind: u8,
        payload: Vec<u8>,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<(u32, mpsc::Receiver<Frame>)> {
        if !may_block() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let link = &self.connection.link;
        if !self.current() || link.stalled.load(Ordering::Relaxed) {
            return Err(unavailable(Unavailable::Lost));
        }
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let (id, replies) = link.reserve()?;
        if let Err(error) = link.enqueue(kind, id, payload, deadline, cancelled) {
            link.forget(id);
            return Err(error);
        }
        Ok((id, replies))
    }

    /// 在此连接上提交命令，写入管道与读取输出共用截止时间。
    ///
    /// # Errors
    ///
    /// 目录不属于此连接、连接失效或超过时限时返回错误。
    pub fn spawn(
        &self,
        dir: &Path,
        mut exec: Exec,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<Running> {
        let at = crate::locate(dir)
            .filter(|at| at.target == self.target)
            .ok_or(io::ErrorKind::InvalidInput)?;
        exec.set_directory(self.host(), at.path);
        exec.ask = false;
        exec.paced = true;
        let until = self.server_deadline(deadline, cancelled)?;
        let mut payload = exec.encode();
        payload.extend_from_slice(&until.to_le_bytes());
        let (id, replies) = self.submit(kind::EXEC_UNTIL, payload, deadline, cancelled)?;
        Ok(Running::new(
            Arc::clone(&self.connection),
            id,
            replies,
            exec.limit,
            Some(deadline),
        ))
    }

    /// 应答传输只会缩短有效期，请求在途中停留不会推迟截止时刻。
    fn server_deadline(&self, deadline: Instant, cancelled: &dyn Fn() -> bool) -> io::Result<u64> {
        let (probe, clock) = self.submit(kind::CLOCK, Vec::new(), deadline, cancelled)?;
        let sample = receive(&clock, deadline, cancelled).and_then(finish);
        if sample.is_err() {
            self.connection.link.forget(probe);
        }
        let bytes = sample?
            .try_into()
            .map_err(|_| wire::invalid("invalid clock"))?;
        let left = deadline.saturating_duration_since(Instant::now());
        Ok(
            u64::from_le_bytes(bytes)
                .saturating_add(left.as_nanos().try_into().unwrap_or(u64::MAX)),
        )
    }

    fn query_path(
        &self,
        request: u8,
        path: &Path,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<Vec<u8>> {
        let at = crate::locate(path)
            .filter(|at| at.target == self.target)
            .ok_or(io::ErrorKind::PermissionDenied)?;
        let (id, replies) = self.submit(
            request,
            Writer::default().bytes(&at.path).finish(),
            deadline,
            cancelled,
        )?;
        let result = receive(&replies, deadline, cancelled).and_then(finish);
        if result.is_err() && self.connection.link.forget(id) {
            self.connection.link.cancel(id);
        }
        result
    }

    /// 在指定连接上读取远端路径的文件信息，响应时限与取消。
    ///
    /// # Errors
    ///
    /// 路径不属于本连接、传输失败、超时或请求已取消时返回错误。
    pub fn metadata(
        &self,
        path: &Path,
        follow: bool,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<Metadata> {
        let request = if follow {
            kind::METADATA
        } else {
            kind::SYMLINK_METADATA
        };
        let reply = self.query_path(request, path, deadline, cancelled)?;
        let mut reply = Reader::new(&reply);
        let metadata = wire::read_metadata(&mut reply)?;
        reply.finish()?;
        Ok(metadata)
    }

    /// 在指定连接上读取远端符号链接的目标，响应时限与取消。
    ///
    /// # Errors
    ///
    /// 路径不属于本连接、传输失败、超时或请求已取消时返回错误。
    pub fn read_link(
        &self,
        path: &Path,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<PathBuf> {
        let reply = self.query_path(kind::READ_LINK, path, deadline, cancelled)?;
        let mut reply = Reader::new(&reply);
        let target = reply.bytes()?.to_vec();
        reply.finish()?;
        #[cfg(unix)]
        let target: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(target);
        #[cfg(not(unix))]
        let target = String::from_utf8_lossy(&target).into_owned();
        Ok(PathBuf::from(target))
    }

    fn query_file_meta(
        &self,
        path: &Path,
        access: &crate::fs::FileAccess<'_>,
        mode: u8,
    ) -> io::Result<Vec<u8>> {
        let payload = self
            .file_payload(path, access)?
            .flag(false)
            .flag(false)
            .u8(mode);
        let (id, replies) = self.submit(
            kind::FILE,
            payload.finish(),
            access.deadline,
            access.cancelled,
        )?;
        let result = receive(&replies, access.deadline, access.cancelled).and_then(finish);
        if result.is_err() && self.connection.link.forget(id) {
            self.connection.link.cancel(id);
        }
        result
    }

    fn checked_virtual_path(&self, raw: &[u8]) -> io::Result<PathBuf> {
        if !raw.starts_with(b"/") || raw.contains(&0) {
            return Err(wire::invalid("invalid file path"));
        }
        Ok(crate::virtual_path(&self.target, raw))
    }

    pub(crate) fn inspect(
        &self,
        path: &Path,
        access: &crate::fs::FileAccess<'_>,
    ) -> io::Result<(PathBuf, Metadata)> {
        let data = self.query_file_meta(path, access, 3)?;
        let mut input = Reader::new(&data);
        let metadata = wire::read_metadata(&mut input)?;
        let real = input.bytes()?;
        input.finish()?;
        Ok((self.checked_virtual_path(real)?, metadata))
    }

    /// 在指定连接上解析文件位置。
    ///
    /// # Errors
    ///
    /// 路径不属于本连接、传输失败、超出限制或请求已取消时返回错误。
    pub(crate) fn resolve_file(
        &self,
        path: &Path,
        access: &crate::fs::FileAccess<'_>,
    ) -> io::Result<PathBuf> {
        let real = self.query_file_meta(path, access, 1)?;
        self.checked_virtual_path(&real)
    }

    fn remote_paths(&self, path: &Path, root: Option<&Path>) -> io::Result<(Vec<u8>, Vec<u8>)> {
        let native = |path: &Path| {
            crate::locate(path)
                .filter(|at| at.target == self.target)
                .map(|at| at.path)
                .ok_or(io::ErrorKind::PermissionDenied)
        };
        let root = root.map(native).transpose()?.unwrap_or_default();
        Ok((native(path)?, root))
    }

    fn file_payload(&self, path: &Path, access: &crate::fs::FileAccess<'_>) -> io::Result<Writer> {
        let (target, root) = self.remote_paths(path, access.root)?;
        Ok(Writer::default()
            .bytes(&target)
            .bytes(&root)
            .u64(access.limit as u64))
    }

    fn policy(
        &self,
        mut payload: Writer,
        writing: bool,
        version: Option<&Option<Metadata>>,
        protected: &[PathBuf],
    ) -> io::Result<Writer> {
        if let Some(previous) = version {
            payload = payload.flag(previous.is_some());
            if let Some(metadata) = previous {
                payload = wire::write_metadata(payload, metadata);
            }
        }
        if writing && (version.is_some() || !protected.is_empty()) {
            // 保留空版本的位置，附加写入约束。无法识别约束的服务端会拒绝多余字段。
            if version.is_none() {
                payload = payload.flag(false);
            }
            let count = u32::try_from(protected.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
            payload = payload.u8(2).flag(version.is_some()).u32(count);
            for other in protected {
                let at = crate::locate(other)
                    .filter(|at| at.target == self.target)
                    .ok_or(io::ErrorKind::PermissionDenied)?;
                payload = payload.bytes(&at.path);
            }
        }
        Ok(payload)
    }

    /// 分段发送已打开的文件，读到末尾并核实长度后才提交替换请求。
    ///
    /// # Errors
    ///
    /// 连接失效、内容变化、请求失效或目标冲突时返回错误。
    pub(crate) fn upload(
        &self,
        path: &Path,
        access: &crate::fs::FileAccess<'_>,
        source: &mut dyn io::Read,
        length: usize,
        version: &mut Option<Metadata>,
        protected: &[PathBuf],
    ) -> io::Result<()> {
        let (deadline, cancelled) = (access.deadline, access.cancelled);
        let (target, root) = self.remote_paths(path, access.root)?;
        let header = Writer::default()
            .bytes(&target)
            .bytes(&root)
            .u64(access.limit as u64)
            .flag(true)
            .bytes(&[]);
        let policy = self.policy(header, true, Some(version), protected)?;
        let end = policy
            .u64(self.server_deadline(deadline, cancelled)?)
            .finish();
        let begin = Writer::default()
            .bytes(&target)
            .flag(false)
            .flag(false)
            .u64(length as u64)
            .bytes(&root)
            .finish();
        let (id, replies) = self.submit(kind::SAVE_BEGIN, begin, deadline, cancelled)?;
        let link = &self.connection.link;
        let ack = || {
            let frame = receive(&replies, deadline, cancelled)?;
            if frame.kind == kind::CHUNK && frame.payload.is_empty() {
                return Ok(());
            }
            finish(frame)?;
            Err(wire::invalid("missing upload acknowledgement"))
        };
        let result = (|| {
            // 限制在途数据量，同时允许其他请求在各段之间发送。
            let mut pending = 0;
            let mut left = length;
            while left != 0 {
                if pending == 4 {
                    ack()?;
                    pending -= 1;
                }
                let mut part = vec![0; left.min(UPLOAD_CHUNK)];
                source.read_exact(&mut part)?;
                left -= part.len();
                link.enqueue(kind::SAVE_DATA, id, part, deadline, cancelled)?;
                pending += 1;
            }
            for _ in 0..pending {
                ack()?;
            }
            if source.read(&mut [0])? != 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            link.enqueue(kind::SAVE_END, id, end, deadline, cancelled)?;
            let bytes = finish(receive(&replies, deadline, cancelled)?)?;
            let mut input = Reader::new(&bytes);
            let written = wire::read_metadata(&mut input)?;
            input.finish()?;
            *version = Some(written);
            Ok(())
        })();
        if result.is_err() {
            link.forget(id);
            link.cancel(id);
        }
        result
    }

    /// 经当前连接读写范围内的文件。
    ///
    /// # Errors
    ///
    /// 连接失效、超时或文件操作失败时返回错误。
    pub(crate) fn file(
        &self,
        path: &Path,
        access: &crate::fs::FileAccess<'_>,
        data: Option<&[u8]>,
        version: Option<&mut Option<Metadata>>,
        protected: &[PathBuf],
        mut out: Option<&mut dyn io::Write>,
    ) -> io::Result<Vec<u8>> {
        let (limit, deadline, cancelled) = (access.limit, access.deadline, access.cancelled);
        let mut payload = self.file_payload(path, access)?.flag(data.is_some());
        if let Some(data) = data {
            payload = payload.bytes(data);
        }
        payload = self.policy(payload, data.is_some(), version.as_deref(), protected)?;
        let kind = if data.is_some() {
            payload = payload.u64(self.server_deadline(deadline, cancelled)?);
            kind::FILE_UNTIL
        } else {
            kind::FILE
        };
        let (id, replies) = self.submit(kind, payload.finish(), deadline, cancelled)?;
        let result = (|| {
            let mut bytes = Vec::new();
            let mut count = 0;
            let mut consumed = 0;
            loop {
                let frame = receive(&replies, deadline, cancelled)?;
                if frame.kind != kind::CHUNK {
                    let result = finish(frame)?;
                    let mut input = Reader::new(&result);
                    let metadata = version
                        .is_some()
                        .then(|| wire::read_metadata(&mut input))
                        .transpose()?;
                    input.finish()?;
                    if let Some(version) = version {
                        *version = metadata;
                    }
                    return Ok(bytes);
                }
                if frame.payload.len() > limit - count || data.is_some() {
                    return Err(wire::invalid("invalid file data"));
                }
                consumed += frame.payload.len();
                count += frame.payload.len();
                if let Some(dest) = &mut out {
                    dest.write_all(&frame.payload)?
                } else {
                    bytes.extend(frame.payload);
                }
                if consumed >= wire::WINDOW / 2 {
                    self.connection.link.enqueue(
                        kind::CREDIT,
                        id,
                        (consumed as u32).to_le_bytes().to_vec(),
                        deadline,
                        cancelled,
                    )?;
                    consumed = 0;
                }
            }
        })();
        if result.is_err() && self.connection.link.forget(id) {
            self.connection.link.cancel(id);
        }
        result
    }
}

/// 每一帧都检查时限，连续输出时也能中止。
pub(super) fn receive(
    replies: &mpsc::Receiver<Frame>,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<Frame> {
    loop {
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match replies.recv_timeout(left.min(Duration::from_millis(25))) {
            Ok(frame) => return Ok(frame),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(unavailable(Unavailable::Lost));
            }
        }
    }
}

/// 每个连接只在首次提交有时限的请求时启动一个写入线程。
pub(super) struct Pending {
    frame: Frame,
    deadline: Instant,
}

impl Link {
    pub(super) fn enqueue(
        self: &Arc<Self>,
        kind: u8,
        id: u32,
        payload: Vec<u8>,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        let queue = self.queued.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<Pending>(16);
            let link = Arc::downgrade(self);
            let _ = thread::Builder::new().spawn(move || {
                for pending in rx {
                    let Some(link) = link.upgrade() else { break };
                    if link.write_pending(&pending).is_err() {
                        link.forget(pending.frame.id);
                    }
                }
            });
            tx
        });
        let frame = Frame { kind, id, payload };
        let mut pending = Pending { frame, deadline };
        loop {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            match queue.try_send(pending) {
                Ok(()) => return Ok(()),
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                Err(mpsc::TrySendError::Full(p)) if kind != kind::PING => pending = p,
                Err(_) => return Err(io::ErrorKind::WouldBlock.into()),
            }
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if !self
                .waiting
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .replies
                .contains_key(&id)
            {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// 取得写锁后再次检查请求。取消时已发出的分段由取消帧清除。
    fn write_pending(&self, pending: &Pending) -> io::Result<()> {
        let Frame { kind, id, payload } = &pending.frame;
        let mut rest = payload.as_slice();
        loop {
            let mut output = self.output.lock().unwrap_or_else(PoisonError::into_inner);
            let output = output.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
            let waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            if !waiting.replies.contains_key(id) || Instant::now() >= pending.deadline {
                return Ok(());
            }
            drop(waiting);
            let (part, later) = rest.split_at(rest.len().min(wire::MAX_READ as usize));
            let code = if later.is_empty() { *kind } else { kind::PART };
            if code == kind::FILE {
                let left = pending.deadline.saturating_duration_since(Instant::now());
                let mut timed = part.to_vec();
                timed.push(code);
                timed.extend_from_slice(
                    &(left.as_nanos().min(u128::from(u64::MAX)) as u64).to_le_bytes(),
                );
                self.write_locked(output, kind::TIMED, *id, &timed)?;
            } else {
                self.write_locked(output, code, *id, part)?;
            }
            if later.is_empty() {
                return Ok(());
            }
            rest = later;
        }
    }
}
