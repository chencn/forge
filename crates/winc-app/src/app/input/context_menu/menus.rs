//! 各个菜单有哪些项：状态栏、文件树、标签、编辑区、终端、差异、日志、提交视图、项目、格式化工具。

use winc_editor::Encoding;
use winc_i18n::t;

use super::BlockOp;
use super::*;
use crate::app::App;
use crate::app::preview::markdown::drag::{
    Element, InsertSide, MoveDir, can_insert, can_move_markdown_block,
};
use crate::app::preview::markdown::{BlockTarget, CALLOUT_ALERTS};

/// 返回块把手菜单的菜单项：
/// 顶部横排快捷转换网格 ｜ 转换为提示块子菜单 ｜ 剪切、复制、粘贴、删除 ｜ 上移、下移 ｜
/// 在上方 / 下方插入块。
///
/// 转换按钮的显示与隐藏按块的类型决定（见 `block_menu::turn_options`）。
/// 「粘贴」在剪贴板为空时置灰，上移、下移与插入块在不可操作时置灰。
pub fn block_menu(app: &mut App, element: Element) -> Vec<MenuEntry> {
    use MenuCommand::MarkdownBlock;
    use MenuEntry::{Grid, Item, Separator, Submenu};

    let item = |op, enabled| Item(MarkdownBlock(op), enabled);
    let mut menu = Vec::new();
    let (quick, callout) = app.markdown_block_turn_options(element);
    if !quick.is_empty() {
        let cells = quick
            .into_iter()
            .map(|target| MarkdownBlock(BlockOp::Convert(target)))
            .collect();
        menu.push(Grid(cells));
        menu.push(Separator);
    }
    if callout {
        let items = CALLOUT_ALERTS
            .into_iter()
            .map(|alert| item(BlockOp::Convert(BlockTarget::Callout(alert)), true))
            .collect();
        menu.push(Submenu(t!("menu-md-block-callout").to_owned(), items));
        menu.push(Separator);
    }
    menu.extend([
        item(BlockOp::Cut, true),
        item(BlockOp::Copy, true),
        item(
            BlockOp::Paste,
            app.clipboard_text()
                .is_some_and(|text| !text.trim().is_empty()),
        ),
        item(BlockOp::Delete, true),
        Separator,
        item(
            BlockOp::MoveUp,
            can_move_markdown_block(app, element, MoveDir::Up),
        ),
        item(
            BlockOp::MoveDown,
            can_move_markdown_block(app, element, MoveDir::Down),
        ),
        Separator,
        item(
            BlockOp::InsertAbove,
            can_insert(app, element, InsertSide::Above),
        ),
        item(
            BlockOp::InsertBelow,
            can_insert(app, element, InsertSide::Below),
        ),
    ]);
    menu
}

/// 返回插件设置页「添加插件」按钮的菜单项。
pub(super) fn install_plugin_menu_entries() -> Vec<MenuEntry> {
    use MenuCommand::{
        InstallPluginGit, NewCodePlugin, NewPlugin, OpenPluginsFolder, PickDevelopmentPluginFolder,
        PickPluginArchive, PickPluginFolder,
    };
    use MenuEntry::{Item, Separator};

    vec![
        Item(InstallPluginGit, true),
        Item(PickPluginFolder, true),
        Item(PickPluginArchive, true),
        Separator,
        Item(PickDevelopmentPluginFolder, true),
        Item(NewPlugin, true),
        Item(NewCodePlugin, true),
        Separator,
        Item(OpenPluginsFolder, true),
    ]
}

/// 返回预览菜单顶部的链接复制项、本地文件快捷项及分隔线。
pub(super) fn markdown_link_menu(
    link: Option<&MarkdownMenuLink>,
    file_entries: Vec<MenuEntry>,
) -> Vec<MenuEntry> {
    use MenuCommand::{CopyLinkText, CopyLinkUrl};
    use MenuEntry::{Item, Separator};

    let Some(link) = link else {
        return Vec::new();
    };
    let mut entries = vec![Item(CopyLinkText, !link.text.trim().is_empty())];
    if link.url.is_some() {
        entries.push(Item(CopyLinkUrl, true));
    }
    if !file_entries.is_empty() {
        entries.push(Separator);
        entries.extend(file_entries);
    }
    entries.push(Separator);
    entries
}

/// 返回指向本地/工作区文件的链接右键菜单项（复制路径、默认应用打开、文件管理器显示、文件树显示）。
pub(super) fn local_file_link_entries(
    exists: bool,
    remote: bool,
    in_workspace: bool,
) -> Vec<MenuEntry> {
    use MenuCommand::{CopyPath, CopyRelativePath, OpenWithDefaultApp, Reveal, RevealInTree};
    use MenuEntry::Item;

    let mut entries = vec![Item(CopyPath, true)];
    if in_workspace {
        entries.push(Item(CopyRelativePath, true));
    }
    if !remote {
        entries.push(Item(OpenWithDefaultApp, exists));
        entries.push(Item(Reveal, exists));
    }
    if in_workspace {
        entries.push(Item(RevealInTree, exists));
    }
    entries
}

/// 返回状态栏缩进菜单的菜单项：使用空格还是 Tab、宽度（子菜单，`size_title` 为其标题）、
/// 转换已有的缩进、从内容中重新检测。
///
/// `editable` 为 `false`（只读的文件）时不能转换。
pub fn indent_menu(size_title: &str, editable: bool) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator, Submenu};

    let sizes = INDENT_SIZES.map(|n| Item(IndentSize(n), true)).collect();
    vec![
        Item(IndentUsingSpaces, true),
        Item(IndentUsingTabs, true),
        Separator,
        Submenu(size_title.to_owned(), sizes),
        Separator,
        Item(ConvertToSpaces, editable),
        Item(ConvertToTabs, editable),
        Separator,
        Item(DetectIndentation, true),
    ]
}

/// 返回状态栏编码菜单的菜单项：两个子菜单「通过编码重新打开」「通过编码保存」，内容是各种编码；
/// 「Unicode 转义」只在 `properties` 为真（`.properties` 文件）时列出。
///
/// `reopen` 返回能否按某种编码重新打开，`hex` 表示能否改按十六进制查看，`save` 返回能否改用
/// 某种编码保存。
pub fn encoding_menu(
    properties: bool,
    reopen: impl Fn(Encoding) -> bool,
    hex: bool,
    save: impl Fn(Encoding) -> bool,
) -> Vec<MenuEntry> {
    use MenuCommand::{ReopenEncoding, ReopenHex, SaveEncoding};
    use MenuEntry::{Item, Separator, Submenu};

    let listed = || {
        (CHOICES.iter().enumerate()).filter(move |(_, (encoding, _))| {
            properties || !matches!(encoding, Encoding::UnicodeEscapes { .. })
        })
    };
    let reopen = listed()
        .map(|(i, &(encoding, _))| Item(ReopenEncoding(i), reopen(encoding)))
        .chain([Separator, Item(ReopenHex, hex)]);
    let save = listed().map(|(i, &(encoding, _))| Item(SaveEncoding(i), save(encoding)));
    vec![
        Submenu(t!("menu-reopen-with-encoding").to_owned(), reopen.collect()),
        Submenu(t!("menu-save-with-encoding").to_owned(), save.collect()),
    ]
}

