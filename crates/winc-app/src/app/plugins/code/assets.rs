//! 插件用 `winc/putImage` 事先送来的图片：每个进程一份，进程停止时随之清空，总量有上限，
//! 页面中的图片节点按键引用。

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

use winc_config::Json;

use super::messages::{Inbound, Reason};
use super::nodes::{decode, image_mime, valid_key};
use super::*;
use crate::app::plugins::pages::{Blob, MAX_IMAGE, MAX_SVG, PageNode, PageTree};

/// 一个进程的图片字节数上限（64 MiB），超过时先清除没有页面引用的，仍放不下就拒绝。
pub(super) const MAX_ASSETS: usize = 64 << 20;

/// 每个进程最多保留的图片条目数，也是一次清理最多检查的条目数。
pub(super) const MAX_ENTRIES: usize = 4096;

/// 两份名称、索引条目、共享计数和索引预留空间。
fn overhead(name: &str) -> usize {
    2 * name.len() + 256
}

/// 已经用过的内容版本号，全窗口唯一：进程重新启动后新的图片库也不会与旧的版本号相同。
static REVISIONS: AtomicU64 = AtomicU64::new(0);

/// 返回一个新的版本号。
fn next_revision() -> u64 {
    REVISIONS.fetch_add(1, Ordering::Relaxed) + 1
}

/// 图片库中的一张图片。
#[derive(Debug)]
struct Entry {
    blob: Blob,
    /// 放入的先后，值小的先放入。
    stamp: u64,
}

/// 图片放不下：总量超过上限，且没有可以清除的图片。
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Refused;

/// 一个插件进程送来的图片，键为插件起的名字。
#[derive(Debug)]
pub(in crate::app::plugins) struct Assets {
    entries: HashMap<String, Entry>,
    /// 全部图片的字节数。
    bytes: usize,
    /// 已放入的图片数，用作放入的先后。
    clock: u64,
    /// 内容变化时更换的版本号，布局据此判断图片节点是否要重排。
    revision: u64,
}

impl Default for Assets {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            clock: 0,
            revision: next_revision(),
        }
    }
}

impl Assets {
    fn frozen(&mut self, trees: impl Iterator<Item = Arc<PageTree>>, mut room: usize) -> Self {
        let mut usage = Usage::default();
        let mut seen = std::collections::HashSet::new();
        let trees: Vec<_> = trees.filter(|t| seen.insert(t.revision)).collect();
        for tree in &trees {
            usage.change(tree, true);
        }
        while !usage.advance(&mut 0) {}
        let mut frozen = Self::default();
        for name in usage.counts.keys() {
            if let Some((name, entry)) = self.entries.remove_entry(name.as_ref()) {
                let size = overhead(&name) + entry.blob.bytes.len();
                self.bytes -= size;
                if size <= room {
                    room -= size;
                    frozen.bytes += size;
                    frozen.entries.insert(name, entry);
                }
            }
        }
        frozen
    }

    /// 键为 `key` 的图片。
    pub(in crate::app::plugins) fn get(&self, key: &str) -> Option<&Blob> {
        self.entries.get(key).map(|entry| &entry.blob)
    }

    /// 图片库之外还能容纳的内嵌图片字节数。
    pub(super) fn available(&self) -> usize {
        MAX_ASSETS.saturating_sub(self.bytes)
    }

    /// 条目占用的总字节数。
    pub(in crate::app::plugins) fn bytes(&self) -> usize {
        self.bytes
    }

    /// 图片库的内容版本。
    pub(in crate::app::plugins) fn revision(&self) -> u64 {
        self.revision
    }

