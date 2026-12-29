//! 跨文件替换：替换文档或磁盘上的文件，预览替换后的行。

use std::ops::Range;

use winc_core::Lines;
use winc_search::{Pattern, Replacement};

use super::*;

/// 替换文档中 `matches` 列出的匹配（结果列表中仍保留的），作为一次可撤销的修改，返回替换的处数。
///
/// 规则与文件内「替换」相同：支持正则分组引用、`\n` 和 `\t` 转义，只读文档不修改。替换前按文档当前
/// 内容逐处核对，已不再是匹配的（文件在搜索之后被修改）不替换。
///
/// # Errors
///
/// 文档只读时返回原因（显示给用户的文字）。
pub fn replace_in_document(
    doc: &mut Document,
    query: &Query,
    replacement: &str,
    matches: &[LineMatch],
) -> Result<usize, &'static str> {
    let text = doc.text();
    // 起点须仍在原行之内，行变短后旧列号不落到下一行。跨行匹配的结尾可以超出起始行，只需不超出
    // 文档范围；替换前还会核对该范围是否仍是匹配。
    let mut ranges: Vec<(usize, usize)> = matches
        .iter()
        .filter(|m| {
            m.line < text.line_count()
                && m.cols.start <= text.line_len(m.line)
                && text.line_start(m.line) + m.cols.end <= text.end_pos()
        })
        .map(|m| {
            let start = text.line_start(m.line);
            (start + m.cols.start, start + m.cols.end)
        })
        .collect();
    ranges.sort_unstable();
    ranges.dedup();

    in_file_search(query, replacement).replace_ranges(doc, &ranges)
}

/// 替换未打开文件中 `matches` 列出的匹配：读入内容、替换，再原子写回（先写临时文件，再改名），
/// 返回替换的处数。
///
/// 一处都没有替换时不写盘。编码、BOM 和换行符保持原样；含无法解码的字节（文档只读）的文件不修改。
///
/// # Errors
///
/// 无法打开（不存在、没有权限、是二进制文件或超过大小上限）、含无法解码的字节或写入失败时返回原因。
pub fn replace_in_file(
    path: &Path,
    query: &Query,
    replacement: &str,
    matches: &[LineMatch],
) -> Result<usize, String> {
    let mut doc = Document::open(DocumentId(u64::MAX), path.to_path_buf())
        .map_err(|e| Into::<crate::Unsupported>::into(e).to_string())?;
    let count =
        replace_in_document(&mut doc, query, replacement, matches).map_err(str::to_owned)?;

    if count > 0 {
        doc.save().map_err(|e| e.to_string())?;
    }

    Ok(count)
}

/// 同时替换的远端文件数（个）。请求只是各自等待应答，取值限制的是同时留在内存中的文件内容。
const REPLACE_TOGETHER: usize = 4;

/// 依次用 `replace_in_file` 替换 `targets` 中的各个文件，返回各自的结果，顺序相同。
///
/// 其中有远端的文件时同时替换几个：每个文件的读取和保存各要等一次往返。在后台线程上调用。
pub fn replace_in_files(
    targets: &[ReplaceTarget],
    query: &Query,
    replacement: &str,
) -> Vec<Result<usize, String>> {
    let remote = (targets.iter()).any(|target| winc_backend::is_remote(&target.paths[0]));
    let limit = if remote { REPLACE_TOGETHER } else { 1 };
    crate::background::together(targets.len(), limit, |index| {
        let ReplaceTarget { paths, matches } = &targets[index];
        replace_in_file(&paths[0], query, replacement, matches)
    })
}

/// 替换的一个目标：一个真实文件或一份已打开的文档，以及指向它的各个结果。
pub struct ReplaceTarget {
    /// 指向该文件的各个路径，读写时使用第一个。
    pub paths: Vec<PathBuf>,
    /// 各个结果合并后的匹配，按位置排序，不重复。
    pub matches: Vec<LineMatch>,
}

impl ReplaceTarget {
    /// 创建只有一个结果的目标。
    pub fn new(path: PathBuf, matches: Vec<LineMatch>) -> Self {
        Self {
            paths: vec![path],
            matches,
        }
    }

    /// 并入指向同一个文件的另一个结果。
    pub fn merge(&mut self, path: PathBuf, matches: Vec<LineMatch>) {
        self.paths.push(path);
        self.matches.extend(matches);
        let place = |m: &LineMatch| (m.line, m.cols.start, m.cols.end);
        self.matches.sort_by_key(place);
        self.matches.dedup_by_key(|m| place(m));
    }
}

/// 真实文件的标识，经符号链接或硬链接指向同一个文件的路径得到相同的值。
#[derive(PartialEq, Eq, Hash)]
enum RealFile {
    /// 设备和 inode 编号。
    Inode(u64, u64),
    /// 没有 inode 编号时使用规范化后的路径。
    Path(PathBuf),
}

/// 返回各个路径所指真实文件的标识，与 `paths` 一一对应。访问文件系统，在后台线程上调用。
fn real_files(paths: &[&Path]) -> Vec<RealFile> {
    let found = winc_backend::fs::metadata_many(paths);
    (paths.iter().zip(found))
        .map(|(path, found)| match found.ok().and_then(|m| m.unix) {
            Some(unix) => RealFile::Inode(unix.dev, unix.ino),
            None => RealFile::Path(crate::canonical_path(path)),
        })
        .collect()
}