/// 返回状态栏行尾菜单的菜单项：LF、CRLF（文件当前是 CR 时还有 CR）。
///
/// `editable` 为 `false`（只读的文件）时不能更换。
pub fn line_ending_menu(current: LineEnding, editable: bool) -> Vec<MenuEntry> {
    LINE_ENDINGS
        .into_iter()
        .filter(|&eol| eol != LineEnding::Cr || current == LineEnding::Cr)
        .map(|eol| MenuEntry::Item(MenuCommand::LineEnding(eol), editable))
        .collect()
}

/// 返回状态栏只读菜单的菜单项。
///
/// `own` 表示文档自身已设为只读；`all` 表示窗口的全部文档已设为只读，此时文档自身的一项禁用。
pub fn read_only_menu(own: bool, all: bool) -> Vec<MenuEntry> {
    vec![
        MenuEntry::Item(MenuCommand::ReadOnly(!own), !all),
        MenuEntry::Item(MenuCommand::ReadOnlyAll(!all), true),
    ]
}

/// 返回「快捷键」页中一行的菜单项：`has_keys` 表示命令现在有快捷键，`customized` 表示改过。
pub fn shortcut_menu(has_keys: bool, customized: bool) -> Vec<MenuEntry> {
    vec![
        MenuEntry::Item(MenuCommand::ShortcutChange, true),
        MenuEntry::Item(MenuCommand::ShortcutAdd, has_keys),
        MenuEntry::Item(MenuCommand::ShortcutRemove, has_keys),
        MenuEntry::Separator,
        MenuEntry::Item(MenuCommand::ShortcutReset, customized),
    ]
}

/// 返回「键位方案」菜单的菜单项：各方案，从本机找到的 `sources` 处编辑器导入，以及恢复全部
/// 默认（`customized` 表示改过快捷键，否则不可选）。
pub fn keymap_menu(sources: usize, customized: bool) -> Vec<MenuEntry> {
    let mut entries: Vec<MenuEntry> = (winc_keymap::Preset::ALL.into_iter())
        .map(|preset| MenuEntry::Item(MenuCommand::KeymapPreset(preset), true))
        .collect();
    entries.push(MenuEntry::Separator);
    if sources > 0 {
        entries.extend((0..sources).map(|i| MenuEntry::Item(MenuCommand::ImportKeymap(i), true)));
    }
    entries.push(MenuEntry::Item(MenuCommand::ImportKeymapFile, true));
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::Item(MenuCommand::ResetAllShortcuts, customized));
    entries
}

/// 返回状态栏语言菜单的菜单项：`searchable` 为真时第一项是「搜索语言…」（打开可输入过滤的语言
/// 选择面板），有文件名（`named`）时列出按文件名识别，然后是纯文本和最近选择的语言 `recent`
/// （语言的标识，最近的在前），其余语言按名字排序，不重复列出。
pub fn document_language_menu(
    all: &[&winc_syntax::Language],
    named: bool,
    recent: &[String],
    searchable: bool,
) -> Vec<MenuEntry> {
    use MenuEntry::{Item, Separator};

    let mut languages = by_name(all);
    let mut menu = Vec::new();
    if searchable {
        menu.push(Item(MenuCommand::SearchLanguage, true));
    }
    if named {
        menu.push(Item(MenuCommand::DetectLanguage, true));
    }
    if !menu.is_empty() {
        menu.push(Separator);
    }
    menu.push(Item(MenuCommand::UsePlainText, true));
    let leading = menu.len();
    for id in recent {
        if let Some(at) = languages.iter().position(|(_, l)| l.id == id.as_str()) {
            menu.push(Item(MenuCommand::UseLanguage(languages.remove(at).0), true));
        }
    }
    if menu.len() > leading {
        menu.push(Separator);
    }
    menu.extend((languages.into_iter()).map(|(i, _)| Item(MenuCommand::UseLanguage(i), true)));
    menu
}

/// 去掉 `menu` 中只能在本机执行的项，并合并因此相邻的分隔线。
///
/// 远端主机上的文件无法交给本机的文件管理器和默认应用，除非它所在的目录挂载在本机（`mounted`，
/// 见配置项 `remote.localFolders`），此时作用于本机上的那一份；`terminal` 为 `false`（终端模块
/// 关闭）时「在终端中打开」只能启动本机的终端程序，同样去掉。
pub fn without_local_only(menu: Vec<MenuEntry>, terminal: bool, mounted: bool) -> Vec<MenuEntry> {
    use MenuCommand::{LocationReveal, OpenInTerminal, OpenWithDefaultApp, Reveal};

    let mut kept: Vec<MenuEntry> = Vec::with_capacity(menu.len());
    for entry in menu {
        let dropped = match &entry {
            MenuEntry::Item(OpenWithDefaultApp | Reveal | LocationReveal, _) => !mounted,
            MenuEntry::Item(OpenInTerminal, _) => !terminal,
            MenuEntry::Separator => matches!(kept.last(), None | Some(MenuEntry::Separator)),
            _ => false,
        };
        if !dropped {
            kept.push(entry);
        }
    }
    if matches!(kept.last(), Some(MenuEntry::Separator)) {
        kept.pop();
    }
    kept
}

/// 返回文件树菜单的菜单项。
///
/// `kind` 是右键点中的那一项的类型，`None` 表示空白处（根目录）：根目录不能改名、删除，
/// 也没有相对路径。「在目录中查找」只对目录和根目录出现。`remote` 表示这一项在远端主机上，
/// 此时可以下载到本机；`image` 表示这一项是图片文件，此时可以复制图片。
pub fn tree_menu(
    kind: Option<EntryKind>,
    can_paste: bool,
    remote: bool,
    image: bool,
) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};

    let mut menu = vec![Item(NewFile, true), Item(NewFolder, true), Separator];
    if kind.is_some() {
        menu.push(Item(OpenInNewWindow, true));
    }
    menu.extend([Item(OpenWithDefaultApp, true), Item(Reveal, true)]);
    menu.push(Item(OpenInTerminal, true));
    if kind != Some(EntryKind::File) {
        menu.push(Item(FindInFolder, true));
    }
    // 空白处的菜单针对整棵树。
    if kind.is_none() {
        menu.push(Item(TreeFilter, true));
        menu.push(MenuEntry::Submenu(
            t!("menu-tree-sort-order").to_owned(),
            (0..winc_config::TreeSortOrder::ALL.len())
                .map(|i| Item(TreeSortOrder(i), true))
                .collect(),
        ));
    }
    menu.push(Separator);
    if kind.is_some() {
        menu.extend([Item(Cut, true), Item(Copy, true)]);
    }
    if image && kind == Some(EntryKind::File) {
        menu.push(Item(CopyImage, true));
    }
    menu.push(Item(Paste, can_paste));
    if remote && kind.is_some() {
        menu.push(Item(Download, true));
    }
    menu.push(Separator);
    menu.push(Item(CopyPath, true));
    if kind.is_some() {
        menu.extend([Item(CopyRelativePath, true), Item(CopyFileName, true)]);
        menu.push(Item(CopyAsPrompt, true));
        menu.extend([Separator, Item(Rename, true), Item(Delete, true)]);
    }
    menu
}

/// 返回提交视图中仓库标题行的菜单项，同文件树中目录的这几项：在文件管理器中显示、在终端中
/// 打开、复制路径，以及 `relative`（仓库不是打开的目录本身，有相对路径）时的复制相对路径。
pub fn repository_menu(relative: bool) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};

    let mut menu = vec![
        Item(GitPull, true),
        Item(GitFetch, true),
        Item(GitPush, true),
        Separator,
        Item(GitAction(Action::GitShowLog), true),
        Item(CompareWithBranch, true),
        Separator,
        Item(OpenInNewWindow, true),
        Item(Reveal, true),
        Item(OpenInTerminal, true),
        Separator,
        Item(CopyPath, true),
    ];
    if relative {
        menu.push(Item(CopyRelativePath, true));
    }
    menu
}