    /// 放入键为 `key` 的图片 `blob`，同名的旧图片被替换。
    ///
    /// 放入后总量超过上限时，按放入的先后清除没有被引用的图片。
    ///
    /// # Errors
    ///
    /// 清除之后仍然放不下时拒绝，图片库不变。
    pub(super) fn put(
        &mut self,
        key: &str,
        blob: Blob,
        inline: usize,
        usage: &mut Usage,
    ) -> Result<(), Refused> {
        let need = blob.bytes.len() + overhead(key);
        let old = self
            .get(key)
            .map_or(0, |image| image.bytes.len() + overhead(key));
        let mut total = self.bytes - old + inline + need;
        let mut count = self.entries.len() + usize::from(old == 0);
        if total > MAX_ASSETS || count > MAX_ENTRIES {
            usage.sync(self);
            // 同名替换已扣除旧图，不能再将它计入可回收空间。
            let reclaim = usage.unused
                - if usage.counts.contains_key(key) {
                    0
                } else {
                    old
                };
            if total > MAX_ASSETS + reclaim || (count > MAX_ENTRIES && reclaim == 0) {
                return Err(Refused);
            }
        }
        if old != 0 {
            usage.remove(key);
        }
        // 已核对可回收空间，按写入顺序直接移除，整次写入只更新一次版本号。
        while total > MAX_ASSETS || count > MAX_ENTRIES {
            let (_, name) = usage.order.pop_first().expect("已核对可回收的图片");
            self.entries.remove(name.as_ref());
            let (_, size) = usage.stamps.remove(&name).expect("图片索引与图片库同步");
            usage.unused -= size;
            total -= size;
            count -= 1;
        }
        self.clock += 1;
        let entry = Entry {
            blob,
            stamp: self.clock,
        };
        self.bytes = total - inline;
        self.entries.insert(key.to_owned(), entry);
        if usage.revision == self.revision {
            usage.insert(key, self.clock, need);
            self.revision = next_revision();
            usage.revision = self.revision;
        } else {
            self.revision = next_revision();
        }
        Ok(())
    }

    /// 去掉键为 `key` 的图片。
    fn remove(&mut self, key: &str, usage: &mut Usage) {
        if let Some(entry) = self.entries.remove(key) {
            usage.remove(key);
            self.bytes -= entry.blob.bytes.len() + overhead(key);
            let synced = usage.revision == self.revision;
            self.revision = next_revision();
            if synced {
                usage.revision = self.revision;
            }
        }
    }
}

/// 在后台筛选脱离进程的页面仍引用的图片。
#[derive(Debug)]
pub(in crate::app::plugins) struct Freezing {
    docs: Vec<DocumentId>,
    result: Arc<std::sync::OnceLock<Assets>>,
}

impl Freezing {
    pub(super) fn start(
        mut assets: Assets,
        pages: &super::super::pages::PluginPages,
        plugin: &str,
        proxy: Option<crate::winc::WindowProxy>,
    ) -> Self {
        let (docs, trees): (Vec<_>, Vec<_>) = pages
            .of_plugin(plugin)
            .filter(|p| {
                p.detached()
                    && p.frozen.is_none()
                    && !pages.freezing.iter().any(|f| f.docs.contains(&p.doc))
            })
            .filter_map(|p| match &p.state {
                PageState::Ready(t) if t.has_keys() => Some((p.doc, t.clone())),
                _ => None,
            })
            .unzip();
        let result = Arc::new(std::sync::OnceLock::new());
        let out = result.clone();
        let room = pages.field_room() * 4;
        winc_editor::background::spawn(move || {
            let _ = out.set(assets.frozen(trees.into_iter(), room));
            drop(out);
            if let Some(proxy) = proxy {
                let _ = proxy.send_event(crate::app::UserEvent::ImageReady);
            }
        });
        Self { docs, result }
    }
}

impl App {
    pub(super) fn finish_frozen_assets(&mut self) {
        let Some(pages) = self.plugins.as_mut().map(|p| &mut p.pages) else {
            return;
        };
        let mut changed = false;
        while let Some(i) = pages
            .freezing
            .iter()
            .position(|f| Arc::strong_count(&f.result) == 1)
        {
            let task = pages.freezing.swap_remove(i);
            let Some(mut assets) = Arc::into_inner(task.result).and_then(|r| r.into_inner()) else {
                continue;
            };
            let mut room = pages.field_room() * 4;
            if assets.bytes > room {
                assets.bytes = 0;
                assets.entries.retain(|name, entry| {
                    let n = overhead(name) + entry.blob.bytes.len();
                    if n > room {
                        return false;
                    }
                    assets.bytes += n;
                    room -= n;
                    true
                });
            }
            let assets = Arc::new(assets);
            for doc in task.docs {
                if pages
                    .get(doc)
                    .is_some_and(|p| p.detached() && p.frozen.is_none())
                {
                    pages.freeze(doc, assets.clone());
                }
            }
            changed = true;
        }
        if changed {
            self.request_redraw();
        }
    }
}

