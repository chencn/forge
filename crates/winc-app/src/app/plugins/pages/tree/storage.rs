//! 分块共享子节点和标识索引。局部修改只复制路径经过的块。

use super::*;

const WIDTH: usize = 64;
type Chunk = Arc<Vec<Arc<PageNode>>>;

/// 同一层的节点及其合计用量。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Nodes {
    chunks: Vec<Chunk>,
    len: usize,
    digest: u64,
    pub(super) totals: Totals,
}

impl Hash for Nodes {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.len.hash(state);
        self.digest.hash(state);
    }
}

impl From<Vec<PageNode>> for Nodes {
    fn from(nodes: Vec<PageNode>) -> Self {
        let mut list = Self::default();
        for node in nodes {
            list.push(Arc::new(node));
        }
        list
    }
}

impl std::ops::Index<usize> for Nodes {
    type Output = PageNode;

    fn index(&self, at: usize) -> &PageNode {
        &self.chunks[at / WIDTH][at % WIDTH]
    }
}

impl Nodes {
    pub(super) const EMPTY: Self = Self {
        chunks: Vec::new(),
        len: 0,
        digest: 0,
        totals: Totals {
            nodes: 0,
            controls: 0,
            inputs: 0,
            code_inputs: 0,
            text: 0,
            keyed: 0,
            input_bytes: 0,
            field_chars: 0,
            code_chars: 0,
            blocks: 0,
            cells: 0,
            items: 0,
            animations: 0,
            views: 0,
            bytes: 0,
            metadata: 0,
        },
    };

    /// 节点数。
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// 按文档顺序访问节点。
    pub(crate) fn iter(&self) -> impl Iterator<Item = &PageNode> {
        self.chunks
            .iter()
            .flat_map(|chunk| chunk.iter().map(AsRef::as_ref))
    }

    pub(super) fn shared(&self, at: usize) -> Arc<PageNode> {
        self.chunks[at / WIDTH][at % WIDTH].clone()
    }

    pub(super) fn get(&self, at: usize) -> Option<&PageNode> {
        self.chunks
            .get(at / WIDTH)?
            .get(at % WIDTH)
            .map(AsRef::as_ref)
    }

    /// 将序号计入散列，使同一位置的旧值和新值可以独立移除和加入。
    fn part(at: usize, hash: u64) -> u64 {
        let mut h = DefaultHasher::new();
        (at, hash).hash(&mut h);
        h.finish()
    }

    fn push(&mut self, node: Arc<PageNode>) {
        if self.len.is_multiple_of(WIDTH) {
            self.chunks.push(Arc::default());
        }
        self.digest ^= Self::part(self.len, node.hash);
        self.totals = self.totals.replace(Totals::default(), node.totals);
        Arc::make_mut(&mut self.chunks[self.len / WIDTH]).push(node);
        self.len += 1;
    }

    pub(super) fn change<T>(&mut self, at: usize, edit: impl FnOnce(&mut Arc<PageNode>) -> T) -> T {
        let node = &mut Arc::make_mut(&mut self.chunks[at / WIDTH])[at % WIDTH];
        let (hash, totals) = (node.hash, node.totals);
        let result = edit(node);
        self.digest ^= Self::part(at, hash) ^ Self::part(at, node.hash);
        self.totals = self.totals.replace(totals, node.totals);
        result
    }

    pub(super) fn remove(&mut self, at: usize) -> Arc<PageNode> {
        let old = self.chunks[at / WIDTH][at % WIDTH].clone();
        for pos in at..self.len - 1 {
            let next = self.chunks[(pos + 1) / WIDTH][(pos + 1) % WIDTH].clone();
            self.change(pos, |node| *node = next);
        }
        self.len -= 1;
        let chunk = Arc::make_mut(&mut self.chunks[self.len / WIDTH]);
        if let Some(last) = chunk.pop() {
            self.digest ^= Self::part(self.len, last.hash);
            self.totals = self.totals.replace(last.totals, Totals::default());
        }
        if chunk.is_empty() {
            self.chunks.pop();
        }
        old
    }
}

type Paths = HashMap<Arc<str>, Arc<[u16]>>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Index(HashMap<u8, Arc<Paths>>);

impl Index {
    fn bucket(id: &str) -> u8 {
        let mut hash = DefaultHasher::new();
        id.hash(&mut hash);
        hash.finish() as u8
    }

    pub(super) fn get(&self, id: &str) -> Option<&[u16]> {
        self.0.get(&Self::bucket(id))?.get(id).map(AsRef::as_ref)
    }

    pub(super) fn contains_key(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    pub(super) fn get_mut(&mut self, id: &str) -> Option<&mut [u16]> {
        Arc::make_mut(self.0.get_mut(&Self::bucket(id))?)
            .get_mut(id)
            .map(Arc::make_mut)
    }

    pub(super) fn insert(&mut self, id: Arc<str>, path: Arc<[u16]>) {
        Arc::make_mut(self.0.entry(Self::bucket(&id)).or_default()).insert(id, path);
    }

    pub(super) fn remove(&mut self, id: &str) {
        if let Some(bucket) = self.0.get_mut(&Self::bucket(id)) {
            Arc::make_mut(bucket).remove(id);
        }
    }
}