/// 返回文件树里选中了多项、右键点在其中一项上时的菜单项：打开（`files`：选中的文件数，没有
/// 文件时灰显）、比较所选文件（正好两个文件时才有）、剪切、复制、复制路径、复制相对路径和删除，
/// 都作用于选中的各项。
///
/// 新建、改名等在多项选择下没有意义的项不出现。`remote` 表示选中的各项在远端主机上，此时
/// 可以下载到本机。
pub fn tree_selection_menu(files: usize, remote: bool) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};

    let mut menu = vec![Item(OpenFiles, files > 0)];
    if files == 2 {
        menu.push(Item(CompareFiles, true));
    }
    menu.extend([Separator, Item(Cut, true), Item(Copy, true)]);
    if remote {
        menu.push(Item(Download, true));
    }
    menu.extend([
        Separator,
        Item(CopyPath, true),
        Item(CopyRelativePath, true),
        Item(CopyFileName, true),
    ]);
    menu.push(Item(CopyAsPrompt, true));
    menu.extend([Separator, Item(Delete, true)]);
    menu
}

/// 标签栏菜单中与文件有关的各项是否可用。
#[derive(Clone, Copy, Default)]
pub struct TabFileActions {
    /// 菜单作用的标签中有可以保存的文档。
    pub save: bool,
    /// 右键点击的文档可以选择新的保存路径。
    pub save_as: bool,
    /// 标签就是磁盘上的文件：可以用默认应用打开、在文件树中显示。
    pub opened: bool,
    /// 有可复制的路径：文件本身，或差异所比较的文件。
    pub copy: bool,
    /// 可复制的路径在打开的目录里。
    pub relative: bool,
    /// 菜单作用的单个标签支持重命名。
    pub rename: bool,
    /// 系统文件管理器能显示它。
    pub reveal: bool,
}

/// 批量关闭保留固定标签。菜单置灰和执行命令按相同的范围判断。
pub(super) fn tabs_to_close<'a>(
    docs: &'a [winc_editor::Document],
    targets: &'a [usize],
    command: MenuCommand,
) -> impl Iterator<Item = DocumentId> + 'a {
    use MenuCommand::*;
    docs.iter().enumerate().filter_map(move |(i, doc)| {
        let close = !doc.is_pinned()
            && match command {
                CloseOthers => targets.binary_search(&i).is_err(),
                CloseLeft => i < targets[0],
                CloseRight => i > targets[targets.len() - 1],
                CloseSaved => !doc.is_dirty(),
                CloseAll => true,
                _ => false,
            };
        close.then_some(doc.id)
    })
}

/// 标签栏菜单。`targets` 按标签顺序列出右键点击的标签或它所在的选区。
pub(super) fn tab_menu(
    docs: &[winc_editor::Document],
    targets: &[usize],
    file: TabFileActions,
    movable: bool,
    other_window: bool,
    pinned: bool,
) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};

    let close = |command| {
        Item(
            command,
            tabs_to_close(docs, targets, command).next().is_some(),
        )
    };
    vec![
        Item(Close, true),
        close(CloseOthers),
        close(CloseLeft),
        close(CloseRight),
        close(CloseSaved),
        close(CloseAll),
        Separator,
        Item(PinTab(!pinned), true),
        Item(Rename, file.rename),
        Separator,
        Item(Save, file.save),
        Item(SaveAs, file.save_as),
        Separator,
        Item(SplitRight, true),
        Item(SplitDown, true),
        Item(MoveToSplitRight, docs.len() > 1),
        Item(MoveToSplitDown, docs.len() > 1),
        Item(MoveToNewWindow, movable),
        Item(CopyToNewWindow, movable),
        Item(MoveToOtherWindow, movable && other_window),
        Separator,
        Item(CopyPath, file.copy),
        Item(CopyRelativePath, file.relative),
        Item(CopyFileName, file.copy),
        Separator,
        Item(OpenWithDefaultApp, file.opened),
        Item(Reveal, file.reveal),
        Item(RevealInTree, file.opened && file.relative),
    ]
}

/// 提交菜单里哪些操作可用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitActions {
    /// 没有别的 Git 操作在运行，也没有停在合并、变基中间：会修改仓库的操作可用。
    pub enabled: bool,
    /// 这个提交是可以撤销的上一次提交。
    pub undo: bool,
    /// 有可以推送到的远程。
    pub push: bool,
    /// 提交是否在当前分支上；日志里判断不出时为 `None`，操作时再检查。
    pub on_head: Option<bool>,
    /// 列表里有它的子提交。
    pub child: bool,
    /// 它有父提交（不是第一个提交）。
    pub parent: bool,
    /// 提交视图里有可以提交的更改：可以修正、压缩到这个提交。
    pub changes: bool,
    /// 菜单在日志中弹出；否则在提交历史中弹出，没有比较、转到等依赖日志的项，
    /// 改为第一项「在日志中显示」。
    pub in_log: bool,
    /// 远程仓库有网页：可以在浏览器中打开这个提交、复制它的网页链接。
    pub web: bool,
}

