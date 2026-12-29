//! 文档快照和图块的本机传输。读取图块只使用创建时保留的文件句柄。

use super::*;
use std::io::Read;
use tempfile::{NamedTempFile, TempDir};
use winc_backend::fs;
use winc_preview::image::Pixels;

use std::sync::atomic::AtomicUsize;

#[derive(Debug)]
pub(in crate::app::plugins::code) struct Reservation(
    Arc<AtomicUsize>,
    usize,
    Option<crate::winc::WindowProxy>,
);
impl Drop for Reservation {
    fn drop(&mut self) {
        self.0.fetch_sub(self.1, Ordering::Relaxed);
        if let Some(proxy) = &self.2 {
            let _ = proxy.send_event(crate::app::UserEvent::ImageReady);
        }
    }
}
impl CodeProcesses {
    /// 输入快照与图块共用额度，发布文件单独计量。
    pub(in crate::app::plugins::code) fn reserve_stage(&self, n: usize) -> Option<Reservation> {
        Reservation::take(self.staging.get_or_init(Default::default), n, None)
    }

    /// 发布文件释放空间后唤醒等待保存的页面。
    pub(in crate::app::plugins::code) fn reserve_output(
        &self,
        proxy: Option<crate::winc::WindowProxy>,
    ) -> Option<Reservation> {
        Reservation::take(self.publication.get_or_init(Default::default), FILE, proxy)
    }
}

impl Reservation {
    fn take(
        used: &Arc<AtomicUsize>,
        bytes: usize,
        proxy: Option<crate::winc::WindowProxy>,
    ) -> Option<Self> {
        if used.fetch_add(bytes, Ordering::Relaxed) + bytes > 512 << 20 {
            used.fetch_sub(bytes, Ordering::Relaxed);
            return None;
        }
        Some(Self(used.clone(), bytes, proxy))
    }
}

/// 已知版本按文件长度预留空间，首次读取按文件上限预留。
pub(in crate::app::plugins::code) fn input_size(
    disk: Option<&crate::app::plugins::pages::DiskVersion>,
) -> usize {
    disk.and_then(|d| {
        d.try_lock()
            .ok()?
            .metadata()
            .map(|v| v.len.min(FILE as u64) as usize)
    })
    .unwrap_or(FILE)
}

/// 远端传输每兆字节另留两秒。
pub(in crate::app::plugins::code) fn allowance(bytes: usize) -> Duration {
    Duration::from_secs(2 * bytes.div_ceil(1 << 20) as u64)
}

#[derive(Debug)]
pub(in crate::app::plugins::code) struct Lease {
    pub version: Option<fs::Metadata>,
    reservation: Option<Reservation>,
    file: NamedTempFile,
    _dir: TempDir,
    bytes: usize,
}

impl Lease {
    /// 在私有目录中准备输入快照或空的输出文件。
    fn new(input: Option<Input>, limit: usize) -> io::Result<Self> {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(PermissionsExt::from_mode(0o700));
        }
        let dir = builder.prefix("winc-view-").tempdir()?;
        let mut file = NamedTempFile::new_in(dir.path())?;
        let mut version = None;
        let bytes = if let Some(input) = input {
            fs::FileAccess {
                root: input.root.as_deref(),
                limit,
                session: input.bound.session.as_ref(),
                deadline: input.deadline,
                cancelled: &|| !input.bound.valid() || input.alive.strong_count() == 0,
            }
            .read_into_checked(&input.path, &mut file, &mut version)?;
            let count = usize::try_from(
                version
                    .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?
                    .len,
            )
            .map_err(|_| io::Error::from(io::ErrorKind::FileTooLarge))?;
            if count > FILE || file.as_file().metadata()?.len() != count as u64 {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            count
        } else {
            0
        };
        Ok(Self {
            file,
            _dir: dir,
            version,
            reservation: None,
            bytes,
        })
    }