/// 一次替换涉及的未打开文件。之后的替换据此找出指向同一个真实文件、尚未重新搜索的结果。
pub struct ReplacedFiles {
    /// 被替换的各个结果的路径。
    pub paths: Vec<PathBuf>,
    /// 实际写入的真实文件，写完后才有。
    written: OnceLock<HashSet<RealFile>>,
}

impl ReplacedFiles {
    /// 创建对 `paths` 的替换的记录。
    pub fn new(paths: Vec<PathBuf>) -> Self {
        Self {
            paths,
            written: OnceLock::new(),
        }
    }

    /// 记下实际写入的文件 `written`，没有写入时为空。替换结束后在后台线程上调用，之后的替换在等待
    /// 这一步。
    pub fn finish(&self, written: &[&Path]) {
        let _ = (self.written).set(real_files(written).into_iter().collect());
    }

    /// 指向 `file` 的结果 `path` 是否因这次替换而过时。替换尚未结束时等待它结束。
    fn outdates(&self, path: &Path, file: &RealFile) -> bool {
        self.written.wait().contains(file) && !self.paths.iter().any(|known| known == path)
    }
}

/// 把未打开文件的结果按真实文件合并，每个真实文件只替换一次。`open` 是已在文档中替换的文件，
/// 指向它们的结果不再写盘。因 `earlier` 中的替换而过时的结果不替换，其处数随返回值给出。
///
/// 在后台线程上调用，等待 `earlier` 中的替换结束。须在写入其中任何文件之前调用：保存可能更换
/// 文件的 inode。
pub fn replace_targets(
    files: Vec<(PathBuf, Vec<LineMatch>)>,
    open: &[PathBuf],
    earlier: &[Arc<ReplacedFiles>],
) -> (Vec<ReplaceTarget>, usize) {
    for replaced in earlier {
        replaced.written.wait();
    }
    let paths: Vec<&Path> = (open.iter())
        .chain(files.iter().map(|(path, _)| path))
        .map(PathBuf::as_path)
        .collect();
    let mut real = real_files(&paths).into_iter();
    let mut seen: HashMap<RealFile, Option<usize>> = real
        .by_ref()
        .take(open.len())
        .map(|key| (key, None))
        .collect();
    let mut targets: Vec<ReplaceTarget> = Vec::new();
    let mut stale = 0;
    for ((path, matches), key) in files.into_iter().zip(real) {
        if earlier
            .iter()
            .any(|replaced| replaced.outdates(&path, &key))
        {
            stale += matches.len();
            continue;
        }
        match seen.get(&key) {
            Some(Some(index)) => targets[*index].merge(path, matches),
            Some(None) => {}
            None => {
                seen.insert(key, Some(targets.len()));
                targets.push(ReplaceTarget::new(path, matches));
            }
        }
    }
    (targets, stale)
}

/// 返回结果 `others` 中因 `replaced` 的替换而过时的路径。访问文件系统，在后台线程上调用。
pub fn outdated_paths(replaced: &[Arc<ReplacedFiles>], mut others: Vec<PathBuf>) -> Vec<PathBuf> {
    let paths: Vec<&Path> = others.iter().map(PathBuf::as_path).collect();
    let mut real = real_files(&paths).into_iter();
    others.retain(|path| {
        (real.next()).is_some_and(|key| replaced.iter().any(|r| r.outdates(path, &key)))
    });
    others
}

/// 结果列表中显示的「替换后」文本：正则模式下展开分组引用。
///
/// 仅用于显示：在预览文本内原地展开（环视可以看到前后的字符）；展开失败时只按匹配到的那一段展开。
/// 结果与真正替换时（按整行匹配）几乎总是相同。
pub struct ReplacePreview {
    template: PreviewTemplate,
}

/// 预览用的替换模板。
enum PreviewTemplate {
    /// 纯文本模式：按字面替换。
    Literal(String),
    /// 正则模式：已编译的查询和替换模板。
    Regex(Pattern, Replacement),
}

impl ReplacePreview {
    /// 按查询条件准备替换预览：正则查询会先编译表达式并展开替换串里的转义。
    pub fn new(query: &Query, replacement: &str) -> Self {
        let regex = query
            .regex
            .then(|| Pattern::new(&query.text, !query.case_sensitive, false).ok())
            .flatten();
        let template = match regex {
            Some(regex) => {
                let template = Replacement::new(replacement, "\n", &regex);
                PreviewTemplate::Regex(regex, template)
            }
            None => PreviewTemplate::Literal(replacement.to_owned()),
        };

        Self { template }
    }

    /// 返回 `line` 中字节范围 `range` 处的匹配替换之后的文本。
    pub fn apply(&self, line: &str, range: Range<usize>) -> String {
        match &self.template {
            PreviewTemplate::Literal(text) => text.clone(),
            PreviewTemplate::Regex(regex, template) => regex
                .expand_at(line, (range.start, range.end), template)
                .or_else(|| regex.expand_first(line.get(range)?, template))
                .unwrap_or_else(|| template.as_str().to_owned()),
        }
    }
}
