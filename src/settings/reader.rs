//! Settings reader — reads all GodotVim settings from `EditorSettings` into a
//! typed Rust snapshot, with fallback to defaults on missing or wrong-type values.

use godot::classes::EditorSettings;
use godot::prelude::*;

use vim_core::keymap::KeyEvent;

use super::{
    defaults, keys, CursorSettings, FileAccessScope, InccommandMode, LineNumberMode, ProjectVimrc,
    SettingsSnapshot, ShellExecution, StatusBarColors,
};

/// Read all GodotVim settings from `EditorSettings` into a typed [`SettingsSnapshot`].
///
/// Every field is read independently with its own fallback, so a single
/// corrupt or missing key never poisons the rest of the snapshot. This is
/// important because users can hand-edit `editor_settings-*.tres` or
/// downgrade the plugin, leaving stale/missing keys behind.
pub(crate) fn read_all(settings: &EditorSettings) -> SettingsSnapshot {
    SettingsSnapshot {
        log_level: crate::logging::LogLevel::from_setting(&read_enum_string(
            settings,
            keys::LOG_LEVEL,
            defaults::LOG_LEVEL,
            defaults::LOG_LEVEL_OPTIONS,
        )),
        enabled: read_bool(settings, keys::ENABLED, defaults::ENABLED),
        scrolloff: read_int(settings, keys::SCROLLOFF, defaults::SCROLLOFF),
        textwidth: read_int(settings, keys::TEXTWIDTH, defaults::TEXTWIDTH),
        clipboard_enabled: read_bool(
            settings,
            keys::CLIPBOARD_ENABLED,
            defaults::CLIPBOARD_ENABLED,
        ),
        ignorecase: read_bool(settings, keys::IGNORECASE, defaults::IGNORECASE),
        smartcase: read_bool(settings, keys::SMARTCASE, defaults::SMARTCASE),
        filetype_plugin: read_bool(settings, keys::FILETYPE_PLUGIN, defaults::FILETYPE_PLUGIN),
        vim_keys_priority: read_bool(
            settings,
            keys::VIM_KEYS_PRIORITY,
            defaults::VIM_KEYS_PRIORITY,
        ),
        back_as_escape: read_bool(settings, keys::BACK_AS_ESCAPE, defaults::BACK_AS_ESCAPE),
        engine_insert: read_bool(settings, keys::ENGINE_INSERT, false),
        godot_undo: crate::controller::undo_route::GodotUndoMode::parse(&read_string(
            settings,
            keys::GODOT_UNDO,
            "",
        )),
        code_complete_enabled: read_bool(
            settings,
            keys::CODE_COMPLETE_ENABLED,
            defaults::CODE_COMPLETE_ENABLED,
        ),
        line_number_mode: read_line_number_mode(settings),
        show_line_numbers: read_bool(
            settings,
            keys::SHOW_LINE_NUMBERS,
            defaults::SHOW_LINE_NUMBERS,
        ),
        inccommand: read_inccommand(settings),
        highlight_yank_duration: read_int(
            settings,
            keys::HIGHLIGHT_YANK_DURATION,
            defaults::HIGHLIGHT_YANK_DURATION,
        )
        .max(0)
        .min(u32::MAX as i64) as u32,
        cursor: CursorSettings {
            normal: read_color(settings, keys::CURSOR_NORMAL, defaults::cursor_normal()),
            insert: read_color(settings, keys::CURSOR_INSERT, defaults::cursor_insert()),
            visual: read_color(settings, keys::CURSOR_VISUAL, defaults::cursor_visual()),
            replace: read_color(settings, keys::CURSOR_REPLACE, defaults::cursor_replace()),
            operator: read_color(settings, keys::CURSOR_OPERATOR, defaults::cursor_operator()),
            command: read_color(settings, keys::CURSOR_COMMAND, defaults::cursor_command()),
            enabled: read_bool(settings, keys::CURSOR_ENABLED, defaults::CURSOR_ENABLED),
            lerp_speed: sanitize_lerp_speed(read_float(
                settings,
                keys::CURSOR_LERP_SPEED,
                defaults::CURSOR_LERP_SPEED,
            )),
            underline_height: read_float(
                settings,
                keys::CURSOR_UNDERLINE_HEIGHT,
                defaults::CURSOR_UNDERLINE_HEIGHT,
            ),
        },
        status_bar: StatusBarColors {
            normal_bg: read_color(
                settings,
                keys::STATUS_BAR_NORMAL_BG,
                defaults::status_bar_normal_bg(),
            ),
            insert_bg: read_color(
                settings,
                keys::STATUS_BAR_INSERT_BG,
                defaults::status_bar_insert_bg(),
            ),
            visual_bg: read_color(
                settings,
                keys::STATUS_BAR_VISUAL_BG,
                defaults::status_bar_visual_bg(),
            ),
            replace_bg: read_color(
                settings,
                keys::STATUS_BAR_REPLACE_BG,
                defaults::status_bar_replace_bg(),
            ),
            command_bg: read_color(
                settings,
                keys::STATUS_BAR_COMMAND_BG,
                defaults::status_bar_command_bg(),
            ),
            recording_bg: read_color(
                settings,
                keys::STATUS_BAR_RECORDING_BG,
                defaults::status_bar_recording_bg(),
            ),
            text_fg: read_color(
                settings,
                keys::STATUS_BAR_TEXT_FG,
                defaults::status_bar_text_fg(),
            ),
            error_fg: read_color(
                settings,
                keys::STATUS_BAR_ERROR_FG,
                defaults::status_bar_error_fg(),
            ),
        },
        timeoutlen: read_int(settings, keys::TIMEOUTLEN, defaults::TIMEOUTLEN),
        passthrough_keys: read_passthrough_keys(settings),
        config_file_path: read_string(settings, keys::CONFIG_FILE_PATH, defaults::CONFIG_FILE_PATH),
        shell_execution: read_shell_execution(settings),
        file_access_scope: read_file_access_scope(settings),
        project_vimrc: read_project_vimrc(settings),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Per-type reading helpers
// ─────────────────────────────────────────────────────────────────────────────

/// Which of a key's values to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// What Godot's own editor uses: `get_setting` returns a project's
    /// `editor_overrides/` entry first (editor_settings.cpp, `get_setting`).
    Effective,
    /// The user's stored value: `Object::get` reaches `EditorSettings::_get`,
    /// which no project override changes.
    Stored,
}

impl Source {
    fn for_key(key: &str) -> Self {
        if keys::USER_ONLY.contains(&key) {
            Self::Stored
        } else {
            Self::Effective
        }
    }
}

fn fetch(settings: &EditorSettings, key: &str) -> Variant {
    match Source::for_key(key) {
        Source::Effective => settings.get_setting(key),
        Source::Stored => settings.get(key),
    }
}

/// Generic typed read with fallback. The `type_name` parameter is only used
/// in the warning log message — Godot's `Variant` doesn't expose its type
/// name in a way that's useful for diagnostics.
fn read_setting<T: FromGodot>(
    settings: &EditorSettings,
    key: &str,
    type_name: &str,
    default: T,
) -> T {
    if !settings.has_setting(key) {
        return default;
    }
    let variant = fetch(settings, key);
    match variant.try_to::<T>() {
        Ok(v) => v,
        Err(_) => {
            log::warn!(
                "Setting '{}' has unexpected type (expected {}), using default",
                key,
                type_name,
            );
            default
        }
    }
}

/// `1 - exp(-k*dt)` needs a finite k >= 1. k == 0 makes the weight 0, so
/// `current_pos` never advances and `dist.length_squared() > 0.25` stays true
/// forever: the overlay freezes with blink suppressed. k < 0 makes the weight
/// negative and the cursor accelerates away from the target. The Inspector
/// cannot produce either; a hand-edited editor_settings-*.tres can.
fn sanitize_lerp_speed(v: f64) -> f64 {
    if v.is_finite() && v >= defaults::CURSOR_LERP_SPEED_MIN {
        return v;
    }
    log::warn!(
        "Setting '{}' has out-of-range value {}, using default {}",
        keys::CURSOR_LERP_SPEED,
        v,
        defaults::CURSOR_LERP_SPEED,
    );
    defaults::CURSOR_LERP_SPEED
}

/// Read on every arm through `get_setting`, as Godot's `EDITOR_GET` does, so a
/// project override applies at once. Quiet on a bad value, since it runs per
/// typed character.
pub(crate) fn code_complete_delay(settings: &EditorSettings) -> f64 {
    if !settings.has_setting(keys::CODE_COMPLETE_DELAY) {
        return defaults::CODE_COMPLETE_DELAY;
    }
    let value = settings.get_setting(keys::CODE_COMPLETE_DELAY);
    delay_seconds(value.try_to::<f64>().ok(), value.try_to::<i64>().ok())
}

/// The setting as the float or int it holds. A Timer refuses a wait time of
/// zero, and the Editor Settings slider stops at 0.01.
fn delay_seconds(float: Option<f64>, int: Option<i64>) -> f64 {
    match float.or_else(|| int.map(|i| i as f64)) {
        Some(delay) if delay.is_finite() => delay.max(0.01),
        _ => defaults::CODE_COMPLETE_DELAY,
    }
}

fn read_bool(settings: &EditorSettings, key: &str, default: bool) -> bool {
    read_setting(settings, key, "bool", default)
}

fn read_int(settings: &EditorSettings, key: &str, default: i64) -> i64 {
    read_setting(settings, key, "int", default)
}

fn read_float(settings: &EditorSettings, key: &str, default: f64) -> f64 {
    read_setting::<f64>(settings, key, "float", default)
}

fn read_color(settings: &EditorSettings, key: &str, default: Color) -> Color {
    read_setting(settings, key, "Color", default)
}

fn read_string(settings: &EditorSettings, key: &str, default: &str) -> String {
    read_enum_string(settings, key, default, &[])
}

/// Read a string setting that may be stored as an integer index.
///
/// **Why this exists:** godot-vim v0.8.19 registered its enum settings as
/// `INT` with an ENUM hint (`src/bridge/settings/registration.rs` at that
/// tag), so a user's `editor_settings-*.tres` can still hold an ordinal
/// (issue #14 shows `line_number_mode = 1`). Godot itself stores a STRING
/// enum as the label (`EditorPropertyTextEnum`). Both must read correctly.
///
/// - **String variant**: returned directly.
/// - **Int variant**: mapped back to the label via `options` (must match the
///   comma-separated list passed to `register_enum`). Out-of-range indices
///   fall through to the default.
///
/// `options` may be empty for free-form string settings (passthrough keys,
/// config file path), in which case only the string path is attempted.
fn read_enum_string(
    settings: &EditorSettings,
    key: &str,
    default: &str,
    options: &[&str],
) -> String {
    if !settings.has_setting(key) {
        return default.to_owned();
    }
    let variant = fetch(settings, key);

    // An ordinal from v0.8.19's INT registration (issue #14). Check the type
    // first: `try_to::<GString>()` would succeed on an INT via Godot's
    // implicit conversion, returning "5" instead of "Trace".
    if variant.get_type() == godot::builtin::VariantType::INT && !options.is_empty() {
        if let Ok(idx) = variant.try_to::<i64>() {
            if let Some(label) = usize::try_from(idx).ok().and_then(|i| options.get(i)) {
                return (*label).to_owned();
            }
        }
    }

    // String path: first launch (value is still a string) or hand-edited .tres.
    if let Ok(v) = variant.try_to::<GString>() {
        return v.to_string();
    }

    log::warn!(
        "Setting '{}' has unexpected type (expected string), using default",
        key,
    );
    default.to_owned()
}

fn read_line_number_mode(settings: &EditorSettings) -> LineNumberMode {
    read_parsed_enum(
        settings,
        keys::LINE_NUMBER_MODE,
        defaults::LINE_NUMBER_MODE,
        defaults::LINE_NUMBER_MODE_OPTIONS,
        |s| match s {
            "None" => Some(LineNumberMode::None),
            "Absolute" => Some(LineNumberMode::Absolute),
            "Relative" => Some(LineNumberMode::Relative),
            "Hybrid" => Some(LineNumberMode::Hybrid),
            _ => None,
        },
    )
}

/// Parse the comma-separated passthrough key list into `Vec<KeyEvent>`.
/// Invalid tokens are warned and skipped so one typo doesn't break all passthrough.
fn read_passthrough_keys(settings: &EditorSettings) -> Vec<KeyEvent> {
    let raw = read_string(settings, keys::PASSTHROUGH_KEYS, defaults::PASSTHROUGH_KEYS);
    if raw.trim().is_empty() {
        return Vec::new();
    }
    raw.split(',')
        .filter_map(|token| {
            let token = token.trim();
            if token.is_empty() {
                return None;
            }
            match KeyEvent::from_vim_notation(token) {
                Some(key) => Some(key),
                None => {
                    log::warn!(
                        "Ignoring unrecognized passthrough key '{}' in setting '{}'",
                        token,
                        keys::PASSTHROUGH_KEYS,
                    );
                    None
                }
            }
        })
        .collect()
}

fn read_inccommand(settings: &EditorSettings) -> InccommandMode {
    read_parsed_enum(
        settings,
        keys::INCCOMMAND,
        defaults::INCCOMMAND,
        defaults::INCCOMMAND_OPTIONS,
        |s| match s {
            "nosplit" => Some(InccommandMode::Nosplit),
            "off" => Some(InccommandMode::Off),
            _ => None,
        },
    )
}

/// Read a string-backed enum setting, parsing via `parse` after handling
/// Godot's int-ordinal storage quirk (see [`read_enum_string`]).
/// Returns `T::default()` with a warning on unrecognized values.
fn read_parsed_enum<T: Default>(
    settings: &EditorSettings,
    key: &str,
    default_str: &str,
    options: &[&str],
    parse: impl Fn(&str) -> Option<T>,
) -> T {
    let value = read_enum_string(settings, key, default_str, options);
    parse(value.as_str()).unwrap_or_else(|| {
        log::warn!(
            "Setting '{}' has unrecognized value '{}', using default: {}",
            key,
            value,
            default_str
        );
        T::default()
    })
}

fn read_shell_execution(settings: &EditorSettings) -> ShellExecution {
    read_parsed_enum(
        settings,
        keys::SHELL_EXECUTION,
        defaults::SHELL_EXECUTION,
        defaults::SHELL_EXECUTION_OPTIONS,
        |s| match s {
            "Enabled" => Some(ShellExecution::Enabled),
            "Disabled" => Some(ShellExecution::Disabled),
            _ => None,
        },
    )
}

fn read_file_access_scope(settings: &EditorSettings) -> FileAccessScope {
    read_parsed_enum(
        settings,
        keys::FILE_ACCESS_SCOPE,
        defaults::FILE_ACCESS_SCOPE,
        defaults::FILE_ACCESS_SCOPE_OPTIONS,
        |s| match s.replace(' ', "").as_str() {
            "ProjectOnly" => Some(FileAccessScope::ProjectOnly),
            "Unrestricted" => Some(FileAccessScope::Unrestricted),
            _ => None,
        },
    )
}

fn read_project_vimrc(settings: &EditorSettings) -> ProjectVimrc {
    read_parsed_enum(
        settings,
        keys::PROJECT_VIMRC,
        defaults::PROJECT_VIMRC,
        defaults::PROJECT_VIMRC_OPTIONS,
        |s| match s {
            "Disabled" => Some(ProjectVimrc::Disabled),
            "Sandbox" => Some(ProjectVimrc::Sandbox),
            "Trusted" => Some(ProjectVimrc::Trusted),
            _ => None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_security_keys_and_the_config_path_ignore_project_overrides() {
        for key in [
            keys::PROJECT_VIMRC,
            keys::SHELL_EXECUTION,
            keys::FILE_ACCESS_SCOPE,
            keys::CONFIG_FILE_PATH,
        ] {
            assert_eq!(Source::for_key(key), Source::Stored, "{key}");
        }
    }

    #[test]
    fn every_other_setting_honours_project_overrides() {
        for key in [
            keys::LOG_LEVEL,
            keys::ENABLED,
            keys::TEXTWIDTH,
            keys::PASSTHROUGH_KEYS,
            keys::CODE_COMPLETE_ENABLED,
        ] {
            assert_eq!(Source::for_key(key), Source::Effective, "{key}");
        }
    }

    #[test]
    fn lerp_speed_in_range_passes_through() {
        assert_eq!(sanitize_lerp_speed(25.0), 25.0);
        assert_eq!(sanitize_lerp_speed(1.0), 1.0);
        assert_eq!(sanitize_lerp_speed(500.0), 500.0);
        // `or_greater` lets a user type past the slider ceiling.
        assert_eq!(sanitize_lerp_speed(5000.0), 5000.0);
    }

    #[test]
    fn lerp_speed_below_floor_falls_back() {
        // k == 0 would freeze the overlay short of the snap gate forever.
        assert_eq!(sanitize_lerp_speed(0.0), defaults::CURSOR_LERP_SPEED);
        assert_eq!(sanitize_lerp_speed(0.5), defaults::CURSOR_LERP_SPEED);
        // k < 0 makes the lerp weight negative and the cursor diverge.
        assert_eq!(sanitize_lerp_speed(-5.0), defaults::CURSOR_LERP_SPEED);
    }

    #[test]
    fn code_complete_delay_is_seconds_with_a_floor() {
        let fallback = defaults::CODE_COMPLETE_DELAY;
        // (what, as a float, as an int, seconds)
        let rows: &[(&str, Option<f64>, Option<i64>, f64)] = &[
            ("a float", Some(0.5), None, 0.5),
            ("an int", None, Some(2), 2.0),
            ("the slider floor", Some(0.01), None, 0.01),
            ("zero is clamped", Some(0.0), None, 0.01),
            ("an int zero is clamped", None, Some(0), 0.01),
            ("negative is clamped", Some(-1.0), None, 0.01),
            ("NaN", Some(f64::NAN), None, fallback),
            ("infinity", Some(f64::INFINITY), None, fallback),
            ("neither a float nor an int", None, None, fallback),
        ];
        for (what, float, int, want) in rows {
            assert_eq!(delay_seconds(*float, *int), *want, "{what}");
        }
    }

    #[test]
    fn lerp_speed_non_finite_falls_back() {
        assert_eq!(sanitize_lerp_speed(f64::NAN), defaults::CURSOR_LERP_SPEED);
        assert_eq!(
            sanitize_lerp_speed(f64::INFINITY),
            defaults::CURSOR_LERP_SPEED
        );
        assert_eq!(
            sanitize_lerp_speed(f64::NEG_INFINITY),
            defaults::CURSOR_LERP_SPEED
        );
    }
}
