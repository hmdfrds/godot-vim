//! `set` lines for the options Godot owns in a config.
//!
//! Godot owns indentation, so an `expandtab`, `shiftwidth` or `tabstop`
//! value is replaced at the next engine entry (`controller::indent`), and
//! vim-core skips the Insert options Godot's typing decides
//! (`indent::HOST_OWNED`, `'whichwrap'`'s `[` and `]`). The load names each
//! such set (for the first three, one that differs from Godot's), with its
//! file and line, once per file content per project. The rest of the line
//! still applies.

use vim_core::execution::ConfigCommand;
use vim_core::grammar::types::{ExCommand, SetAssignment};
use vim_core::primitives::OptionValue;

use super::policy::extract_option_name_from_token;
use crate::controller::indent::{Indent, GODOT_INDENT_CONTROL};

/// The `vimrc_option_warning` section of the notice ledger
/// (`settings::notices`): per project, the content hash that last warned.
pub(crate) const NOTICE_SECTION: &str = "vimrc_option_warning";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Option3 {
    ExpandTab,
    ShiftWidth,
    TabStop,
    /// One of `indent::HOST_OWNED`, which has no value of Godot's to match.
    Insert,
    /// `'whichwrap'` with a `[` or `]` flag.
    WhichWrap,
}

impl Option3 {
    fn named(name: &str) -> Option<Self> {
        match name {
            "et" | "expandtab" => Some(Self::ExpandTab),
            "sw" | "shiftwidth" => Some(Self::ShiftWidth),
            "ts" | "tabstop" => Some(Self::TabStop),
            "sts" | "softtabstop" | "sta" | "smarttab" | "ai" | "autoindent" | "si"
            | "smartindent" | "cin" | "cindent" => Some(Self::Insert),
            "ww" | "whichwrap" => Some(Self::WhichWrap),
            _ => None,
        }
    }

    fn godots(self, godot: Indent) -> Option<OptionValue> {
        match self {
            Self::ExpandTab => Some(OptionValue::Bool(godot.expandtab)),
            Self::ShiftWidth => Some(OptionValue::Unsigned(godot.shiftwidth)),
            Self::TabStop => Some(OptionValue::Unsigned(godot.tabstop)),
            Self::Insert | Self::WhichWrap => None,
        }
    }
}

/// Whether a `'whichwrap'` argument's text names a flag Godot owns.
fn names_owned_flag(value: &str) -> bool {
    value
        .chars()
        .any(|c| crate::controller::indent::HOST_OWNED_WHICHWRAP.contains(&c))
}

/// One indent option a config command sets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IndentSet {
    pub(crate) file: String,
    pub(crate) line: u32,
    /// As written, without a `no` or `inv` prefix.
    pub(crate) name: String,
    option: Option3,
    /// `None` when the result depends on the value before (`et!`, `sw+=2`).
    value: Option<OptionValue>,
}

/// The indent options `command` sets, if it is a `:set`, `:setlocal` or
/// `:setglobal` (a `:let &sw` arrives as the `:set` it amounts to).
pub(crate) fn sets_of(command: &ConfigCommand<'_>) -> Vec<IndentSet> {
    let (ExCommand::Set { assignments }
    | ExCommand::SetLocal { assignments }
    | ExCommand::SetGlobal { assignments }) = command.command
    else {
        return Vec::new();
    };
    assignments
        .iter()
        .filter_map(|assignment| {
            if let SetAssignment::Assign(name, value)
            | SetAssignment::Append(name, value)
            | SetAssignment::Remove(name, value)
            | SetAssignment::Prepend(name, value) = assignment
            {
                let name = extract_option_name_from_token(name.as_str());
                if Option3::named(name) == Some(Option3::WhichWrap) {
                    return names_owned_flag(value.as_str()).then(|| IndentSet {
                        file: command.file.to_owned(),
                        line: command.line,
                        name: name.to_owned(),
                        option: Option3::WhichWrap,
                        value: None,
                    });
                }
            }
            let (token, value) = match assignment {
                SetAssignment::SetBool(name) => (name.as_str(), Some(OptionValue::Bool(true))),
                SetAssignment::UnsetBool(name) => (name.as_str(), Some(OptionValue::Bool(false))),
                SetAssignment::Assign(name, value) => {
                    let name = name.as_str();
                    if Option3::named(extract_option_name_from_token(name)) == Some(Option3::Insert)
                    {
                        (name, None)
                    } else {
                        // A value that does not parse is an error the load reports.
                        let n = value.as_str().trim().parse::<usize>().ok()?;
                        // vim-core keeps both at least 1 (`vim_options.rs`).
                        (name, Some(OptionValue::Unsigned(n.max(1))))
                    }
                }
                SetAssignment::ToggleBool(name)
                | SetAssignment::Append(name, _)
                | SetAssignment::Remove(name, _)
                | SetAssignment::Prepend(name, _) => (name.as_str(), None),
                SetAssignment::InvertBool(name) => (&**name, None),
                // `sw&` is E319 in vim-core, which the load reports.
                _ => return None,
            };
            let name = extract_option_name_from_token(token);
            let option = Option3::named(name).filter(|o| *o != Option3::WhichWrap)?;
            Some(IndentSet {
                file: command.file.to_owned(),
                line: command.line,
                name: name.to_owned(),
                option,
                value,
            })
        })
        .collect()
}

