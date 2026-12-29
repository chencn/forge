//! 配置文件：各平台的路径、JSON 解析、范围校验和写回。
//!
//! [`Config`] 是用户编写的用户级配置（各平台的路径见 [`config_path`]），项目级配置见
//! [`Config::load_project`]；[`State`] 是程序维护的运行状态，存在 [`state_path`] 指向的
//! `state.json` 中。写入都先写临时文件并落盘，再改名覆盖。

mod config;
mod lsp_command;
pub use lsp_command::LspCommand;
pub mod files;
mod font;
mod json;
pub mod plugin;
mod problem;
pub use problem::{ConfigProblem, LspOptionsError};
mod project;
mod run;
pub use run::split_tool_command;
mod state;
mod version;

pub use config::{
    AiProtocol, AppIcon, AutoPair, AutoPairs, AutoSave, BackgroundFit, Backup, BracketGuides,
    CommandConflict, Config, ConfigFile, CursorStyle, ENVIRONMENT_SELECT, FolderDrop, ForwardPort,
    Imported, LogPlacement, LspServer, NO_TOOL, OptionAsMeta, OutlinePosition, PathSeparator,
    PullMode, RemoteHost, RenderWhitespace, Saved, SearchStyle, SmoothCaret, SplitPosition,
    StartupView, TerminalRightClick, TextWidth, ThemeChoice, TreeSortOrder, VimClipboard,
    VimMapMode, VimMapping, WorktreeOpen, add_settings_sections, config_path, export_config,
    import_config, move_server_options, plugins_dir, project_config_path, server_settings_span,
    themes_dir,
};
pub use font::{FontRequest, font_list, parse_font_features, resolve_font, resolve_font_list};
pub use json::Json;
pub use project::{
    PROJECT_EXTENSION, PROJECT_EXTENSIONS, ProjectError, ProjectFolder, ProjectKind, idea_folders,
    is_project_file, parse_project, project_kind, read_project, write_project,
};
pub use run::{
    DebugConfig, DebugDraft, DependsOrder, LoadedConfigs, RunConfig, RunPlanError,
    add_debug_config, affects_detected_configs, create_run_configs, debug_draft,
    detected_run_configs, drafts_debug, load_run_configs, parse_run_configs, python_tool,
    resolve_run_plan, run_configs_path,
};
pub use state::writer as state_writer;
pub use state::{
    ApprovalKey, AuxKind, AuxPanel, AuxSearch, AuxSession, BADGE_COLORS, Changelist,
    ChangelistNameError, DEFAULT_BOTTOM_PANEL_HEIGHT, FilePlace, LspState, MAX_COMMIT_MESSAGES,
    MAX_PLACES, MAX_PLUGIN_INPUT_PROJECTS, MAX_RECENT, MAX_RECENT_FILES, MAX_SESSIONS, PageTab,
    PaneNode, PanelSizes, PluginSource, PluginUpdate, RECENT_IN_MENU, RegistrySource,
    RegistryStatus, RepoChangelists, Session, SessionPane, SessionPanes, SessionRepositories,
    SessionSection, SettingsView, State, Tab, TerminalEditor, TerminalGroup, TerminalSession,
    WindowFrame, state_path, terminal_outputs_dir,
};
pub use version::compare_versions;