/// 日志或提交历史里一个提交的右键菜单（见 [`CommitActions::in_log`]），按高频优先与语义分层组织：
/// 签出、比较与拣选；复制提交号与复制子菜单；编辑历史子菜单、重置、还原与撤销；各分支、标签的
/// 子菜单及新建；转到子菜单。
///
/// `actions` 说明哪些操作可用，`branch` 是当前分支名（分离的 `HEAD` 时为「HEAD」），写进重置子菜单
/// 的标题；`branches` 是指向这个提交的分支及其操作（见 [`crate::app::git::branch::branch_ops`]）。
/// 分支、标签不超过 [`BRANCH_SUBMENUS`]、[`TAG_SUBMENUS`] 个时各自一个子菜单，多了收进一个。
pub fn log_commit_menu(
    actions: CommitActions,
    branch: &str,
    branches: Vec<(String, Vec<MenuEntry>)>,
    tags: &[&str],
) -> Vec<MenuEntry> {
    use crate::app::git::branch::TagOp;
    use MenuCommand::*;
    use MenuEntry::{Item, Separator, Submenu};

    let enabled = actions.enabled;
    // 改写历史、推送只对当前分支上的提交；已经在当前分支上的提交不用拣选。
    let (history, foreign) = (
        actions.on_head != Some(false),
        actions.on_head != Some(true),
    );
    let mut menu = Vec::new();
    if !actions.in_log {
        menu.extend([Item(LogShowInLog, true), Separator]);
    }
    menu.push(Item(LogCheckout, enabled));
    if actions.in_log {
        menu.push(Item(LogCompareWorktree, true));
        menu.push(Item(LogCompareRevision, true));
    }
    menu.push(Item(LogCherryPick, enabled && foreign));
    menu.push(Separator);

    // 高频的「复制提交号」保留在一级，其余复制与网页链接收进「复制」子菜单。
    let mut copy_items = vec![
        Item(LogCopyShortOid, true),
        Item(LogCopyMessage, true),
        Item(LogCopyPatch, true),
    ];
    if actions.web {
        copy_items.extend([
            Separator,
            Item(LogOpenInBrowser, true),
            Item(LogCopyWebLink, true),
        ]);
    }
    menu.extend([
        Item(LogCopyOid, true),
        Submenu(t!("menu-log-copy").to_owned(), copy_items),
        Separator,
    ]);

    // 历史改写、压缩、交互式变基等低频/高危操作收进「编辑历史」子菜单。
    let edit_history = vec![
        Item(LogReword, enabled && history),
        Item(LogFixup, enabled && history && actions.changes),
        Item(LogSquashInto, enabled && history && actions.changes),
        Item(LogDropCommit, enabled && history),
        Item(LogInteractiveRebase, enabled && history),
        Separator,
        Item(LogPushUpTo, enabled && history && actions.push),
    ];
    menu.extend([
        Submenu(t!("menu-log-edit-history").to_owned(), edit_history),
        Submenu(
            t!("menu-log-reset-branch", branch = branch),
            vec![
                Item(LogResetSoft, enabled),
                Item(LogResetMixed, enabled),
                Separator,
                Item(LogResetHard, enabled),
            ],
        ),
        Item(LogRevert, enabled),
        Item(LogUndoCommit, enabled && actions.undo),
        Separator,
    ]);

    // 提交上的分支、标签：有引用时在日志中可直接打开完整引用弹窗，其余每个一个子菜单，多了收进一个子菜单。
    if actions.in_log && (!branches.is_empty() || !tags.is_empty()) {
        menu.push(Item(LogShowRefs, true));
    }
    let branch_title = |name: &str| t!("menu-log-branch", name = name);
    let group = t!("menu-log-branches");
    menu.extend(ref_submenus(branches, BRANCH_SUBMENUS, branch_title, group));
    let tags = (tags.iter().enumerate())
        .map(|(i, name)| {
            let ops = TagOp::ALL.map(|op| Item(LogTag(op, i), enabled || !op.changes_repository()));
            ((*name).to_owned(), ops.into())
        })
        .collect();
    let tag_title = |name: &str| t!("menu-log-tag", name = name);
    menu.extend(ref_submenus(
        tags,
        TAG_SUBMENUS,
        tag_title,
        t!("menu-log-tags"),
    ));
    menu.extend([
        Item(LogNewBranch, enabled),
        Item(LogNewTag, enabled),
        Item(LogNewWorktree, enabled),
    ]);
    if actions.in_log {
        menu.extend([
            Separator,
            Submenu(
                t!("menu-log-navigate").to_owned(),
                vec![
                    Item(LogGoTo, true),
                    Item(LogGoToChild, actions.child),
                    Item(LogGoToParent, actions.parent),
                ],
            ),
        ]);
    }
    menu
}

/// 提交菜单中直接列出的分支子菜单最多几个，多了收进「分支」子菜单。
pub const BRANCH_SUBMENUS: usize = 2;
/// 提交菜单中直接列出的标签子菜单最多几个，多了收进「标签」子菜单。
pub const TAG_SUBMENUS: usize = 1;

/// 把引用 `refs`（名字和操作）排成子菜单：不超过 `max` 个时每个一个以 `title(名字)` 为题的
/// 子菜单，多了放进以 `group` 为题的一个子菜单，里面每个引用一个以名字为题的子菜单。
fn ref_submenus(
    refs: Vec<(String, Vec<MenuEntry>)>,
    max: usize,
    title: impl Fn(&str) -> String,
    group: &str,
) -> Vec<MenuEntry> {
    if refs.len() <= max {
        let each = |(name, ops): (String, Vec<MenuEntry>)| MenuEntry::Submenu(title(&name), ops);
        return refs.into_iter().map(each).collect();
    }
    let each = |(name, ops)| MenuEntry::Submenu(name, ops);
    vec![MenuEntry::Submenu(
        group.to_owned(),
        refs.into_iter().map(each).collect(),
    )]
}

/// 日志详情里一个改动文件的右键菜单：显示这次的差异、打开工作区里的文件、显示文件历史，
/// 在文件树、文件管理器中显示，复制路径、相对路径和文件名。
///
/// `exists` 决定工作区的文件能否打开，`in_workspace` 表示它在打开的目录里；`reveal`
/// 表示本机文件管理器能否显示它；`compare_local` 为假（已在与工作区比较）时不重复列「与本地版本比较」。
pub fn log_file_menu(
    exists: bool,
    in_workspace: bool,
    reveal: bool,
    compare_local: bool,
    restorable: bool,
) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};

    let mut items = vec![Item(GitShowDiff, true)];
    if compare_local {
        items.push(Item(LogCompareWithLocal, exists));
    }
    items.push(Item(LogRestoreFile, restorable));
    items.extend([
        Item(GitOpenFile, exists),
        Item(FileHistory, true),
        Separator,
        Item(RevealInTree, exists && in_workspace),
        Item(Reveal, reveal),
        Separator,
        Item(CopyPath, true),
        Item(CopyRelativePath, in_workspace),
        Item(CopyFileName, true),
    ]);
    items
}

/// 返回「加入 .gitignore」「加入 .git/info/exclude」两个子菜单，各列出范围 `kinds`；`kinds`
/// 为空（不是未跟踪的文件或目录）时返回空。
pub fn ignore_menus(kinds: &[crate::app::git::commit::IgnoreKind]) -> Vec<MenuEntry> {
    use winc_editor::git::IgnoreFile;
    if kinds.is_empty() {
        return Vec::new();
    }
    let files = [
        (IgnoreFile::Gitignore, t!("menu-git-ignore")),
        (IgnoreFile::Exclude, t!("menu-git-exclude")),
    ];
    let submenu = |(file, title): (IgnoreFile, &str)| {
        let items = kinds
            .iter()
            .map(|&kind| MenuEntry::Item(MenuCommand::GitIgnore(file, kind), true));
        MenuEntry::Submenu(title.to_owned(), items.collect())
    };
    files.into_iter().map(submenu).collect()
}

/// 返回提交视图里一个文件的菜单项：显示差异、打开文件，回滚、储藏、加入忽略规则，在文件树中
/// 显示、在文件管理器中显示，复制路径、相对路径和文件名。
///
/// `exists`、`in_workspace` 和 `reveal` 的含义同 [`log_file_menu`]。`ignore` 是可以加入
/// 忽略规则的各种范围（见 [`ignore_menus`]）。
pub fn commit_file_menu(
    exists: bool,
    in_workspace: bool,
    reveal: bool,
    ignore: &[crate::app::git::commit::IgnoreKind],
) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};

    let mut changes = vec![Item(GitRollbackFile, true), Item(GitStashFiles, true)];
    changes.extend(ignore_menus(ignore));
    let mut menu = vec![
        Item(GitShowDiff, true),
        Item(GitOpenFile, exists),
        Separator,
    ];
    menu.extend(changes);
    menu.extend([
        Separator,
        Item(RevealInTree, exists && in_workspace),
        Item(Reveal, reveal),
        Separator,
        Item(CopyPath, true),
        Item(CopyRelativePath, in_workspace),
        Item(CopyFileName, true),
    ]);
    menu
}

/// 返回提交视图里选中了多个文件、右键点在其中一个上时的菜单项：打开（`any_exists`：有还在
/// 磁盘上的）、暂存、取消暂存（全部为冲突文件时不显示）、回滚、储藏、复制路径、相对路径和文件名，
/// 都作用于选中的各个文件。
pub fn commit_selection_menu(any_exists: bool, all_conflicted: bool) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};

    let mut menu = vec![Item(GitOpenFile, any_exists), Separator];
    if !all_conflicted {
        menu.extend([
            Item(CommitCheck(true), true),
            Item(CommitCheck(false), true),
            Separator,
        ]);
    }
    menu.extend([
        Item(GitRollbackFile, true),
        Item(GitStashFiles, true),
        Separator,
        Item(CopyPath, true),
        Item(CopyRelativePath, true),
        Item(CopyFileName, true),
    ]);
    menu
}

