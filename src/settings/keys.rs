//! EditorSettings key path constants for all GodotVim settings.
//!
//! The `plugins/GodotVim/` prefix is a Godot convention: `EditorSettings` uses
//! the slash-separated path as a hierarchy, so these keys appear as a dedicated
//! collapsible section in Editor > Editor Settings. Changing the prefix would
//! orphan any previously-saved user values.

// ─────────────────────────────────────────────────────────────────────────────
// Top-level
// ─────────────────────────────────────────────────────────────────────────────

/// The prefix every user-visible GodotVim setting shares.
pub(crate) const PREFIX: &str = "plugins/GodotVim/";

pub(crate) const LOG_LEVEL: &str = "plugins/GodotVim/log_level";

/// The revision the stored settings have been migrated to (see
/// `registration::SETTINGS_REVISION`). Not a user setting: the leading
/// underscore keeps it out of the inspector, and Godot always saves such
/// keys.
pub(crate) const SETTINGS_REVISION: &str = "_plugins/GodotVim/settings_revision";
pub(crate) const ENABLED: &str = "plugins/GodotVim/enabled";

// ─────────────────────────────────────────────────────────────────────────────
// Editor behavior
// ─────────────────────────────────────────────────────────────────────────────

// tabstop, shiftwidth, expandtab: not registered here — Godot's CodeEdit
// is the source of truth for indent settings. Synced in plugin/attach.rs.

pub(crate) const SCROLLOFF: &str = "plugins/GodotVim/editor/scrolloff";
pub(crate) const TEXTWIDTH: &str = "plugins/GodotVim/editor/textwidth";
pub(crate) const CLIPBOARD_ENABLED: &str = "plugins/GodotVim/editor/clipboard_enabled";
pub(crate) const IGNORECASE: &str = "plugins/GodotVim/editor/ignorecase";
pub(crate) const SMARTCASE: &str = "plugins/GodotVim/editor/smartcase";
/// Vim's `:filetype plugin on|off`: run the per-language `:setlocal` lines.
pub(crate) const FILETYPE_PLUGIN: &str = "plugins/GodotVim/editor/filetype_plugin";
pub(crate) const LINE_NUMBER_MODE: &str = "plugins/GodotVim/editor/line_number_mode";
pub(crate) const INCCOMMAND: &str = "plugins/GodotVim/editor/inccommand";
pub(crate) const HIGHLIGHT_YANK_DURATION: &str = "plugins/GodotVim/editor/highlight_yank_duration";

// ─────────────────────────────────────────────────────────────────────────────
// Cursor colors
// ─────────────────────────────────────────────────────────────────────────────

pub(crate) const CURSOR_NORMAL: &str = "plugins/GodotVim/cursor/normal_mode_color";
pub(crate) const CURSOR_INSERT: &str = "plugins/GodotVim/cursor/insert_mode_color";
pub(crate) const CURSOR_VISUAL: &str = "plugins/GodotVim/cursor/visual_mode_color";
pub(crate) const CURSOR_REPLACE: &str = "plugins/GodotVim/cursor/replace_mode_color";
pub(crate) const CURSOR_OPERATOR: &str = "plugins/GodotVim/cursor/operator_mode_color";
pub(crate) const CURSOR_COMMAND: &str = "plugins/GodotVim/cursor/command_mode_color";

// ─────────────────────────────────────────────────────────────────────────────
// Cursor behavior
// ─────────────────────────────────────────────────────────────────────────────

pub(crate) const CURSOR_ENABLED: &str = "plugins/GodotVim/cursor/enabled";

pub(crate) const CURSOR_LERP_SPEED: &str = "plugins/GodotVim/cursor/lerp_speed";
pub(crate) const CURSOR_UNDERLINE_HEIGHT: &str = "plugins/GodotVim/cursor/underline_height";

// ─────────────────────────────────────────────────────────────────────────────
// Key mapping
// ─────────────────────────────────────────────────────────────────────────────

pub(crate) const TIMEOUTLEN: &str = "plugins/GodotVim/mapping/timeoutlen";
pub(crate) const CONFIG_FILE_PATH: &str = "plugins/GodotVim/mapping/config_file_path";

