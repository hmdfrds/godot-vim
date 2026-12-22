//! `expandtab`, `shiftwidth` and `tabstop` follow Godot.
//!
//! Godot owns indentation (Editor Settings > Text Editor > Behavior > Indent
//! and Edit > Indentation), so the engine holds a copy of the CodeEdit's.
//! [`follow`] brings the copy up to date before every engine entry, and
//! [`refuse`] puts it back at the end of an entry whose commands changed it.

use vim_core::execution::VimEngine;
use vim_core::primitives::{OptionId, OptionValue};

use crate::state::ShellState;

/// Godot's indent, or the engine's effective copy of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Indent {
    pub(crate) expandtab: bool,
    pub(crate) shiftwidth: usize,
    pub(crate) tabstop: usize,
}

impl Indent {
    /// The engine's values with buffer and window overrides applied.
    pub(crate) fn of_engine(engine: &VimEngine) -> Self {
        let unsigned = |id| match engine.effective_option(id) {
            OptionValue::Unsigned(n) => n,
            _ => 0,
        };
        Self {
            expandtab: engine.effective_option(OptionId::ExpandTab) == OptionValue::Bool(true),
            shiftwidth: unsigned(OptionId::ShiftWidth),
            tabstop: unsigned(OptionId::TabStop),
        }
    }

    fn options(self) -> [(OptionId, OptionValue, &'static str); 3] {
        [
            (
                OptionId::ExpandTab,
                OptionValue::Bool(self.expandtab),
                "expandtab",
            ),
            (
                OptionId::ShiftWidth,
                OptionValue::Unsigned(self.shiftwidth),
                "shiftwidth",
            ),
            (
                OptionId::TabStop,
                OptionValue::Unsigned(self.tabstop),
                "tabstop",
            ),
        ]
    }
}

/// What [`follow`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Followed {
    /// The engine already held Godot's indent.
    Same,
    /// Godot's indent moved since the last follow (Convert Indent, the
    /// settings dialog), and the engine took it.
    Godot,
    /// Godot's did not move but the engine's had: a config sourced between
    /// entries, or a buffer's restored local value.
    Engine,
}

/// Write `live` the way `:set` does, in the current buffer and in every
/// saved one, so no local value can bring an old indent back.
fn write_everywhere(engine: &mut VimEngine, state: &mut ShellState, live: Indent) {
    for (id, value, _) in live.options() {
        engine.set_option(id, &value);
        for saved in state.saved_engine_states_mut() {
            saved.clear_local_option(id);
        }
    }
}

/// Make the engine's indent Godot's, silently. The record of the last
/// indent followed tells which side moved, for the log.
pub(crate) fn follow(engine: &mut VimEngine, state: &mut ShellState, live: Indent) -> Followed {
    let godot_moved = state.synced_indent() != Some(live);
    let engine_moved = Indent::of_engine(engine) != live;
    state.set_synced_indent(Some(live));
    if !godot_moved && !engine_moved {
        return Followed::Same;
    }
    write_everywhere(engine, state, live);
    if godot_moved {
        Followed::Godot
    } else {
        Followed::Engine
    }
}

/// At the end of an entry: put back any indent option the entry's commands
/// changed. Returns the names of those options, if any.
pub(crate) fn refuse(
    engine: &mut VimEngine,
    state: &mut ShellState,
    live: Indent,
) -> Option<Vec<&'static str>> {
    let now = Indent::of_engine(engine);
    let changed: Vec<&'static str> = now
        .options()
        .into_iter()
        .zip(live.options())
        .filter(|((_, ours, _), (_, godots, _))| ours != godots)
        .map(|(_, (_, _, name))| name)
        .collect();
    if changed.is_empty() {
        return None;
    }
    write_everywhere(engine, state, live);
    state.set_synced_indent(Some(live));
    Some(changed)
}

/// The Insert options Godot's typing decides. vim-core skips a `:set` of
/// one with a warning; `expandtab`, `shiftwidth` and `tabstop` are not
/// among them, because the engine needs Godot's values and [`refuse`]
/// names Godot's control.
pub(crate) const HOST_OWNED: [&str; 5] = [
    "softtabstop",
    "smarttab",
    "autoindent",
    "smartindent",
    "cindent",
];

/// The `'whichwrap'` flags Godot decides: Left and Right at a line's ends in
/// Insert mode, which always wrap (`text_edit.cpp`, `_move_caret_left`).
pub(crate) const HOST_OWNED_WHICHWRAP: [char; 2] = ['[', ']'];