/// 返回全局搜索结果里一行的菜单项：打开（目录行没有）；目录、文件行是复制路径、相对路径、文件名和
/// 在文件树中显示，匹配行是复制这一行的文字；最后是替换（`replace`：替换输入展开着）和从结果中
/// 移除。
///
/// `row` 是（`file`，`dir`，`named`，`inside`）：`file` 表示右键点着的是目录或文件行，`dir` 表示
/// 是目录行（以树形显示时），`named` 表示这一行有路径（未命名文档的文件行没有，不列出与路径有关
/// 的项），`inside` 表示路径在打开的目录中；不在时相对路径、在文件树中显示不可用。
pub fn search_result_menu(row: (bool, bool, bool, bool), replace: bool) -> Vec<MenuEntry> {
    let (file, dir, named, inside) = row;
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};

    let mut menu = Vec::new();
    if !dir {
        menu.extend([Item(OpenFiles, true), Separator]);
    }
    match (file, named) {
        (true, true) => menu.extend([
            Item(CopyPath, true),
            Item(CopyRelativePath, inside),
            Item(CopyFileName, true),
            Separator,
            Item(RevealInTree, inside),
            Separator,
        ]),
        (true, false) => {}
        (false, _) => menu.extend([Item(Copy, true), Separator]),
    }
    if replace {
        menu.push(Item(ReplaceResult(file), true));
    }
    menu.push(Item(DismissResult, true));
    menu.extend([
        Separator,
        Item(CopyAllSearchResults, true),
        Item(OpenSearchInEditor, true),
    ]);
    menu
}

/// 返回底部面板「搜索」结果行的右键菜单：打开、复制行/全部匹配行、路径操作以及在编辑器中打开。
pub fn docked_search_menu(named: bool, inside: bool) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};

    let mut menu = vec![
        Item(OpenFiles, true),
        Separator,
        Item(Copy, true),
        Item(CopyAllSearchResults, true),
    ];
    if named {
        menu.extend([
            Separator,
            Item(CopyPath, true),
            Item(CopyRelativePath, inside),
            Item(CopyFileName, true),
            Separator,
            Item(RevealInTree, inside),
        ]);
    }
    menu.extend([Separator, Item(OpenSearchInEditor, true)]);
    menu
}

/// 返回十六进制视图的右键菜单：复制（写成十六进制）、按文字复制、全选、转到偏移。
///
/// `selected` 为 `false`（空文件）时不能复制。
pub fn hex_menu(selected: bool) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};
    vec![
        Item(Copy, selected),
        Item(HexCopyText, selected),
        Separator,
        Item(SelectAll, true),
        Item(HexGoTo, true),
    ]
}

/// 返回编辑区菜单的菜单项：转到定义与引用、书签、格式化与修复、「比较」子菜单、剪切复制粘贴。
///
/// `bookmarked` 决定添加、删除书签哪个可用；只读时不能格式化、剪切、粘贴；`saved` 为假时不能与
/// 已保存的版本比较；`in_repo` 为真时可与分支比较。无法格式化、修复时点击后说明原因；没有选区时
/// 剪切、复制作用于整行。「粘贴」「与剪贴板比较」不检查剪贴板：弹出菜单不应读取其他应用的内容。
pub fn editor_menu(
    (editable, formattable): (bool, bool),
    selected: bool,
    bookmarked: bool,
    markdown: bool,
    saved: bool,
    in_repo: bool,
    navigation: impl Iterator<Item = NavigationKind>,
) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};

    let capacity = 16
        + 2 * usize::from(selected)
        + usize::from(markdown)
        + navigation.size_hint().1.unwrap_or(0);
    let mut menu = Vec::with_capacity(capacity);
    menu.push(Item(GoToDefinition, true));
    menu.push(Item(GoToDefinitionBeside, true));
    menu.extend(navigation.map(|kind| Item(LspNavigate(kind), true)));
    menu.push(Item(FindReferences, true));
    if selected {
        menu.push(Item(FindInFiles, true));
    }
    menu.extend([
        Separator,
        Item(AddBookmark, !bookmarked),
        Item(RemoveBookmark, bookmarked),
        Item(ListBookmarks, true),
        Separator,
        Item(Format, formattable),
    ]);
    if selected {
        menu.push(Item(FormatSelection, editable));
    }
    menu.push(Item(Fix, editable));
    // 有选区时比较选中部分，菜单项的文字随之改变。
    let clipboard = match selected {
        true => CompareSelectionWithClipboard,
        false => CompareWithClipboard,
    };
    let mut compare = vec![Item(clipboard, true), Item(CompareWithSaved, saved)];
    if in_repo {
        compare.push(Item(CompareWithPrevious, true));
        compare.push(Item(CompareWithBranch, true));
    }
    menu.extend([
        Separator,
        MenuEntry::Submenu(t!("menu-compare").to_owned(), compare),
        Separator,
        Item(Cut, editable),
        Item(Copy, true),
        Item(Paste, editable),
    ]);
    if markdown {
        menu.push(Item(PastePlain, editable));
    }
    menu.push(Item(CopyReference, true));
    menu
}

/// 返回终端里的菜单项：右键点在命令块上时（`block`：报了命令行，能不能重新运行）先是复制命令、
/// 复制输出、重新运行；然后复制（有选区时）、粘贴（程序还在运行时）、全选，查找、清屏，最大化
/// 面板，新建、拆分、移到新分栏（`group`：面板是否在右侧，即移到下方；这一栏是否不止一个
/// 标签）、关闭终端。
pub fn terminal_menu(
    selected: bool,
    running: bool,
    block: Option<(bool, bool)>,
    group: (bool, bool),
) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};

    let mut menu = match block {
        Some((text, rerun)) => vec![
            Item(CopyCommand, text),
            Item(CopyOutput, true),
            Item(Rerun, rerun),
            Separator,
        ],
        None => Vec::new(),
    };
    menu.extend([
        Item(Copy, selected),
        Item(Paste, running),
        Item(SelectAll, true),
        Separator,
        Item(TerminalFind, true),
        Item(TerminalClear, running),
        Separator,
        Item(TerminalMaximize, true),
        Item(TerminalDock, true),
        Separator,
        Item(NewTerminal, true),
        Item(SplitTerminal(None), running),
        Item(SplitTerminal(Some(Axis::Row)), running),
        Item(SplitTerminal(Some(Axis::Column)), running),
        Item(move_group_command(group.0), group.1),
        Item(MoveTerminalToEditor, true),
        Item(CloseTerminal, true),
    ]);
    menu
}

/// 返回差异标签里文字的菜单项：右侧（`right`）是剪切、复制、粘贴，光标在改动上
/// （`on_hunk`）时还有「回滚这处改动」；左侧只读，只有复制。两侧都有「复制代码引用」，差异是
/// Git 中的版本（`blame`）时最后是同时开关两侧的「逐行追溯」。
pub fn diff_menu(right: bool, on_hunk: bool, blame: bool) -> Vec<MenuEntry> {
    use MenuCommand::*;
    use MenuEntry::{Item, Separator};

    let mut menu = if right {
        vec![
            Item(Cut, true),
            Item(Copy, true),
            Item(Paste, true),
            Separator,
            Item(GitRevertHunk, on_hunk),
        ]
    } else {
        vec![Item(Copy, true)]
    };
    menu.extend([Separator, Item(CopyReference, true)]);
    if blame {
        menu.extend([Separator, Item(ToggleBlame, true)]);
    }
    menu
}

