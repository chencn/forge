//! 行首按块记录，编辑后只调整后续块的基址。
const BLOCK: usize = 256;

#[derive(Clone, Debug)]
struct Chunk {
    first: usize,
    delta: isize,
    data: Vec<usize>,
}

/// 普通输入框与分块续排共用行号查询。
pub(crate) trait Starts {
    /// 已确定的行数。
    fn count(&self) -> usize;
    /// 指定行的起始偏移。
    fn at(&self, index: usize) -> Option<usize>;
}
impl Starts for Vec<usize> {
    fn count(&self) -> usize {
        self.len()
    }
    fn at(&self, i: usize) -> Option<usize> {
        self.get(i).copied()
    }
}
impl Starts for Rows {
    fn count(&self) -> usize {
        self.len
    }
    fn at(&self, i: usize) -> Option<usize> {
        self.get(i)
    }
}

/// 续排时按块追加行首。
#[derive(Clone, Debug, Default)]
pub(crate) struct Rows {
    chunks: Vec<Chunk>,
    len: usize,
}

impl Rows {
    /// 只保留指定行数。
    pub(crate) fn truncate(&mut self, at: usize) {
        if at >= self.len {
            return;
        }
        let cut = self.chunks.partition_point(|c| c.first < at);
        self.chunks.truncate(cut);
        if let Some(c) = self.chunks.last_mut() {
            c.data.truncate(at - c.first);
        }
        self.len = at;
    }
    /// 块目录与行首数组占用的字节数。
    pub(crate) fn bytes(&self) -> usize {
        self.chunks.capacity() * size_of::<Chunk>()
            + self
                .chunks
                .iter()
                .map(|c| c.data.capacity() * size_of::<usize>())
                .sum::<usize>()
    }
    /// 按行号查询字节位置。
    pub(crate) fn get(&self, i: usize) -> Option<usize> {
        let at = self
            .chunks
            .partition_point(|c| c.first <= i)
            .checked_sub(1)?;
        let c = &self.chunks[at];
        Some(c.data.get(i - c.first)?.wrapping_add_signed(c.delta))
    }
    /// 以块首和块内偏移两次二分定位。
    pub(crate) fn partition_point(&self, mut test: impl FnMut(usize) -> bool) -> usize {
        let at = self
            .chunks
            .partition_point(|c| test(c.data[0].wrapping_add_signed(c.delta)));
        if at == 0 {
            return 0;
        }
        let c = &self.chunks[at - 1];
        c.first
            + c.data
                .partition_point(|p| test(p.wrapping_add_signed(c.delta)))
    }

    /// 追加一个已确定的行首。
    pub(crate) fn push(&mut self, p: usize) {
        if self.chunks.last().is_none_or(|c| c.data.len() == BLOCK) {
            self.chunks.push(Chunk {
                first: self.len,
                delta: 0,
                data: Vec::new(),
            });
        }
        if let Some(c) = self.chunks.last_mut() {
            c.data.push(p.wrapping_add_signed(-c.delta));
            self.len += 1;
        }
    }
    /// 只拆分编辑边界所在的块。
    pub(crate) fn split(&mut self, at: usize, delta: isize) -> Self {
        if at >= self.len {
            return Self::default();
        }
        let cut = self.chunks.partition_point(|c| c.first < at);
        let mut chunks = self.chunks.split_off(cut);
        if let Some(last) = self.chunks.last_mut()
            && last.first + last.data.len() > at
        {
            chunks.insert(
                0,
                Chunk {
                    first: at,
                    delta: last.delta,
                    data: last.data.split_off(at - last.first),
                },
            );
        }
        for c in &mut chunks {
            c.first -= at;
            c.delta += delta;
        }
        let len = self.len - at;
        self.len = at;
        Self { len, chunks }
    }
    /// 断行重合后接回旧块，合并相邻的小块。
    pub(crate) fn join(&mut self, mut tail: Self, skip: usize) {
        if skip > 0 {
            tail = tail.split(skip, 0);
        }
        if let (Some(last), Some(first)) = (self.chunks.last(), tail.chunks.first())
            && last.data.len() + first.data.len() <= BLOCK
        {
            let first = tail.chunks.remove(0);
            let base = self.len;
            for p in first.data {
                self.push(p.wrapping_add_signed(first.delta));
            }
            self.len = base;
        }
        for c in &mut tail.chunks {
            c.first += self.len;
        }
        self.chunks.append(&mut tail.chunks);
        self.len += tail.len;
    }
}