    pub fn reserved(input: Option<Input>, mut reservation: Reservation) -> io::Result<Self> {
        let mut lease = Self::new(input, FILE)?;
        if lease.version.is_some() {
            match lease.bytes.cmp(&reservation.1) {
                std::cmp::Ordering::Less => {
                    reservation
                        .0
                        .fetch_sub(reservation.1 - lease.bytes, Ordering::Relaxed);
                    reservation.1 = lease.bytes;
                }
                std::cmp::Ordering::Greater => {
                    let extra = lease.bytes - reservation.1;
                    if reservation.0.fetch_add(extra, Ordering::Relaxed) + extra > 512 << 20 {
                        reservation.0.fetch_sub(extra, Ordering::Relaxed);
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                    reservation.1 = lease.bytes;
                }
                std::cmp::Ordering::Equal => {}
            }
        }
        lease.reservation = Some(reservation);
        Ok(lease)
    }

    pub fn json(&self, token: u64, input: bool) -> Option<Json> {
        let mut fields = vec![
            ("token", number(token)),
            ("path", string(self.file.path().to_str()?)),
            ("remote", Json::Null),
        ];
        if input {
            fields.push(("bytes", number(self.bytes as u64)));
        }
        Some(Json::object(fields))
    }

    pub fn output(&self, token: u64) -> Option<Json> {
        let Json::Object(mut fields) = self.json(token, false)? else {
            return None;
        };
        fields.insert("maxBytes".into(), number(FILE as u64));
        Some(Json::Object(fields))
    }
    pub fn verified(self, result: &Json, token: u64, bytes: usize) -> Option<Verified> {
        if result.get("token") != Some(&number(token))
            || result.get("bytes") != Some(&number(bytes as u64))
        {
            return None;
        }
        let modified = self.valid(bytes)?;
        Some(Verified {
            lease: self,
            bytes,
            modified,
        })
    }
    fn valid(&self, bytes: usize) -> Option<std::time::SystemTime> {
        let file = &self.file;
        let held = file.as_file().metadata().ok()?;
        let path = fs::symlink_metadata(file.path()).ok()?;
        if !path.is_file() || path.len != bytes as u64 || held.len() != path.len {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let id = path.unix?;
            if (held.dev(), held.ino(), held.nlink()) != (id.dev, id.ino, 1) {
                return None;
            }
        }
        held.modified().ok()
    }
    pub fn pixels(self, result: &Json, token: u64, bytes: usize) -> Option<Vec<u8>> {
        let mut input = self.verified(result, token, bytes)?;
        let mut data = vec![0; bytes];
        input.read_exact(&mut data).ok()?;
        input.check().ok()?;
        Some(data)
    }
}

/// 发布前核对同一文件句柄、名称、长度与修改时间。
pub(in crate::app::plugins::code) struct Verified {
    lease: Lease,
    bytes: usize,
    modified: std::time::SystemTime,
}
impl Verified {
    fn check(&self) -> std::io::Result<()> {
        if self.lease.valid(self.bytes) == Some(self.modified) {
            Ok(())
        } else {
            Err(std::io::ErrorKind::InvalidData.into())
        }
    }
}
impl Read for Verified {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.lease.file.read(buf)?;
        if n == 0 {
            self.check()?
        }
        Ok(n)
    }
}

pub(in crate::app::plugins::code) struct Input {
    pub path: PathBuf,
    pub root: Option<PathBuf>,
    pub deadline: Instant,
    pub bound: workspace::Receipt,
    pub alive: std::sync::Weak<()>,
}

fn array<const N: usize>(values: [u32; N]) -> Json {
    Json::Array(values.into_iter().map(|v| number(u64::from(v))).collect())
}

impl Job {
    /// 仅向持有当前节点的进程发送本次请求的文件凭据。
    pub fn request(&self, mount: &Mount, page: &PluginPage) -> Option<String> {
        let mut fields = vec![
            ("view", number(self.view)),
            ("snapshot", number(self.snapshot)),
        ];
        let method = match self.kind {
            Kind::Layout => {
                let input = if let Some(source) = &page.preview {
                    Json::object([
                        ("kind", string("document")),
                        ("document", number(source.doc.0)),
                        ("revision", number(self.revision?)),
                    ])
                } else if let Some(path) = &page.file {
                    let (path, remote) = place::file_fields(Some(path));
                    if path == Json::Null && remote == Json::Null {
                        return None;
                    }
                    Json::object([
                        ("kind", string("file")),
                        ("path", path),
                        ("remote", remote),
                        ("content", self.lease.as_ref()?.json(self.token, true)?),
                    ])
                } else {
                    Json::object([("kind", string("generated"))])
                };
                fields.extend([
                    ("page", string(&page.page)),
                    ("tab", number(page.doc.0)),
                    ("id", string(&mount.id)),
                    ("input", input),
                ]);
                "winc/viewLayout"
            }
            Kind::Edit(..) | Kind::Frame(_) => return None,
            Kind::Objects(i, version, start) => {
                fields.extend([
                    ("version", number(version)),
                    ("kind", string("objects")),
                    ("index", number(i as u64)),
                    ("start", number(start as u64)),
                ]);
                "winc/viewLayer"
            }
            Kind::Revert(snapshot, version) => {
                fields.pop();
                fields.extend([
                    ("snapshot", number(snapshot)),
                    ("page", string(&page.page)),
                    ("tab", number(page.doc.0)),
                    ("version", number(version)),
                    ("content", self.lease.as_ref()?.json(self.token, true)?),
                ]);
                "winc/revert"
            }
            Kind::Vector(index) => {
                fields.extend([("index", number(index as u64)), ("format", string("svg"))]);
                "winc/viewTile"
            }
            Kind::Map(q) => {
                q.fields(&mut fields, mount.live.as_ref()?.doc, self.revision?);
                "winc/viewMap"
            }
            Kind::Tile(d) => {
                fields.extend([
                    ("index", number(d.tile.index as u64)),
                    ("size", array(d.tile.size)),
                    ("rect", array(d.tile.rect)),
                    ("scale", Json::Number(d.scale)),
                    ("devicePixelRatio", Json::Number(f64::from(d.dpr))),
                ]);
                if mount.spec.file {
                    fields.push(("format", string("rgbaFile")));
                    fields.push(("target", self.lease.as_ref()?.json(self.token, false)?));
                } else {
                    fields.push(("format", string("rgbaBase64")))
                }
                "winc/viewTile"
            }
            Kind::Layer(k) => {
                fields.extend([
                    ("index", number(k.index as u64)),
                    ("start", number(k.start as u64)),
                    ("kind", string("text")),
                    ("geometry", Json::Bool(k.geometry)),
                ]);
                "winc/viewLayer"
            }
        };
        Some(self.message(method, fields))
    }