/// 返回项目名菜单的菜单项：最近的目录（不含当前目录；按住 `⌥` 时是「在新窗口中打开」），未列全
/// 时末尾是「更多…」，之后是「新建窗口」「打开目录…」「关闭目录」；有 WSL 发行版时另有「打开
/// WSL 目录」子菜单。
///
/// `recent`、`current` 为最近列表的长度和当前目录的位置，`opened` 表示是否已打开目录。`hosts` 为
/// `ssh` 配置中的主机数，远程模块关闭时为 `None`；有主机时「连接到 SSH 主机」是按主机列出的子
/// 菜单。`connected` 为真时「关闭目录」之前有「断开 SSH 连接」。
pub fn project_menu(
    recent: usize,
    current: Option<usize>,
    opened: bool,
    distros: usize,
    hosts: Option<usize>,
    connected: bool,
) -> Vec<MenuEntry> {
    use MenuEntry::{Alternate, Item, Separator, Submenu};

    let listed = recent.min(winc_config::RECENT_IN_MENU);
    let mut menu: Vec<MenuEntry> = (0..listed)
        .filter(|&i| Some(i) != current)
        .flat_map(|i| {
            [
                Item(MenuCommand::OpenRecent(i), true),
                Alternate(MenuCommand::OpenRecentInNewWindow(i), true),
            ]
        })
        .collect();
    if recent > listed {
        menu.push(Item(MenuCommand::MoreRecent, true));
    }
    if !menu.is_empty() {
        menu.push(Separator);
    }
    menu.push(Item(MenuCommand::NewWindow, true));
    menu.push(Item(MenuCommand::OpenFolder, true));
    if distros > 0 {
        let items = (0..distros).map(|i| Item(MenuCommand::OpenWslFolder(i), true));
        menu.push(Submenu(
            t!("cmd-open-wsl-folder").to_owned(),
            items.collect(),
        ));
    }
    match hosts {
        None => {}
        Some(0) => menu.push(Item(MenuCommand::RemoteConnect, true)),
        Some(hosts) => {
            let mut items: Vec<MenuEntry> = (0..hosts)
                .map(|i| Item(MenuCommand::RemoteHost(i), true))
                .collect();
            items.push(Separator);
            items.push(Item(MenuCommand::RemoteOther, true));
            menu.push(Submenu(t!("workspace-remote-submenu").to_owned(), items));
        }
    }
    if connected {
        menu.push(Item(MenuCommand::RemoteDisconnect, true));
    }
    menu.push(Item(MenuCommand::CloseFolder, opened));
    menu
}

/// 返回 `task`（格式化或修复）那一组「添加语言…」菜单的菜单项：这一组尚未列出的语言，有这类
/// 预设工具的排在前面，与其余语言之间用分隔线隔开。
///
/// `listed` 为这一组已列出的语言 ID。
pub fn language_menu(
    all: &[&winc_syntax::Language],
    task: Task,
    listed: &[&str],
) -> Vec<MenuEntry> {
    add_language_menu(all, listed, |id| {
        winc_editor::format::presets(task, id).next().is_some()
    })
}

/// 返回 `all` 中各语言的下标和语言，按名称排列，不分大小写。
fn by_name<'a>(all: &[&'a winc_syntax::Language]) -> Vec<(usize, &'a winc_syntax::Language)> {
    let mut languages: Vec<_> = all.iter().copied().enumerate().collect();
    languages.sort_by_key(|(_, l)| l.name.to_lowercase());
    languages
}

/// 返回「添加语言…」菜单的菜单项：`listed` 以外的语言，`preferred` 为真的（有预设工具或内置
/// 服务器的）排在前面，与其余语言之间用分隔线隔开，两组各按名称排列。
pub fn add_language_menu(
    all: &[&winc_syntax::Language],
    listed: &[&str],
    preferred: impl Fn(&str) -> bool,
) -> Vec<MenuEntry> {
    use MenuEntry::{Item, Separator};

    let (first, others): (Vec<_>, Vec<_>) = by_name(all)
        .into_iter()
        .filter(|(_, l)| !listed.contains(&l.id))
        .partition(|(_, l)| preferred(l.id));
    let item = |(i, _)| Item(MenuCommand::Language(i), true);

    let mut menu: Vec<MenuEntry> = first.into_iter().map(item).collect();
    if !menu.is_empty() && !others.is_empty() {
        menu.push(Separator);
    }
    menu.extend(others.into_iter().map(item));
    menu
}

/// 返回设置中 `id` 语言的 `task`（格式化或修复）工具所在的设置项。
pub(in crate::app) fn tool_setting(task: Task, id: &'static str) -> Setting {
    match task {
        Task::Format => Setting::FormatCommand(id),
        Task::Fix => Setting::FixCommand(id),
    }
}

/// 系统菜单在第一项上方留出的空白（逻辑像素）。
///
/// 弹出位置是第一项的左上角，因此菜单外框比内容高出此值。5 为 macOS 26 上的实测值。
pub(in crate::app) const MENU_TOP_PADDING: f32 = 5.0;

/// 按钮下方弹出的菜单与按钮的间距（逻辑像素，取自调参），所有按钮菜单（包括「⋯」）共用。
const MENU_GAP: f32 = 4.0;

/// 返回在按钮下方弹出菜单时传给系统的位置：菜单外框的上沿与按钮相距 [`MENU_GAP`]，左边与按钮对齐。
pub(in crate::app) fn menu_below(button: Rect) -> (f32, f32) {
    (button.x, button.bottom() + MENU_GAP + MENU_TOP_PADDING)
}

/// 返回在按钮上方弹出菜单时菜单外框的下沿纵坐标：与按钮上沿相距 [`MENU_GAP`]，与下方弹出的间距相同。
pub(in crate::app) fn menu_above(button: Rect) -> f32 {
    button.y - MENU_GAP
}

/// 「导入主题」菜单：先是选择文件，再按扩展分组列出找到的可导入主题。
pub(super) fn import_theme_menu(sources: &[winc_theme::vscode::Source]) -> Vec<MenuEntry> {
    let mut entries = vec![MenuEntry::Item(MenuCommand::ImportThemeFile, true)];
    let mut offset = 0;
    for group in sources.chunk_by(|a, b| a.extension == b.extension) {
        let items = (offset..offset + group.len())
            .map(|i| MenuEntry::Item(MenuCommand::ImportTheme(i), true))
            .collect();
        entries.push(MenuEntry::Submenu(group[0].extension.clone(), items));
        offset += group.len();
    }
    entries
}

/// 返回「语言」菜单的菜单项：跟随系统、内置语言和已启用插件提供的语言，当前的选择打勾。
pub fn locale_menu(count: usize) -> Vec<MenuEntry> {
    (0..count)
        .map(|i| MenuEntry::Item(MenuCommand::Locale(i), true))
        .collect()
}

/// 返回「打开工作树」菜单的菜单项，当前的选择打勾。
pub fn open_worktree_menu() -> Vec<MenuEntry> {
    (0..winc_config::WorktreeOpen::ALL.len())
        .map(|i| MenuEntry::Item(MenuCommand::OpenWorktree(i), true))
        .collect()
}