/// 读取 `winc/putImage` 的参数：`key`，以及 `mime` 和 `data`（base64）。`data` 为 `null` 时
/// 删除这个键的图片。
///
/// # Errors
///
/// 参数不完整、编码无效或图片过大时返回原因。
pub(super) fn put_image(params: &Json) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/putImage",
        field,
    };
    let key = (params.get("key").and_then(Json::as_str))
        .filter(|key| valid_key(key))
        .ok_or_else(|| bad("key"))?;
    let key = key.to_owned();
    let data = match params.get("data") {
        Some(Json::Null) => return Ok(Inbound::PutImage { key, blob: None }),
        Some(Json::String(data)) => data,
        _ => return Err(bad("data")),
    };
    let mime = params.get("mime").and_then(Json::as_str);
    let mime = mime.and_then(image_mime).ok_or_else(|| bad("mime"))?;
    let limit = if mime == "image/svg+xml" {
        MAX_SVG
    } else {
        MAX_IMAGE
    };
    let length = data.trim_end_matches('=').len() * 3 / 4;
    if length > limit {
        return Err(Reason::ImageTooLarge { length, limit });
    }
    let blob = decode(data, mime).ok_or_else(|| bad("data"))?;
    Ok(Inbound::PutImage {
        key,
        blob: Some(blob),
    })
}

type NameGroup = Arc<[Arc<str>]>;

/// 只在引用数跨过零时调整清理顺序，未入库的名称也参与计数。
#[derive(Debug, Default)]
pub(in crate::app::plugins) struct Usage {
    counts: HashMap<Arc<str>, usize>,
    stamps: HashMap<Arc<str>, (u64, usize)>,
    unused: usize,
    order: BTreeMap<u64, Arc<str>>,
    groups: HashMap<usize, usize>,
    pending: VecDeque<(NameGroup, bool)>,
    offset: usize,
    revision: u64,
}

impl Usage {
    fn sync(&mut self, assets: &Assets) {
        if self.revision != assets.revision {
            self.order.clear();
            self.stamps.clear();
            self.unused = 0;
            for (name, entry) in &assets.entries {
                self.insert(name, entry.stamp, entry.blob.bytes.len() + overhead(name));
            }
            self.revision = assets.revision;
        }
    }

    fn insert(&mut self, name: &str, stamp: u64, bytes: usize) {
        let key: Arc<str> = Arc::from(name);
        if !self.counts.contains_key(name) {
            self.order.insert(stamp, key.clone());
            self.unused += bytes;
        }
        self.stamps.insert(key, (stamp, bytes));
    }

    fn remove(&mut self, key: &str) {
        if let Some((stamp, bytes)) = self.stamps.remove(key)
            && self.order.remove(&stamp).is_some()
        {
            self.unused -= bytes;
        }
    }

    /// 整页切换时只访问含图片名称的分支。
    pub(in crate::app::plugins) fn change(&mut self, tree: &PageTree, add: bool) {
        if tree.has_keys() {
            for node in tree.roots.iter() {
                self.visit(node, add);
            }
        }
    }

    /// 同一组名称只在首次引用和最后释放时更新计数。
    pub(in crate::app::plugins) fn visit(&mut self, node: &PageNode, add: bool) {
        if !node.named_images() {
            return;
        }
        for child in node.children().iter() {
            self.visit(child, add);
        }
        if node.names.is_empty() {
            return;
        }
        let group = node.names.as_ptr() as usize;
        if add {
            let n = self.groups.entry(group).or_default();
            *n += 1;
            if *n != 1 {
                return;
            }
        } else {
            let Some(n) = self.groups.get_mut(&group) else {
                return;
            };
            *n -= 1;
            if *n != 0 {
                return;
            }
            self.groups.remove(&group);
        }
        self.pending.push_back((node.names.clone(), add));
    }