    pub fn message(&self, method: &str, fields: Vec<(&str, Json)>) -> String {
        Json::object([
            ("jsonrpc", string("2.0")),
            ("id", number(self.id)),
            ("method", string(method)),
            ("params", Json::object(fields)),
        ])
        .compact()
    }
}

pub(super) enum Answer {
    Layout(Book),
    Edited(annotations::Change),
    Objects(Arc<Layer>, usize),
    Rejected(String),
    Vector(vector::Page),
    Error(Box<live::Failure>, Option<f64>),
    Map(Box<mapping::Response>),
    Pixels(Pixels),
    /// 画布的新图片，内容没有变化时留空。
    Frame(Option<Pixels>),
    Text(Box<text::Layer>),
}

/// 从 `rgbaFile` 或 `rgbaBase64` 应答读取 `width × height` 像素，校验字节长度。
pub(super) fn read_pixels(
    result: &Json,
    token: u64,
    lease: Option<Lease>,
    file: bool,
    width: u32,
    height: u32,
) -> Option<Pixels> {
    let bytes = usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(4)?;
    let rgba = if file {
        lease?.pixels(result, token, bytes)?
    } else {
        let data = result.get("data")?.as_str()?;
        if data.len() != bytes.div_ceil(3) * 4 {
            return None;
        }
        base64::decode(data)?
    };
    (rgba.len() == bytes).then_some(Pixels {
        width,
        height,
        rgba,
    })
}

pub(super) fn decode(
    body: &str,
    kind: Kind,
    token: u64,
    lease: Option<Lease>,
    spec: DocumentSpec,
    partial: Option<Box<text::Layer>>,
    (pages, context): (usize, Option<annotations::Context>),
) -> Option<Answer> {
    let message = Json::parse(body)?;
    if message.get("jsonrpc")?.as_str()? != "2.0" {
        return None;
    }
    if let Some(error) = message.get("error") {
        if matches!(kind, Kind::Layout)
            || error.get("code").and_then(Json::as_number) == Some(f64::from(host::BUSY))
        {
            return Some(Answer::Error(
                Box::new(live::Failure::read(error)),
                error.get("code").and_then(Json::as_number),
            ));
        }
        return Some(Answer::Rejected(messages::plain(
            error.get("message")?.as_str()?,
            256,
            false,
        )));
    }
    let result = message.get("result")?;
    Some(match kind {
        Kind::Layout | Kind::Revert(..) => Answer::Layout(Book::read(result, &spec)?),
        Kind::Edit(..) | Kind::Objects(..) => {
            if body.len() > LAYER && result.compact().len() > LAYER {
                return None;
            }
            context?.decode(kind, result, pages)?
        }
        Kind::Vector(_) if body.len() <= 1 << 20 => Answer::Vector(vector::Page::parse(result)?),
        Kind::Vector(_) => return None,
        Kind::Frame(shot) => Answer::Frame(shot.read(result, token, lease)?),
        Kind::Map(_) => Answer::Map(Box::new(mapping::Response::read(result)?)),
        Kind::Tile(d) => {
            let tile = d.tile;
            let pixels = read_pixels(result, token, lease, spec.file, tile.rect[2], tile.rect[3])?;
            Answer::Pixels(pixels)
        }
        Kind::Layer(k) => {
            if body.len() > LAYER && result.compact().len() > LAYER {
                return None;
            }
            let mut layer = partial.unwrap_or_default();
            layer.extend(result, k, pages)?;
            Answer::Text(layer)
        }
    })
}

#[cfg(test)]
#[test]
fn truncated_output_cannot_replace_the_open_file() {
    let file = NamedTempFile::new().unwrap();
    fs::write(file.path(), b"original").unwrap();
    let mut version = Some(fs::metadata(file.path()).unwrap());
    let lease = Lease::new(None, FILE).unwrap();
    let reply = Json::object([("token", number(1)), ("bytes", number(4))]);
    lease.file.as_file().set_len(4).unwrap();
    let mut source = lease.verified(&reply, 1, 4).unwrap();
    source.lease.file.as_file().set_len(3).unwrap();
    let access = fs::FileAccess {
        root: None,
        limit: 64,
        session: None,
        deadline: Instant::now() + Duration::from_secs(5),
        cancelled: &|| false,
    };
    assert!(
        access
            .write_from_checked(file.path(), &mut source, 4, &mut version, &[])
            .is_err()
    );
    assert_eq!(fs::read(file.path()).unwrap(), b"original")
}