/// 返回「Vim 剪贴板」菜单的菜单项，当前的选择打勾。
pub fn vim_clipboard_menu() -> Vec<MenuEntry> {
    (0..winc_config::VimClipboard::ALL.len())
        .map(|i| MenuEntry::Item(MenuCommand::VimClipboard(i), true))
        .collect()
}

/// 返回「空白符」菜单的菜单项，当前的选择打勾。
pub fn whitespace_menu() -> Vec<MenuEntry> {
    (0..winc_config::RenderWhitespace::ALL.len())
        .map(|i| MenuEntry::Item(MenuCommand::Whitespace(i), true))
        .collect()
}

/// 返回括号对引导线设置 `setting` 的菜单项，当前的选择打勾。
pub fn bracket_guides_menu(setting: Setting) -> Vec<MenuEntry> {
    (0..winc_config::BracketGuides::ALL.len())
        .map(|i| MenuEntry::Item(MenuCommand::BracketGuides(setting, i), true))
        .collect()
}

/// 返回「界面缩放」菜单的菜单项：各个档位，当前的选择打勾。
pub fn zoom_menu() -> Vec<MenuEntry> {
    (0..crate::app::settings::ZOOM_STEPS.len())
        .map(|i| MenuEntry::Item(MenuCommand::Zoom(i), true))
        .collect()
}

/// 返回「正文宽度」菜单的菜单项，当前的选择打勾。
pub fn text_width_menu() -> Vec<MenuEntry> {
    (0..winc_config::TextWidth::ALL.len())
        .map(|i| MenuEntry::Item(MenuCommand::TextWidth(i), true))
        .collect()
}

/// 返回「背景显示方式」菜单的菜单项，当前的选择打勾。
pub fn background_fit_menu() -> Vec<MenuEntry> {
    (0..winc_config::BackgroundFit::ALL.len())
        .map(|i| MenuEntry::Item(MenuCommand::BackgroundFit(i), true))
        .collect()
}

/// 返回「背景图片」菜单的菜单项：选择图片、无，没有背景图片时「无」打勾。
pub fn background_menu() -> Vec<MenuEntry> {
    vec![
        MenuEntry::Item(MenuCommand::BackgroundChoose, true),
        MenuEntry::Item(MenuCommand::BackgroundNone, true),
    ]
}

/// 返回提交信息提示词菜单的菜单项；`custom` 为假时没有可恢复的内容。
pub fn commit_prompt_menu(custom: bool) -> Vec<MenuEntry> {
    vec![
        MenuEntry::Item(MenuCommand::CommitPromptEdit, true),
        MenuEntry::Item(MenuCommand::CommitPromptReset, custom),
    ]
}

/// 返回终端「位置」菜单的菜单项：底部、右侧，当前的选择打勾。
pub fn terminal_position_menu() -> Vec<MenuEntry> {
    [false, true]
        .map(|right| MenuEntry::Item(MenuCommand::TerminalPosition(right), true))
        .into()
}

/// 返回终端「标签位置」菜单的菜单项：顶部、右侧，当前的选择打勾。
pub fn terminal_tab_position_menu() -> Vec<MenuEntry> {
    [false, true]
        .map(|right| MenuEntry::Item(MenuCommand::TerminalTabPosition(right), true))
        .into()
}

/// 返回「Meta 键」菜单的菜单项，当前的选择打勾。
pub fn option_as_meta_menu() -> Vec<MenuEntry> {
    (0..winc_config::OptionAsMeta::ALL.len())
        .map(|i| MenuEntry::Item(MenuCommand::OptionAsMeta(i), true))
        .collect()
}

/// 返回「默认 Shell」菜单的菜单项：系统默认、检测到的 `shells` 个 shell 和「自定义命令…」，
/// 当前的选择打勾。
pub fn default_shell_menu(shells: usize) -> Vec<MenuEntry> {
    use MenuEntry::{Item, Separator};
    let mut menu = vec![Item(MenuCommand::DefaultShell(None), true)];
    if shells > 0 {
        menu.push(Separator);
        menu.extend((0..shells).map(|i| Item(MenuCommand::DefaultShell(Some(i)), true)));
    }
    menu.extend([Separator, Item(MenuCommand::DefaultShellCustom, true)]);
    menu
}

/// 字体菜单中直接列出的常用编程字体：各平台自带的等宽字体和常见的开源编程字体，按字母顺序。
///
/// 系统声明等宽的字体还包括泰文、日文字体和符号字体，全部直接列出时难以找到编程字体，因此只
/// 直接列出这些，其余的等宽字体排在「其他字体」的最前面。
pub(crate) const COMMON_FONTS: &[&str] = &[
    "Cascadia Code",
    "Cascadia Mono",
    "Consolas",
    "Courier New",
    "DejaVu Sans Mono",
    "Fira Code",
    "Hack",
    "IBM Plex Mono",
    "Iosevka",
    "JetBrains Mono",
    "Liberation Mono",
    "Menlo",
    "Monaco",
    "Roboto Mono",
    "SF Mono",
    "Source Code Pro",
    "Ubuntu Mono",
];

/// 界面字体菜单中直接列出的常用界面字体：各平台的系统界面字体及其中文字体和常见的开源界面
/// 字体，按字母顺序。
pub(crate) const COMMON_UI_FONTS: &[&str] = &[
    "Cantarell",
    "DejaVu Sans",
    "Helvetica Neue",
    "Hiragino Sans GB",
    "Inter",
    "Microsoft YaHei",
    "Noto Sans",
    "Noto Sans SC",
    "PingFang SC",
    "Roboto",
    "SF Pro",
    "Segoe UI",
    "Source Han Sans SC",
    "Ubuntu",
];

/// 返回字体菜单的菜单项：第一项是「系统默认」（终端字体为「跟随编辑器」），其后是已安装的
/// 字族，当前的选择打勾；最后一组是子菜单「其他字体」和「后备字体」（见 [`fallback_font_menu`]）。
///
/// 直接列出已安装的常用字体（编辑器和终端为 [`COMMON_FONTS`]，界面和预览正文为
/// [`COMMON_UI_FONTS`]）和当前的字体（`current` 中的第一个）。编辑器和终端的「其他字体」中先列
/// 其余的等宽字体，再列非等宽字体。
pub fn font_menu(setting: Setting, current: Option<&str>) -> Vec<MenuEntry> {
    use MenuEntry::{Item, Separator, Submenu};

    let item = |(i, _)| Item(MenuCommand::Font(i), true);
    let fonts = cpui_render::installed_fonts().iter().enumerate();
    let primary = winc_config::font_list(current).first().copied();
    let ui = matches!(setting, Setting::UiFont | Setting::MarkdownFont);
    let common = if ui { COMMON_UI_FONTS } else { COMMON_FONTS };
    let (first, rest): (Vec<_>, Vec<_>) = fonts.partition(|(_, family)| {
        common.contains(&family.name.as_str()) || primary == Some(family.name.as_str())
    });
    let (mono, other): (Vec<_>, Vec<_>) = rest.into_iter().partition(|(_, f)| !ui && f.monospaced);
    let mut menu = vec![Item(MenuCommand::FontDefault, true)];
    if !first.is_empty() {
        menu.push(Separator);
        menu.extend(first.into_iter().map(item));
    }
    menu.push(Separator);
    if !mono.is_empty() || !other.is_empty() {
        let mut others: Vec<MenuEntry> = mono.into_iter().map(item).collect();
        if !others.is_empty() && !other.is_empty() {
            others.push(Separator);
        }
        others.extend(other.into_iter().map(item));
        menu.push(Submenu(t!("settings-font-others").to_owned(), others));
    }
    menu.push(Submenu(
        t!("settings-font-fallbacks").to_owned(),
        fallback_font_menu(current),
    ));
    menu
}

