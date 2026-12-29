//! 文件请求的版本核对和分段传输。

use super::*;
use std::collections::VecDeque;
use std::io::Seek;

struct Chunks<'a>(&'a Output, u32, &'a Job);

impl Write for Chunks<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = bytes.len().min(READ_PART).min(wire::WINDOW / 2);
        let job = self.2;
        let mut credit = job.credit.lock().unwrap_or_else(PoisonError::into_inner);
        while *credit < count {
            job.check()?;
            credit = job
                .granted
                .wait_timeout(credit, Duration::from_millis(100))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *credit -= count;
        drop(credit);
        write_frame(self.0, kind::CHUNK, self.1, &bytes[..count])?;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 在服务进程中打开一次文件，分段返回读取结果。
///
/// # Errors
///
/// 文件越界、版本不符、传输失败或请求失效时返回错误。
pub(super) fn run(
    frame: &Frame,
    job: &Job,
    output: &Output,
    upload: Option<Upload>,
) -> io::Result<Vec<u8>> {
    let mut input = Reader::new(&frame.payload);
    let target = path(&mut input)?;
    let root = input.bytes()?;
    let root = (!root.is_empty())
        .then(|| host_path::native(root))
        .transpose()?;
    let requested = input.u64()?;
    let data = (input.u8()? != 0).then(|| input.bytes()).transpose()?;
    let mut limit = requested.min(256 << 20) as usize;
    let mut tracked = input.has_more();
    let mut version = if tracked && input.u8()? != 0 {
        Some(wire::read_metadata(&mut input)?)
    } else {
        None
    };
    // 仅解析位置的请求在空版本标记后附加一个标记，不传输文件内容。
    let resolve = if tracked && version.is_none() && data.is_none() && input.has_more() {
        input.u8()?
    } else {
        0
    };
    let mut protected = Vec::new();
    if data.is_some() && input.has_more() {
        if input.u8()? != 2 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        tracked = input.u8()? != 0;
        let count = input.u32()?;
        if count > 1024 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        for _ in 0..count {
            let other = path(&mut input)?;
            crate::ensure_local(&other)?;
            protected.push(other);
        }
    }
    input.finish()?;
    if data.is_some() && upload.is_none() {
        limit = limit.min(16 << 20);
    }
    crate::ensure_local(&target)?;
    let cancelled = || job.cancelled.load(Ordering::Relaxed);
    let access = crate::fs::FileAccess {
        root: root.as_deref(),
        limit,
        session: None,
        deadline: job
            .deadline
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(60)),
        cancelled: &cancelled,
    };
    match resolve {
        0 | 1 | 3 => {}
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    }
    if resolve == 3 {
        let (real, metadata) = crate::fs::FileAccess {
            limit: usize::MAX,
            ..access
        }
        .inspect(&target)?;
        return Ok(wire::write_metadata(Writer::default(), &metadata)
            .bytes(&host_path::wire(&real))
            .finish());
    }
    if resolve == 1 {
        return Ok(host_path::wire(&access.resolve_file(&target)?));
    }
    if let Some(mut upload) = upload {
        if !tracked
            || data != Some(&[][..])
            || host_path::native(&upload.path)? != target
            || upload.root != root
        {
            return Err(wire::invalid("invalid checked upload"));
        }
        if upload.remaining != Some(0) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut memory = upload.content.as_slice();
        let (source, length): (&mut dyn Read, u64) = match &mut upload.spilled {
            Some(file) => {
                file.rewind()?;
                let len = file.metadata()?.len();
                (file, len)
            }
            None => (&mut memory, upload.content.len() as u64),
        };
        let length = usize::try_from(length).map_err(|_| io::ErrorKind::FileTooLarge)?;
        access.write_from_checked(&target, source, length, &mut version, &protected)?;
    } else if let Some(data) = data {
        access.write_excluding(&target, data, tracked.then_some(&mut version), &protected)?;
    } else {
        *job.credit.lock().unwrap_or_else(PoisonError::into_inner) = wire::WINDOW;
        access.transfer_inner(
            &target,
            None,
            tracked.then_some(&mut version),
            &[],
            Some(&mut Chunks(output, frame.id, job)),
        )?;
    }
    Ok(version.map_or_else(Vec::new, |metadata| {
        wire::write_metadata(Writer::default(), &metadata).finish()
    }))
}