/// `{file}:{line}: '{name}' ignored: ...` for each indentation set whose
/// value differs from Godot's, or cannot be known before it runs.
pub(crate) fn ignored_lines(sets: &[IndentSet], godot: Indent) -> Vec<String> {
    sets.iter()
        .filter(|set| set.option != Option3::WhichWrap)
        .filter(|set| set.value.is_none() || set.value != set.option.godots(godot))
        .map(|set| {
            format!(
                "{}:{}: '{}' ignored: Godot sets indentation ({GODOT_INDENT_CONTROL})",
                set.file, set.line, set.name
            )
        })
        .collect()
}

/// `{file}:{line}: ...` for each `'whichwrap'` set naming `[` or `]`: not
/// an indent option, so not counted with them.
pub(crate) fn whichwrap_lines(sets: &[IndentSet]) -> Vec<String> {
    sets.iter()
        .filter(|set| set.option == Option3::WhichWrap)
        .map(|set| {
            format!(
                "{}:{}: '{}' flags [ and ] are always on: Godot's Left and Right go past the \
                 ends of a line in Insert mode; the other flags apply",
                set.file, set.line, set.name
            )
        })
        .collect()
}

/// A hash of a config's text that stays the same across runs and versions
/// (64-bit FNV-1a), for the notice ledger.
pub(crate) fn content_hash(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// The warnings to show for a file whose content hashes to `hash`, given
/// the hash the ledger holds for this project. Returns them and the hash to
/// store, if any: the same content warns once.
pub(crate) fn once_per_content(
    lines: Vec<String>,
    hash: &str,
    stored: Option<&str>,
) -> (Vec<String>, Option<String>) {
    if lines.is_empty() || stored == Some(hash) {
        return (Vec::new(), None);
    }
    (lines, Some(hash.to_owned()))
}

#[cfg(test)]
mod tests {
    use vim_core::execution::ConfigText;

    use super::*;
    use crate::config::policy::{LoadPolicy, Tier};
    use crate::config::source::{status, Loaded};
    use crate::controller::{LoadReport, VimController};
    use crate::settings::ProjectVimrc;
    use crate::types::StatusMessage;

    const FILE: &str = "user://.godot-vimrc";
    const TABS_4: Indent = Indent {
        expandtab: false,
        shiftwidth: 4,
        tabstop: 4,
    };

    /// `text` loaded as the user's vimrc; the report gets the warnings
    /// against Godot's `TABS_4`, as `GodotVimCore::load_vimrc` adds them.
    fn load(text: &str) -> (VimController, LoadReport) {
        let mut policy = LoadPolicy::new(ProjectVimrc::Sandbox);
        let mut controller = VimController::new();
        let config = ConfigText::new(FILE, text).with_trust(Tier::Trusted.tag());
        let mut report = controller.load_config(config, &mut policy);
        for line in ignored_lines(&policy.take_indent_sets(), TABS_4) {
            report.warn(line);
        }
        (controller, report)
    }

    fn warning(line: u32, name: &str) -> String {
        format!("{FILE}:{line}: '{name}' ignored: Godot sets indentation ({GODOT_INDENT_CONTROL})")
    }

    #[test]
    fn the_indent_option_is_named_with_its_line_and_the_rest_applies() {
        let (controller, report) = load("set nu\nset sw=2 tw=80");
        assert_eq!(report.lines, [warning(2, "sw")]);
        assert_eq!(report.warnings, 1);
        assert_eq!(controller.engine().options().textwidth(), 80);
    }

    #[test]
    fn the_warning_is_counted_in_the_status_line() {
        let (_, report) = load("set sw=2 tw=80");
        let loaded = Loaded::Sourced {
            errors: report.errors,
            refused: report.refused,
            ignored_panel_lines: 0,
            ignored_options: report.warnings,
        };
        assert_eq!(
            status(FILE, loaded),
            StatusMessage::Error(
                format!("{FILE}: 1 option ignored: Godot sets indentation; see Output").into()
            )
        );
    }

    #[test]
    fn godots_own_values_are_silent() {
        let (_, report) = load("set noet sw=4 tabstop=4\nsetlocal ts=4");
        assert!(report.lines.is_empty(), "{:?}", report.lines);
    }

    #[test]
    fn every_spelling_that_can_differ_is_named() {
        let (_, report) = load(
            "set expandtab\nset shiftwidth=8\nset ts=2\nset et!\nset sw+=4\n\
             setglobal invet\nlet &sw = 3",
        );
        assert_eq!(
            report.lines,
            [
                warning(1, "expandtab"),
                warning(2, "shiftwidth"),
                warning(3, "ts"),
                warning(4, "et"),
                warning(5, "sw"),
                warning(6, "et"),
                warning(7, "shiftwidth"),
            ]
        );
    }

    #[test]
    fn a_sourced_file_is_named_by_its_own_name() {
        let mut policy = LoadPolicy::new(ProjectVimrc::Sandbox);
        let mut controller = VimController::new();
        let config =
            ConfigText::new("user://extra.vim", "\n\nset sw=8").with_trust(Tier::Trusted.tag());
        let _ = controller.load_config(config, &mut policy);
        assert_eq!(
            ignored_lines(&policy.take_indent_sets(), TABS_4),
            ["user://extra.vim:3: 'sw' ignored: Godot sets indentation \
              (Editor Settings > Text Editor > Behavior > Indent, or Edit > Indentation)"]
        );
    }

    /// vim-core judges only the commands that run, so a `set` in a false
    /// `:if` branch is not recorded and not named.
    #[test]
    fn a_set_in_a_false_if_branch_is_not_named() {
        let (controller, report) = load("if 0\nset sw=2\nendif\nif 1\nset ts=2\nendif");
        assert_eq!(report.lines, [warning(5, "ts")]);
        assert_eq!(
            controller.engine().options().shiftwidth(),
            VimController::new().engine().options().shiftwidth(),
            "not run"
        );
    }

    #[test]
    fn a_refused_set_is_not_named() {
        let mut policy = LoadPolicy::new(ProjectVimrc::Sandbox);
        let mut controller = VimController::new();
        let config = ConfigText::new(FILE, "set sw=2 shell=x").with_trust(Tier::Sandbox.tag());
        let report = controller.load_config(config, &mut policy);
        assert_eq!(report.refused, 1);
        assert!(policy.take_indent_sets().is_empty());
    }

    /// vim-core skips the owned option with a warning effect, which the
    /// load takes without asserting; the line is named once, and `sw` is
    /// named as before.
    #[test]
    fn an_owned_insert_option_is_named_and_skipped() {
        let (controller, report) = load("set sts=4 sw=2");
        assert_eq!(report.lines, [warning(1, "sts"), warning(1, "sw")]);
        assert_eq!(report.warnings, 2);
        assert_eq!(controller.engine().options().softtabstop(), 0);
    }

    #[test]
    fn every_owned_insert_option_is_named() {
        let (_, report) = load("set ai\nset nosi cin\nset sta\nset softtabstop=2\nset ts=4");
        assert_eq!(
            report.lines,
            [
                warning(1, "ai"),
                warning(2, "si"),
                warning(2, "cin"),
                warning(3, "sta"),
                warning(4, "softtabstop"),
            ]
        );
    }

    #[test]
    fn a_whichwrap_line_is_named_only_for_the_owned_flags() {
        let mut policy = LoadPolicy::new(ProjectVimrc::Sandbox);
        let mut controller = VimController::new();
        let config =
            ConfigText::new(FILE, "set ww=b,s,h\nset ww+=[,]").with_trust(Tier::Trusted.tag());
        let report = controller.load_config(config, &mut policy);
        let sets = policy.take_indent_sets();
        assert!(ignored_lines(&sets, TABS_4).is_empty());
        assert_eq!(
            whichwrap_lines(&sets),
            [format!(
                "{FILE}:2: 'ww' flags [ and ] are always on: Godot's Left and Right go past \
                 the ends of a line in Insert mode; the other flags apply"
            )]
        );
        assert_eq!(report.warnings, 0);
        assert_eq!(controller.engine().options().whichwrap(), "b,s,h,[,]");
    }

    #[test]
    fn the_same_content_warns_once() {
        let lines = vec![warning(1, "sw")];
        let hash = content_hash("set sw=2");
        let (shown, store) = once_per_content(lines.clone(), &hash, None);
        assert_eq!(shown, lines);
        assert_eq!(store.as_deref(), Some(hash.as_str()));

        let (shown, store) = once_per_content(lines.clone(), &hash, Some(&hash));
        assert!(shown.is_empty(), "second load");
        assert_eq!(store, None);

        let changed = content_hash("set sw=3");
        assert_ne!(changed, hash);
        let (shown, _) = once_per_content(lines.clone(), &changed, Some(&hash));
        assert_eq!(shown, lines, "new content");
    }

    #[test]
    fn the_content_hash_is_stable() {
        // 64-bit FNV-1a of "a" (the published test vector).
        assert_eq!(content_hash("a"), "af63dc4c8601ec8c");
        assert_eq!(content_hash(""), "cbf29ce484222325");
    }
}