/// 返回「后备字体」子菜单的菜单项：第一个字体缺字时依次使用的字体，点击一项即加入或移出字体
/// 列表。
///
/// 已在列表中的字体按列表的顺序排在前面并打勾，其后是其余已安装的字族；第一个字体本身不列出。
/// 没有设置字体时各项不可用：此时用的是平台默认字体，后备字体由系统决定，要先选择字体。
pub fn fallback_font_menu(current: Option<&str>) -> Vec<MenuEntry> {
    use MenuEntry::{Item, Separator};

    let list = winc_config::font_list(current);
    let (first, listed) = list
        .split_first()
        .map_or((None, &[][..]), |(f, l)| (Some(*f), l));
    let fonts = cpui_render::installed_fonts();
    let index = |name: &str| fonts.iter().position(|family| family.name == name);
    let chosen: Vec<usize> = listed.iter().filter_map(|&name| index(name)).collect();
    let item = |i| Item(MenuCommand::FallbackFont(i), first.is_some());
    let mut menu: Vec<MenuEntry> = chosen.iter().map(|&i| item(i)).collect();
    let primary = first.and_then(index);
    let rest = (0..fonts.len()).filter(|&i| !chosen.contains(&i) && Some(i) != primary);
    if !menu.is_empty() {
        menu.push(Separator);
    }
    menu.extend(rest.map(item));
    menu
}

/// 返回「排除的语言」菜单的菜单项：格式化页列出的语言，按名称排列，被排除的打勾。
///
/// 点击一项即切换该语言是否被排除，菜单随即关闭。
pub fn skip_menu(all: &[&winc_syntax::Language], listed: &[&str]) -> Vec<MenuEntry> {
    by_name(all)
        .into_iter()
        .filter(|(_, l)| listed.contains(&l.id))
        .map(|(i, _)| MenuEntry::Item(MenuCommand::SkipOnSave(i), true))
        .collect()
}

/// 返回一种语言的格式化（修复）工具菜单的菜单项：自动、该语言的预设、自定义命令。
///
/// 没有可自动使用的预设（没有预设，或预设都不自动使用）或 `auto` 为 `false` 时不列出「自动」，
/// 选了也不会生效。`global` 为 `true`（打开的目录所在主机写了这种语言的命令）时有「使用全局
/// 设置」。`install` 为 `true`（工具没装且知道安装方法）时有「安装方法…」。`removal` 是最后一项
/// （见 `FormatRow::removal`）。
pub fn tool_menu(
    task: Task,
    language: &str,
    auto: bool,
    global: bool,
    install: bool,
    removal: Option<MenuCommand>,
) -> Vec<MenuEntry> {
    use MenuEntry::{Item, Separator};

    // 各组之间用分隔线隔开。
    fn group(menu: &mut Vec<MenuEntry>, items: Vec<MenuEntry>) {
        if items.is_empty() {
            return;
        }
        if !menu.is_empty() {
            menu.push(Separator);
        }
        menu.extend(items);
    }

    let mut menu = Vec::new();
    let presets = || {
        PRESETS
            .iter()
            .enumerate()
            .filter(|(_, p)| p.task == task && p.languages.contains(&language))
    };
    if auto && presets().any(|(_, p)| !matches!(p.auto, Auto::Never)) {
        group(&mut menu, vec![Item(MenuCommand::ToolAuto, true)]);
    }
    let items = presets()
        .map(|(i, _)| Item(MenuCommand::ToolPreset(i), true))
        .collect();
    group(&mut menu, items);
    group(&mut menu, vec![Item(MenuCommand::ToolCustom, true)]);
    if global {
        group(&mut menu, vec![Item(MenuCommand::HostUseGlobal, true)]);
    }
    if install {
        group(&mut menu, vec![Item(MenuCommand::ToolInstall, true)]);
    }
    if let Some(removal) = removal {
        group(&mut menu, vec![Item(removal, true)]);
    }
    menu
}

/// 返回缩进宽度子菜单的标题：空格缩进时为「缩进大小」（宽度是空格数），制表符缩进时为「制表符长度」
/// （宽度是一个制表符占的列数）。
pub fn indent_size_title(indent: Indent) -> &'static str {
    match indent {
        Indent::Spaces(_) => t!("menu-indent-size"),
        Indent::Tabs => t!("menu-tab-size"),
    }
}

/// 移到新分栏的菜单项：面板在右侧（`right`）时各栏上下排，移到下方，否则移到右侧。
pub fn move_group_command(right: bool) -> MenuCommand {
    match right {
        true => MenuCommand::MoveTerminalDown,
        false => MenuCommand::MoveTerminalRight,
    }
}

/// 菜单中的一行：一条命令（带是否可用），分隔线，图标网格，或悬停时展开的子菜单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// 一条命令，布尔值表示是否可用。
    Item(MenuCommand, bool),
    /// 按住 `⌥` 时代替前一项显示的命令（系统菜单的备选项），布尔值表示是否可用。
    Alternate(MenuCommand, bool),
    /// 分隔线。
    Separator,
    /// 分组标题（不可选中）。
    Header(String),
    /// 子菜单，参数为标题和子项。
    Submenu(String, Vec<MenuEntry>),
    /// 顶部横排图标网格，每项为一条可用命令。
    Grid(Vec<MenuCommand>),
}

impl MenuEntry {
    /// 菜单 `entries` 里第 `tag` 个命令：按显示顺序从 1 起数，子菜单与网格里的也数进去，分隔线和
    /// 子菜单的标题不算，0 和超出的编号是「没有」。
    ///
    /// 系统菜单上每一项的编号（`NSMenuItem` 的 tag）就是该序号（`App::prepare_menu` 按同样
    /// 的顺序编）。选中以后按弹出时记下的这份菜单（[`ContextMenu`]）找回命令，编号只在这一个
    /// 菜单里有意义。
    pub fn command_at(entries: &[MenuEntry], tag: isize) -> Option<MenuCommand> {
        fn walk(entries: &[MenuEntry], seen: &mut isize, tag: isize) -> Option<MenuCommand> {
            for entry in entries {
                match entry {
                    MenuEntry::Item(command, _) | MenuEntry::Alternate(command, _) => {
                        *seen += 1;
                        if *seen == tag {
                            return Some(*command);
                        }
                    }
                    MenuEntry::Submenu(_, items) => {
                        if let Some(command) = walk(items, seen, tag) {
                            return Some(command);
                        }
                    }
                    MenuEntry::Grid(commands) => {
                        for command in commands {
                            *seen += 1;
                            if *seen == tag {
                                return Some(*command);
                            }
                        }
                    }
                    MenuEntry::Separator | MenuEntry::Header(_) => {}
                }
            }
            None
        }
        walk(entries, &mut 0, tag)
    }

    /// `entries`（含子菜单与图标网格）中是否包含可用的 `command`。
    pub(super) fn offers(entries: &[MenuEntry], command: MenuCommand) -> bool {
        entries.iter().any(|entry| match entry {
            MenuEntry::Item(c, enabled) | MenuEntry::Alternate(c, enabled) => {
                *c == command && *enabled
            }
            MenuEntry::Submenu(_, items) => MenuEntry::offers(items, command),
            MenuEntry::Grid(commands) => commands.contains(&command),
            MenuEntry::Separator | MenuEntry::Header(_) => false,
        })
    }
}