/// 已失败但尚未收到结束帧或取消帧的保存记录上限，避免异常客户端遗留过多墓碑。
const MAX_FAILED_UPLOADS: usize = 64;

/// 当前连接上正在接收或已应答失败的保存请求。
#[derive(Default)]
pub(super) struct Uploads {
    entries: HashMap<u32, Incoming>,
    failed_order: VecDeque<u32>,
}

impl Uploads {
    pub(super) fn checked(&self, id: u32) -> bool {
        self.entries.get(&id).is_some_and(Incoming::checked)
    }

    pub(super) fn cancel(&mut self, id: u32) {
        if let Some(mut entry) = self.entries.remove(&id) {
            entry.abort();
        }
        self.failed_order.retain(|&fid| fid != id);
    }

    pub(super) fn begin(&mut self, id: u32, payload: &[u8], out: &Output) -> io::Result<()> {
        self.cancel(id);
        let peek_checked = peek_is_checked(payload);
        match Upload::begin(payload) {
            Ok(upload) => {
                self.entries.insert(id, Incoming::Memory(upload));
                Ok(())
            }
            Err(error) => {
                self.insert_failed(id, peek_checked);
                reply(out, id, Err(error))
            }
        }
    }

    pub(super) fn data(&mut self, id: u32, data: Vec<u8>, out: &Output) -> io::Result<()> {
        let Some(entry) = self.entries.remove(&id) else {
            return Ok(());
        };
        let next = entry.push(data, id, out)?;
        if matches!(next, Incoming::Failed { .. }) {
            self.track_failed(id);
        }
        self.entries.insert(id, next);
        Ok(())
    }

    pub(super) fn end(&mut self, id: u32) -> Option<EndUpload> {
        self.failed_order.retain(|&fid| fid != id);
        self.entries.remove(&id).map(Incoming::finish)
    }

    fn insert_failed(&mut self, id: u32, checked: bool) {
        self.track_failed(id);
        self.entries.insert(id, Incoming::Failed { checked });
    }

    fn track_failed(&mut self, id: u32) {
        self.failed_order.retain(|&fid| fid != id);
        while self.failed_order.len() >= MAX_FAILED_UPLOADS {
            if let Some(oldest) = self.failed_order.pop_front()
                && matches!(self.entries.get(&oldest), Some(Incoming::Failed { .. }))
            {
                self.entries.remove(&oldest);
            }
        }
        self.failed_order.push_back(id);
    }
}

fn peek_is_checked(payload: &[u8]) -> bool {
    let mut input = Reader::new(payload);
    input.bytes().is_ok()
        && input.u8().is_ok()
        && input.u8().is_ok()
        && input.has_more()
        && input.u64().is_ok()
}

pub(super) enum EndUpload {
    Ready(Upload),
    AlreadyReplied,
    Failed(io::Error),
}

/// 未知长度的普通保存只在跨过内存额度时启动后台写入。
pub(super) enum Incoming {
    Memory(Upload),
    Spool {
        tx: Option<mpsc::SyncSender<Vec<u8>>>,
        worker: Option<thread::JoinHandle<Option<Upload>>>,
        replied: Arc<AtomicBool>,
        checked: bool,
    },
    Failed {
        checked: bool,
    },
}

impl Incoming {
    pub(super) fn checked(&self) -> bool {
        match self {
            Self::Memory(u) => u.remaining.is_some(),
            Self::Spool { checked, .. } | Self::Failed { checked } => *checked,
        }
    }

    fn abort(&mut self) {
        if let Self::Spool { tx, replied, .. } = self {
            replied.store(true, Ordering::Release);
            drop(tx.take());
        }
    }

