//! 设置页中随状态列出的行。

use super::*;

/// 设置页中随状态列出的行：格式化页的各语言，Vim 分组下与快捷键冲突的键。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Listed {
    /// 「格式化工具」一组列出的语言 id。
    pub format: Vec<&'static str>,
    /// Some 表示有待导入的主题，值表示已有同名用户主题。
    pub theme_import: Option<bool>,
    /// 「修复工具」一组列出的语言 id。
    pub fix: Vec<&'static str>,
    /// 「服务器」一组列出的各行：（语言 id，该语言的第几个服务器）。语言包括配置了命令的、已安装的
    /// 插件提供服务器的，以及在设置中加入的。
    pub lsp: Vec<(&'static str, usize)>,
    /// 「调试适配器」一组列出的适配器的类型。
    pub debug_adapters: Vec<&'static str>,
    /// 插件为各语言提供的服务器：（语言 id，服务器名称），搜索设置时按名称查找。
    pub lsp_names: Vec<(&'static str, String)>,
    /// 已安装的插件行数。
    pub plugins: usize,
    /// 各插件行的说明。
    pub plugin_details: Vec<String>,
    /// 各插件声明的设置项列表。
    pub plugin_values: Vec<Vec<PluginValueRow>>,
    /// 各插件记住的运行时输入展示数据。
    pub plugin_inputs: Vec<PluginInputsListed>,
    /// 当前展开详情的插件序号。
    pub plugin_page: Option<usize>,
    /// 各插件详情页的头部与状态展示数据。
    pub plugin_details_page: Vec<PluginPageRow>,
    /// 当前项目名称（用于插件输入作用域说明）。
    pub plugin_project: Option<String>,
    /// 各插件的详细说明段落。
    pub plugin_detail_text: Vec<String>,
    /// 各插件设置页「提供」一组列出的贡献。
    pub plugin_provides: Vec<Vec<ProvidesLine>>,
    /// 各插件设置页「后台命令」一组的内容。
    pub plugin_runs: Vec<PluginRunsListed>,
    /// 打开着的插件设置页「按钮与命令」一组的各行。
    pub plugin_shown: Vec<PluginShownLine>,
    /// 打开着的插件未开启时「按钮与命令」一组标题下方的说明。
    pub plugin_shown_note: Option<String>,
    /// 打开着的插件设置页「打开文件」一组的各行。
    pub plugin_file_pages: Vec<PluginFilePageLine>,
    /// 插件页当前搜索词（已转小写）。
    pub plugin_filter: String,
    /// 插件页当前筛选的分类，`None` 时不按分类筛选。
    pub plugin_category: Option<winc_config::plugin::Category>,
    /// 插件页当前主标签（已安装 / 市场）。
    pub plugin_tab: PluginTab,
    /// 「市场」右侧详情区的当前子标签（详情 / 包含插件）。
    pub market_detail_tab: MarketDetailTab,
    /// 「已安装」右侧详情区的当前子标签（概览 / 设置 / 快捷键 / 运行记录）。
    pub installed_detail_tab: InstalledDetailTab,
    /// 「市场」分栏中当前选中的社区插件序号。
    pub selected_community: usize,
    /// 「已安装」分栏中当前选中的已安装插件序号。
    pub selected_installed: usize,
    /// 符合搜索词和分类的已安装插件序号。
    pub installed_matches: Vec<usize>,
    /// 已安装插件行的显示顺序：开启的插件在前，其余在后，各组内保持插件目录中的顺序。
    pub installed_order: Vec<usize>,
    /// 符合搜索词和分类的市场插件序号。
    pub community_matches: Vec<usize>,
    /// 市场插件列表当前加载状态。
    pub community: CommunityView,
    /// 各插件设置页中「快捷键」一组列出的行。
    pub plugin_keys: Vec<PluginKeysListed>,
    /// 插件设置页「需要的程序」一组列出的行，在后台查找后更新查找结果。
    pub plugin_required: Option<RequiredListed>,
    /// 「快捷键冲突」一组列出的键：与 `Ctrl` 组合、Vim 有命令、编辑区也有快捷键的字符。Vim
    /// 模式关闭时为空，不列出这一组。
    pub vim_keys: Vec<char>,
    /// 「生成提交信息」开关是否开启：关闭时隐藏提交信息提示词、AI 接口与请求头设置。
    pub ai_commit_enabled: bool,
    /// 「请求头」一组列出的请求头名称，即 `ai.headers` 中的各项，按名称排列。
    pub ai_headers: Vec<&'static str>,
    /// 插件为某些语言开启了保存时格式化时「保存时格式化」一行的说明。
    pub format_on_save_note: Option<String>,
    /// 打开的目录所在的远端主机（连接时输入的写法），在本机时为 `None`。为 `Some` 时远程页列出
    /// 这台主机的设置，格式化页和语言服务器页编辑这台主机的命令。
    pub remote_host: Option<&'static str>,
    /// 「默认环境变量」一组列出的变量名，即 `remote.env` 中的各项，按名称排列。
    pub remote_env: Vec<&'static str>,
    /// 「环境变量」一组列出的变量名，即 `remote_host` 的 `env` 中的各项，按名称排列。
    pub host_env: Vec<&'static str>,
    /// 已信任的 Git 仓库列表：（目录名，完整路径），用于 Git 设置页撤销单个或清除全部。
    pub git_trusted_repos: Vec<(String, String)>,
}

/// 设置项和组标题只保存 `&'static str`，[`kept`] 交出的文字记在这里，同一文字只保留一份。
static KEPT: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

/// 返回与 `text` 相同、在程序运行期间一直有效的文字。用于随配置变化的名称（请求头、环境变量、
/// 主机），数量以用户填写过的文字为限。
pub fn kept(text: &str) -> &'static str {
    let mut known = KEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&found) = known.iter().find(|&&found| found == text) {
        return found;
    }
    let found: &'static str = text.to_owned().leak();
    known.push(found);
    found
}
impl Listed {
    /// 语言服务器的一行 `setting` 的语言是否有名称含有 `query`（小写）的服务器。
    pub fn names_server(&self, setting: Setting, query: &str) -> bool {
        matches!(setting, Setting::LspCommand(id, _) if (self.lsp_names.iter())
            .any(|(language, name)| *language == id && name.to_lowercase().contains(query)))
    }

    /// 返回设置项 `setting` 的说明。「保存时格式化」有随插件变化的说明时用它；已信任仓库显示完整路径。
    pub fn description(&self, setting: Setting) -> Option<Cow<'_, str>> {
        match (setting, &self.format_on_save_note) {
            (Setting::FormatOnSave, Some(note)) => Some(Cow::Borrowed(note)),
            (Setting::GitTrustedRepo(i), _) => self
                .git_trusted_repos
                .get(i)
                .map(|(_, path)| Cow::Borrowed(path.as_str())),
            _ => setting.description(),
        }
    }
}