    /// 整组名称按顺序分批增减，完成前不允许下一条消息修改图片库。
    pub(in crate::app::plugins) fn advance(&mut self, spent: &mut usize) -> bool {
        use crate::app::plugins::pages::MAX_NODES;
        while let Some((names, add)) = self.pending.front() {
            if *spent >= MAX_NODES {
                return false;
            }
            *spent += 1;
            let name = &names[self.offset];
            if *add {
                let count = self.counts.entry(name.clone()).or_default();
                *count += 1;
                if *count == 1
                    && let Some((stamp, bytes)) = self.stamps.get(name)
                {
                    self.order.remove(stamp);
                    self.unused -= bytes;
                }
            } else if let Some(count) = self.counts.get_mut(name) {
                *count -= 1;
                if *count == 0 {
                    self.counts.remove(name);
                    if let Some(&(stamp, bytes)) = self.stamps.get(name) {
                        self.unused += bytes;
                        self.order.insert(stamp, name.clone());
                    }
                }
            }
            self.offset += 1;
            if self.offset == names.len() {
                self.pending.pop_front();
                self.offset = 0;
            }
        }
        true
    }
}

impl App {
    /// 处理插件 `plugin` 的 `winc/putImage`：放入或删除键为 `key` 的图片。放不下时写入输出
    /// 记录。
    pub(super) fn code_put_image(&mut self, plugin: &str, key: &str, mut blob: Option<Blob>) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let (pages, code) = (&mut plugins.pages, &mut plugins.code);
        // 重复上传和删除不存在的键无需检查其他进程，也无需修改引用索引。
        if code.running.get(plugin).and_then(|p| p.assets.get(key)) == blob.as_ref() {
            return;
        }
        // 复用同名图片的只读字节。散列只用于筛选，各进程仍单独计费和替换。
        if code.running.len() > 1
            && let Some(image) = &mut blob
            && let Some(stored) = code
                .running
                .iter()
                .filter(|(id, _)| id.as_str() != plugin)
                .filter_map(|(_, p)| p.assets.get(key))
                .find(|other| *other == image)
            && stored.bytes == image.bytes
        {
            image.bytes = stored.bytes.clone();
        }
        let Some(process) = code.running.get_mut(plugin) else {
            return;
        };
        let inline = pages.retained_bytes(plugin);
        let usage = pages.asset_usage(plugin);
        let refused = match blob {
            None => {
                process.assets.remove(key, usage);
                false
            }
            Some(blob) => process.assets.put(key, blob, inline, usage).is_err(),
        };
        if refused {
            let text = t!("plugin-log-code-image-refused", key = key);
            self.code_log(plugin, &text);
        } else if usage.counts.contains_key(key) {
            self.request_redraw();
        }
    }
}

impl CodeProcesses {
    /// 已脱离进程的页面只使用退出时保留的图片。
    pub(in crate::app::plugins) fn page_assets<'a>(
        &'a self,
        page: &'a pages::PluginPage,
    ) -> Option<&'a Assets> {
        if page.detached() {
            return page.frozen.as_deref();
        }
        Some(&self.running.get(&page.plugin)?.assets)
    }
}

impl App {
    fn page_assets(&self, doc: DocumentId) -> Option<&Assets> {
        let plugins = self.plugins.as_ref()?;
        plugins.code.page_assets(plugins.pages.get(doc)?)
    }

    /// 标签所属进程的图片。
    pub(crate) fn page_asset(&self, doc: DocumentId, key: &str) -> Option<&Blob> {
        self.page_assets(doc)?.get(key)
    }

    /// 标签所属图片库的版本号。
    pub(crate) fn page_assets_revision(&self, doc: DocumentId) -> u64 {
        self.page_assets(doc).map_or(0, Assets::revision)
    }
}