    pub(super) fn push(self, data: Vec<u8>, id: u32, out: &Output) -> io::Result<Self> {
        match self {
            Self::Failed { checked } => Ok(Self::Failed { checked }),
            Self::Memory(mut u) => {
                let checked = u.remaining.is_some();
                if u.content.len() + data.len() <= UPLOAD_MAX
                    && u.remaining.is_none_or(|n| n <= UPLOAD_MAX as u64)
                {
                    if let Err(error) = u.accept(data.len()) {
                        reply(out, id, Err(error))?;
                        return Ok(Self::Failed { checked });
                    }
                    u.content.extend_from_slice(&data);
                    if checked {
                        write_frame(out, kind::CHUNK, id, &[])?;
                    }
                    return Ok(Self::Memory(u));
                }
                let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(8);
                let replied = Arc::new(AtomicBool::new(false));
                let worker_replied = Arc::clone(&replied);
                let output = Arc::clone(out);
                let worker = match thread::Builder::new().spawn(move || {
                    for chunk in rx {
                        if let Err(error) = u.append(&chunk, id) {
                            if !worker_replied.swap(true, Ordering::AcqRel) {
                                let _ = reply(&output, id, Err(error));
                            }
                            return None;
                        }
                        if worker_replied.load(Ordering::Acquire)
                            || write_frame(&output, kind::CHUNK, id, &[]).is_err()
                        {
                            break;
                        }
                    }
                    Some(u)
                }) {
                    Ok(worker) => worker,
                    Err(error) => {
                        reply(out, id, Err(error))?;
                        return Ok(Self::Failed { checked });
                    }
                };
                tx.try_send(data).expect("fresh channel has room");
                Ok(Self::Spool {
                    tx: Some(tx),
                    worker: Some(worker),
                    replied,
                    checked,
                })
            }
            Self::Spool {
                tx,
                worker,
                replied,
                checked,
            } => {
                if tx
                    .as_ref()
                    .is_none_or(|sender| sender.try_send(data).is_err())
                {
                    if !replied.swap(true, Ordering::AcqRel) {
                        reply(out, id, Err(io::ErrorKind::BrokenPipe.into()))?;
                    }
                    return Ok(Self::Failed { checked });
                }
                Ok(Self::Spool {
                    tx,
                    worker,
                    replied,
                    checked,
                })
            }
        }
    }

    pub(super) fn finish(self) -> EndUpload {
        match self {
            Self::Memory(u) => EndUpload::Ready(u),
            Self::Failed { .. } => EndUpload::AlreadyReplied,
            Self::Spool {
                mut tx,
                mut worker,
                replied,
                ..
            } => {
                drop(tx.take());
                match worker.take().and_then(|handle| handle.join().ok()) {
                    Some(Some(u)) if !replied.load(Ordering::Acquire) => EndUpload::Ready(u),
                    Some(_) => EndUpload::AlreadyReplied,
                    None => {
                        if replied.swap(true, Ordering::AcqRel) {
                            EndUpload::AlreadyReplied
                        } else {
                            EndUpload::Failed(io::Error::other("upload worker failed"))
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn spill_error_is_returned_instead_of_the_first_ack() {
    let (mut reader, writer) = io::pipe().unwrap();
    let out = Arc::new(Replies {
        writer: Mutex::new(Box::new(writer)),
        waiting: Mutex::new(0),
        idle: Condvar::new(),
    });
    let path = std::env::current_exe().unwrap().join("invalid-child");
    let begin = Writer::default()
        .bytes(&host_path::wire(&path))
        .flag(false)
        .flag(false)
        .u64(UPLOAD_MAX as u64 + 1)
        .finish();
    let upload = Incoming::Memory(Upload::begin(&begin).unwrap());
    let upload = upload.push(vec![1], 7, &out).unwrap();
    drop((upload, out));
    let frame = wire::read_frame(&mut reader).unwrap().unwrap();
    assert_eq!((frame.id, frame.kind), (7, kind::ERROR));
    assert!(wire::read_frame(&mut reader).unwrap().is_none());
}