// ─────────────────────────────────────────────────────────────────────────────
// Native Godot settings (read-only — NOT registered by GodotVim)
// ─────────────────────────────────────────────────────────────────────────────

/// Whether the user wants code completion to auto-trigger as they type.
/// This is Godot's native EditorSetting, not a GodotVim setting.
pub(crate) const CODE_COMPLETE_ENABLED: &str = "text_editor/completion/code_complete_enabled";

/// Godot's own Show Line Numbers, which CodeTextEditor applies to each tab.
pub(crate) const SHOW_LINE_NUMBERS: &str = "text_editor/appearance/gutters/show_line_numbers";

/// Seconds from a typed character to the popup Godot opens for it.
pub(crate) const CODE_COMPLETE_DELAY: &str = "text_editor/completion/code_complete_delay";

// ─────────────────────────────────────────────────────────────────────────────
// Input
// ─────────────────────────────────────────────────────────────────────────────

pub(crate) const PASSTHROUGH_KEYS: &str = "plugins/GodotVim/input/passthrough_keys";
/// Keys Vim acts on go to Vim even when Godot binds them too; off gives
/// such a key to Godot.
pub(crate) const VIM_KEYS_PRIORITY: &str = "plugins/GodotVim/input/vim_keys_priority";
/// Android only: the Back key and gesture back act as Esc.
pub(crate) const BACK_AS_ESCAPE: &str = "plugins/GodotVim/input/back_as_escape";

/// Hidden (never registered, so not in the inspector): the engine types
/// Insert mode, as 1.x did, instead of Godot. For 2.0.x triage only, set
/// from a script; stored per Godot minor, as every Editor Setting is.
/// `:vimdebug engineinsert` overrides it for the editor run.
pub(crate) const ENGINE_INSERT: &str = "plugins/GodotVim/debug/engine_insert";

/// Hidden, as `ENGINE_INSERT` is: what Godot's own undo and redo do to
/// Vim's undo history, `off`, `shadow` or `on`. Unset is the build's
/// default. `:vimdebug godotundo` overrides it for the editor run.
pub(crate) const GODOT_UNDO: &str = "plugins/GodotVim/debug/godot_undo";

// ─────────────────────────────────────────────────────────────────────────────
// Security
// ─────────────────────────────────────────────────────────────────────────────

pub(crate) const SHELL_EXECUTION: &str = "plugins/GodotVim/security/shell_execution";
pub(crate) const FILE_ACCESS_SCOPE: &str = "plugins/GodotVim/security/file_access_scope";
pub(crate) const PROJECT_VIMRC: &str = "plugins/GodotVim/security/project_vimrc";

/// Keys only the user's own Editor Settings decide. A project's
/// `editor_overrides/` entry for one is ignored, so a committed project.godot
/// cannot loosen the vimrc policy, enable `:!`, widen file access or name a
/// vimrc that is trusted at every tier.
pub(crate) const USER_ONLY: [&str; 4] = [
    PROJECT_VIMRC,
    SHELL_EXECUTION,
    FILE_ACCESS_SCOPE,
    CONFIG_FILE_PATH,
];

// ─────────────────────────────────────────────────────────────────────────────
// Status bar colors
// ─────────────────────────────────────────────────────────────────────────────

pub(crate) const STATUS_BAR_NORMAL_BG: &str = "plugins/GodotVim/status_bar/normal_bg";
pub(crate) const STATUS_BAR_INSERT_BG: &str = "plugins/GodotVim/status_bar/insert_bg";
pub(crate) const STATUS_BAR_VISUAL_BG: &str = "plugins/GodotVim/status_bar/visual_bg";
pub(crate) const STATUS_BAR_REPLACE_BG: &str = "plugins/GodotVim/status_bar/replace_bg";
pub(crate) const STATUS_BAR_COMMAND_BG: &str = "plugins/GodotVim/status_bar/command_bg";
pub(crate) const STATUS_BAR_RECORDING_BG: &str = "plugins/GodotVim/status_bar/recording_bg";
pub(crate) const STATUS_BAR_TEXT_FG: &str = "plugins/GodotVim/status_bar/text_fg";
pub(crate) const STATUS_BAR_ERROR_FG: &str = "plugins/GodotVim/status_bar/error_fg";
