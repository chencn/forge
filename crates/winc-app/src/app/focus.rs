//! 键盘焦点所在的控件。

/// 键盘焦点所在的区域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Editor,
    Tree,
    /// 文件树上方的过滤框。
    TreeFilter,
    /// 查找条的查找输入。
    Search,
    /// 查找条第二行的替换输入。
    Replace,
    /// 跳转条，或文件树中输入名字的那一行。
    Prompt,
    /// 侧栏搜索面板的查找输入。
    GlobalQuery,
    /// 侧栏搜索面板的替换输入。
    GlobalReplace,
    /// 侧栏搜索面板的「包含」输入。
    GlobalInclude,
    /// 侧栏搜索面板的「排除」输入。
    GlobalExclude,
    /// 侧栏搜索面板的结果列表。
    Results,
    /// 终端面板。
    Terminal,
    /// 终端的查找条。
    TerminalFind,
    /// 终端标签上的重命名输入框。
    TerminalRename,
    /// 快速打开的输入框（⌘P）。
    Picker,
    /// 在文件中查找的对话框的查询输入框。
    SearchDialog,
    /// 在文件中查找的对话框的文件掩码输入框。
    SearchMask,
    /// 在文件中查找的对话框的「排除」输入框。
    SearchExclude,
    /// 辅助栏的「搜索」标签中的结果列表。
    SearchDock,
    /// 设置浮层中正在编辑的字体名输入框。
    Setting,
    /// 设置浮层已打开且没有输入框在编辑：方向键在设置项之间移动并修改值。
    Settings,
    /// 设置中「快捷键」页的搜索框。
    KeySearch,
    /// 设置中「插件」页的筛选框。
    PluginSearch,
    /// 设置浮层分类栏顶部的搜索框。
    SettingsSearch,
    /// 侧栏提交视图的提交信息输入框。
    CommitMessage,
    /// 侧栏提交视图的改动列表。
    CommitList,
    /// 文件视图底部大纲的符号列表。
    Outline,
    /// 日志标签列表标题栏的筛选输入框。
    LogFilter,
    /// 日志标签左侧标题栏的分支、标签搜索输入框。
    LogBranchSearch,
    /// Git 面板中的日志（面板模式下日志获得焦点时）。
    GitPanel,
    /// 功能对话框（新建工作树）里的输入框。
    Dialog,
    /// 插件运行时输入对话框。
    PluginInput,
    /// 文件标签页上的内联重命名输入框。
    TabRename,
    /// 当前插件页面上持有页面焦点的输入框。
    PageField,
    /// 侧栏中的插件页面：按键在按钮、链接和输入框之间移动焦点并滚动页面。
    SidebarPage,
    /// 编辑区右边面板中的插件页面，按键的处理同侧栏中的页面。
    PanelPage,
    /// 终端停靠栏中的插件页面，按键的处理同侧栏中的页面。
    DockPage,
    /// 文件树下方收缩栏中的插件页面，按键的处理同侧栏中的页面。
    SectionPage(winc_editor::DocumentId),
    /// 调试面板或问题面板最大化时占位，避免按键与输入法写入被遮挡的编辑区。
    Debug,
    /// Maven 工具窗口的自定义执行目标输入框。
    MavenGoal,
    /// Maven 工具窗口的添加 profile 输入框。
    MavenProfile,
}

impl Focus {
    /// 是否由某个输入框持有焦点（光标闪烁、输入法、剪贴板都按输入框处理）。
    pub fn is_field(self) -> bool {
        !matches!(
            self,
            Focus::Editor
                | Focus::GitPanel
                | Focus::Tree
                | Focus::Results
                | Focus::SearchDock
                | Focus::Settings
                | Focus::CommitList
                | Focus::Outline
                | Focus::Terminal
                | Focus::SidebarPage
                | Focus::PanelPage
                | Focus::DockPage
                | Focus::SectionPage(_)
                | Focus::Debug
        )
    }

    /// 是否由侧栏搜索面板持有焦点（四个输入框或结果列表）。
    pub fn in_panel(self) -> bool {
        matches!(
            self,
            Focus::GlobalQuery
                | Focus::GlobalReplace
                | Focus::GlobalInclude
                | Focus::GlobalExclude
                | Focus::Results
        )
    }
    /// 是否由终端面板持有焦点（网格、查找框、标签上的重命名输入框）。
    pub fn in_terminal(self) -> bool {
        matches!(
            self,
            Focus::Terminal | Focus::TerminalFind | Focus::TerminalRename
        )
    }
}