/// [`HOST_OWNED`] and [`HOST_OWNED_WHICHWRAP`] as vim-core takes them.
fn host_owned() -> vim_core::execution::HostOwnedOptions {
    let mut owned = vim_core::execution::HostOwnedOptions::new();
    for name in HOST_OWNED {
        if let Err(error) = owned.own(name) {
            log::error!("host-owned option {name}: {error}");
        }
    }
    for flag in HOST_OWNED_WHICHWRAP {
        if let Err(error) = owned.own_whichwrap_flag(flag) {
            log::error!("host-owned whichwrap flag {flag}: {error}");
        }
    }
    owned
}

/// Give `engine` the options Godot owns, with the `'whichwrap'` flags on: a
/// replay moves the caret as the live key did.
pub(crate) fn own_options(engine: &mut VimEngine) {
    engine.set_host_owned_options(host_owned());
    let mut value = engine.options().whichwrap().to_owned();
    for flag in HOST_OWNED_WHICHWRAP {
        if !engine.options().whichwrap_has(flag) {
            if !value.is_empty() {
                value.push(',');
            }
            value.push(flag);
        }
    }
    engine.options_mut().set_whichwrap(value);
}

/// The start of vim-core's warning for a skipped owned option
/// (`executor_ex.rs`, `apply_set_assignments`).
pub(crate) const OWNED_WARNING_PREFIX: &str = "Owned by the editor, not set: ";

/// Where Godot's indent is set, as its menus name it.
pub(crate) const GODOT_INDENT_CONTROL: &str =
    "Editor Settings > Text Editor > Behavior > Indent, or Edit > Indentation";

/// The status line for a refused change. `edited`: the same entry also
/// changed the text, with the refused value in force.
pub(crate) fn refusal_message(names: &[&str], edited: bool) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("'{n}'")).collect();
    let (list, verb) = match quoted.as_slice() {
        [one] => (one.clone(), "follows"),
        [init @ .., last] => (format!("{} and {last}", init.join(", ")), "follow"),
        [] => (String::new(), "follow"),
    };
    let mut text = format!("{list} {verb} Godot: {GODOT_INDENT_CONTROL}");
    if edited {
        text.push_str("; the text was changed before it was restored, u undoes that");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `smarttab` is one of Vim's options vim-core may lack; it is owned by
    /// name all the same.
    #[test]
    fn every_host_owned_option_is_taken() {
        let owned = host_owned();
        for name in HOST_OWNED {
            assert!(owned.owns(name), "{name}");
        }
        for short in ["sts", "sta", "ai", "si", "cin"] {
            assert!(owned.owns(short), "{short}");
        }
        for flag in HOST_OWNED_WHICHWRAP {
            assert!(owned.owns_whichwrap_flag(flag), "{flag}");
        }
        assert!(!owned.owns_whichwrap_flag('h'));
        for name in ["et", "sw", "ts"] {
            assert!(!owned.owns(name), "{name} follows Godot instead");
        }
    }

    /// No `:set` turns Godot's two flags off; the others are the user's.
    #[test]
    fn the_owned_whichwrap_flags_stay_on() {
        for (set, value) in [
            ("ww=b,s,h", "b,s,h,[,]"),
            ("ww=", "[,]"),
            ("ww-=[", "b,s,[,]"),
            ("ww+=h", "b,s,[,],h"),
            ("ww&", "b,s,[,]"),
        ] {
            let mut h = crate::testing::Harness::new("one\n");
            assert_eq!(h.engine().options().whichwrap(), "b,s,[,]");
            h.feed(&format!(":set {set}<CR>"));
            assert_eq!(h.engine().options().whichwrap(), value, ":set {set}");
        }
    }

    /// A typed `:set` of an owned option is skipped with vim-core's warning,
    /// and the rest of the line applies.
    #[test]
    fn a_typed_set_of_an_owned_option_is_skipped() {
        let mut h = crate::testing::Harness::new("one\n");
        h.feed(":set sts=4 tw=30<CR>");
        assert_eq!(h.engine().options().softtabstop(), 0);
        assert_eq!(h.engine().options().textwidth(), 30);
        let crate::types::StatusMessage::Info(bar) = h.status() else {
            panic!("{:?}", h.status());
        };
        assert!(bar.starts_with(OWNED_WARNING_PREFIX), "{bar}");
        assert!(bar.contains("softtabstop"), "{bar}");
    }
}
