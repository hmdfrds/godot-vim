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
