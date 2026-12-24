//! What Godot binds a key to, read from the Editor Settings and the
//! InputMap once and cached until the settings change.
//!
//! "User-assigned" is an event the user added to a shortcut reachable
//! from the script editor. Editor shortcuts are exact on every version: on
//! 4.6+ `EditorSettings.get_shortcut()` carries the defaults in meta
//! `original`; 4.5 has no shortcut API, so its `get("shortcuts")` lists the
//! changed entries with all their events (editor_settings.cpp:176-189 at
//! 4.5-stable), and the kept defaults are taken out again through the menu
//! Shortcuts' meta `original`. Built-in `ui_*` overrides carry no
//! `original` (editor_settings.cpp:1996-2001 at 4.6.3-stable): their
//! defaults are the initial values of the project settings `input/ui_*`
//! (project_settings.cpp `_add_builtin_input_map()`).
//!
//! A built-in action counts only where it acts in a script ([`Scope`]).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use godot::classes::{
    EditorInterface, EditorSettings, InputEvent, InputEventKey, InputMap, MenuBar, Node, Os,
    PopupMenu, ProjectSettings, Shortcut,
};
use godot::global::Key;
use godot::prelude::*;
use vim_core::keymap::{Key as VimKey, KeyEvent};

/// Shortcut paths whose shortcuts act while the script editor has focus.
/// The shader editor uses `script_text_editor/` too, and from 4.7 its own
/// preview keys (text_shader_editor.cpp).
const REACHABLE: [&str; 4] = [
    "script_editor/",
    "script_text_editor/",
    "shader_text_editor/",
    "editor/",
];

/// The line operations `CodeTextEditor::input` runs at the `_input` stage,
/// before any `gui_input` (code_editor.cpp:897-921 at 4.5-stable;
/// `join_lines` from 4.7).
pub(crate) const LINE_OPS: [&str; 6] = [
    "script_text_editor/move_up",
    "script_text_editor/move_down",
    "script_text_editor/delete_line",
    "script_text_editor/join_lines",
    "script_text_editor/duplicate_selection",
    "script_text_editor/duplicate_lines",
];

/// The CodeEdit function a line shortcut runs (`CodeTextEditor::input`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineOp {
    MoveUp,
    MoveDown,
    Delete,
    DuplicateSelection,
    DuplicateLines,
}

impl LineOp {
    /// `None` for `join_lines` too: the 4.5 API has no such method.
    fn of_shortcut(name: &str) -> Option<Self> {
        Some(match name {
            "script_text_editor/move_up" => Self::MoveUp,
            "script_text_editor/move_down" => Self::MoveDown,
            "script_text_editor/delete_line" => Self::Delete,
            "script_text_editor/duplicate_selection" => Self::DuplicateSelection,
            "script_text_editor/duplicate_lines" => Self::DuplicateLines,
            _ => return None,
        })
    }
}

/// The keys of the line operations, as the engine names them.
pub(crate) type LineKeys = Rc<[(KeyEvent, LineOp)]>;

/// Whether two names are the same key: a letter with a modifier may come in
/// either case, by whether the platform sent its character.
pub(crate) fn same_key(a: KeyEvent, b: KeyEvent) -> bool {
    a == b
        || matches!(
            (a.key(), b.key()),
            (VimKey::Char(x), VimKey::Char(y))
                if a.modifiers() == b.modifiers()
                    && !a.modifiers().is_empty()
                    && x.eq_ignore_ascii_case(&y)
        )
}

/// Godot's actions that type or delete text in a TextEdit.
pub(crate) const TEXT_ACTIONS: [&str; 13] = [
    "ui_text_newline",
    "ui_text_newline_blank",
    "ui_text_newline_above",
    "ui_text_backspace",
    "ui_text_backspace_word",
    "ui_text_backspace_all_to_left",
    "ui_text_delete",
    "ui_text_delete_word",
    "ui_text_delete_all_to_right",
    "ui_text_indent",
    "ui_text_dedent",
    "ui_cut",
    "ui_paste",
];

/// Where a built-in action acts in the script (text_edit.cpp and
/// code_edit.cpp `gui_input()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// A command, in every mode.
    Command,
    /// It types, deletes or moves the caret: in Insert and Replace.
    Typing,
}

const COMMAND_ACTIONS: [&str; 19] = [
    "ui_undo",
    "ui_redo",
    "ui_cut",
    "ui_copy",
    "ui_paste",
    "ui_menu",
    "ui_focus_mode",
    "ui_swap_input_direction",
    "ui_unicode_start",
    "ui_text_select_all",
    "ui_text_select_word_under_caret",
    "ui_text_add_selection_for_next_occurrence",
    "ui_text_skip_selection_for_next_occurrence",
    "ui_text_clear_carets_and_selection",
    "ui_text_caret_add_above",
    "ui_text_caret_add_below",
    "ui_text_scroll_up",
    "ui_text_scroll_down",
    "ui_text_toggle_insert_mode",
];

const TYPING_ACTIONS: [&str; 23] = [
    "ui_text_newline",
    "ui_text_newline_blank",
    "ui_text_newline_above",
    "ui_text_backspace",
    "ui_text_backspace_word",
    "ui_text_backspace_all_to_left",
    "ui_text_delete",
    "ui_text_delete_word",
    "ui_text_delete_all_to_right",
    "ui_text_indent",
    "ui_text_dedent",
    "ui_text_caret_left",
    "ui_text_caret_right",
    "ui_text_caret_word_left",
    "ui_text_caret_word_right",
    "ui_text_caret_up",
    "ui_text_caret_down",
    "ui_text_caret_line_start",
    "ui_text_caret_line_end",
    "ui_text_caret_page_up",
    "ui_text_caret_page_down",
    "ui_text_caret_document_start",
    "ui_text_caret_document_end",
];

impl Scope {
    /// `None` for an action that does nothing in a script without a popup:
    /// lists, dialogs, focus, and the completion popup's own keys, which
    /// `actions::surface` reads while it is open.
    pub(crate) fn of_action(name: &str) -> Option<Self> {
        if COMMAND_ACTIONS.contains(&name) {
            Some(Self::Command)
        } else if TYPING_ACTIONS.contains(&name) {
            Some(Self::Typing)
        } else {
            None
        }
    }
}

const CTRL: u8 = 1;
const ALT: u8 = 2;
const SHIFT: u8 = 4;
const META: u8 = 8;

/// A key with exact modifiers, by keycode or, for a shortcut stored by
/// position, by physical keycode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Combo {
    code: i64,
    physical: bool,
    mods: u8,
}

impl Combo {
    pub(crate) const fn new(
        code: i64,
        physical: bool,
        ctrl: bool,
        alt: bool,
        shift: bool,
        meta: bool,
    ) -> Self {
        let mut mods = 0;
        if ctrl {
            mods |= CTRL;
        }
        if alt {
            mods |= ALT;
        }
        if shift {
            mods |= SHIFT;
        }
        if meta {
            mods |= META;
        }
        Self {
            code,
            physical,
            mods,
        }
    }

    /// How a shortcut or action stores the event.
    pub(crate) fn of_binding(event: &Gd<InputEventKey>) -> Option<Self> {
        let (code, physical) = if event.get_keycode() == Key::NONE {
            (event.get_physical_keycode(), true)
        } else {
            (event.get_keycode(), false)
        };
        (code != Key::NONE).then(|| {
            Self::new(
                code.ord().into(),
                physical,
                event.is_ctrl_pressed(),
                event.is_alt_pressed(),
                event.is_shift_pressed(),
                event.is_meta_pressed(),
            )
        })
    }

    /// The key as the engine names it, for messages.
    pub(crate) fn key_event(self) -> Option<KeyEvent> {
        let code = Key::try_from_ord(i32::try_from(self.code).ok()?)?;
        crate::bridge::input::translate_key(
            code,
            code,
            0,
            self.mods & CTRL != 0,
            self.mods & ALT != 0,
            self.mods & SHIFT != 0,
            self.mods & META != 0,
        )
    }

    /// The two ways a typed event can match a binding.
    pub(crate) fn of_typed(event: &Gd<InputEventKey>) -> [Self; 2] {
        let mods = |code: Key, physical| {
            Self::new(
                code.ord().into(),
                physical,
                event.is_ctrl_pressed(),
                event.is_alt_pressed(),
                event.is_shift_pressed(),
                event.is_meta_pressed(),
            )
        };
        [
            mods(event.get_keycode(), false),
            mods(event.get_physical_keycode(), true),
        ]
    }
}

/// One editor shortcut as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShortcutRead {
    /// Its path, such as `script_text_editor/toggle_comment`.
    pub(crate) name: String,
    /// What the Shortcuts dialog shows, when Godot named it.
    pub(crate) label: String,
    pub(crate) events: Vec<Combo>,
    /// The defaults, when Godot recorded them.
    pub(crate) original: Option<Vec<Combo>>,
}

/// The keys of a built-in action as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActionRead {
    pub(crate) name: String,
    /// The keys it has now.
    pub(crate) events: Vec<Combo>,
    /// Those the user gave it.
    pub(crate) added: Vec<Combo>,
}

/// What Godot binds, for the route.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Bindings {
    /// Keys the user gave a shortcut or a command, with its name.
    user: HashMap<Combo, String>,
    bound: HashSet<Combo>,
    /// The same for the actions that type.
    user_typing: HashSet<Combo>,
    bound_typing: HashSet<Combo>,
    /// By key, the position in [`LINE_OPS`] of the operation Godot runs.
    line_ops: HashMap<Combo, usize>,
    line_keys: LineKeys,
    /// Keys a reachable editor shortcut binds, with the names of every
    /// such shortcut.
    shortcuts: HashMap<Combo, String>,
}

/// `Label (path)`, or whichever of the two Godot gave.
fn display_name(path: &str, label: &str) -> String {
    match (path.is_empty(), label.is_empty()) {
        (false, false) => format!("\"{label}\" ({path})"),
        (true, _) => format!("\"{label}\""),
        (false, true) => path.to_owned(),
    }
}

impl Bindings {
    /// From what was read. `shortcuts` are reachable editor shortcuts;
    /// `kept` are default events a 4.5 menu Shortcut still has, with the
    /// item's name (`None` on 4.6+, whose shortcuts carry their own
    /// defaults); `actions` the built-in `ui_*` actions; `line_ops` the
    /// events of [`LINE_OPS`], by position there.
    pub(crate) fn build(
        shortcuts: &[ShortcutRead],
        kept: Option<&HashMap<Combo, String>>,
        actions: &[ActionRead],
        line_ops: &[(usize, Combo)],
    ) -> Self {
        let mut user = HashMap::new();
        let mut names: HashMap<Combo, Vec<String>> = HashMap::new();
        let mut bound: HashSet<Combo> = HashSet::new();
        let mut user_typing = HashSet::new();
        let mut bound_typing = HashSet::new();
        if let Some(kept) = kept {
            bound.extend(kept.keys().copied());
            for (combo, name) in kept {
                names
                    .entry(*combo)
                    .or_default()
                    .push(display_name("", name));
            }
        }
        for shortcut in shortcuts {
            let name = display_name(&shortcut.name, &shortcut.label);
            bound.extend(shortcut.events.iter().copied());
            for event in &shortcut.events {
                names.entry(*event).or_default().push(name.clone());
            }
            let added = shortcut
                .events
                .iter()
                .filter(|e| match (&shortcut.original, kept) {
                    (Some(original), _) => !original.contains(e),
                    (None, Some(kept)) => !kept.contains_key(e),
                    (None, None) => true,
                });
            for event in added {
                user.entry(*event).or_insert_with(|| name.clone());
            }
        }
        for action in actions {
            match Scope::of_action(&action.name) {
                Some(Scope::Command) => {
                    bound.extend(action.events.iter().copied());
                    for event in &action.added {
                        user.entry(*event).or_insert_with(|| action.name.clone());
                    }
                }
                Some(Scope::Typing) => {
                    let godots = |e: &&Combo| !vim_does_the_same(&action.name, **e);
                    bound_typing.extend(action.events.iter().filter(godots).copied());
                    user_typing.extend(action.added.iter().filter(godots).copied());
                }
                None => {}
            }
        }
        let mut ops: HashMap<Combo, usize> = HashMap::new();
        for &(at, combo) in line_ops {
            // Godot runs the first operation the key is bound to.
            ops.entry(combo)
                .and_modify(|first| *first = at.min(*first))
                .or_insert(at);
        }
        let line_keys = ops
            .iter()
            .filter_map(|(combo, &at)| {
                Some((combo.key_event()?, LineOp::of_shortcut(LINE_OPS[at])?))
            })
            .collect();
        Self {
            user,
            bound,
            user_typing,
            bound_typing,
            line_ops: ops,
            line_keys,
            shortcuts: names
                .into_iter()
                .map(|(combo, mut list)| {
                    list.sort();
                    list.dedup();
                    (combo, list.join(" and "))
                })
                .collect(),
        }
    }

    pub(crate) fn user_assigned(&self, typed: &[Combo; 2]) -> bool {
        typed.iter().any(|c| self.user.contains_key(c))
    }

    /// The user gave the key to an action that types.
    pub(crate) fn user_typing(&self, typed: &[Combo; 2]) -> bool {
        typed.iter().any(|c| self.user_typing.contains(c))
    }

    /// An action that types binds the key.
    pub(crate) fn typing_binds(&self, typed: &[Combo; 2]) -> bool {
        typed.iter().any(|c| self.bound_typing.contains(c))
    }

    /// Whether a reachable editor shortcut binds the key.
    pub(crate) fn shortcut_binds(&self, typed: &[Combo; 2]) -> bool {
        typed.iter().any(|c| self.shortcuts.contains_key(c))
    }

    /// The editor shortcuts that bind the key, as the notices name them.
    pub(crate) fn shortcut_name(&self, typed: &[Combo; 2]) -> Option<&str> {
        typed
            .iter()
            .find_map(|c| self.shortcuts.get(c))
            .map(String::as_str)
    }

    /// The keys the user gave a shortcut or a command, with its name, in a
    /// stable order.
    pub(crate) fn user_bindings(&self) -> Vec<(Combo, &str)> {
        let mut list: Vec<(Combo, &str)> =
            self.user.iter().map(|(c, name)| (*c, &**name)).collect();
        list.sort_by_key(|(c, name)| (*name, c.code, c.mods));
        list
    }

    pub(crate) fn godot_binds(&self, typed: &[Combo; 2]) -> bool {
        typed.iter().any(|c| self.bound.contains(c))
    }

    pub(crate) fn is_line_op(&self, typed: &[Combo; 2]) -> bool {
        typed.iter().any(|c| self.line_ops.contains_key(c))
    }

    /// What a replayed key runs when it names a line operation.
    pub(crate) fn line_keys(&self) -> LineKeys {
        Rc::clone(&self.line_keys)
    }
}

/// The 4.5 defaults of [`LINE_OPS`] (script_text_editor.cpp:2944-2962 at
/// 4.5-stable), used when the user changed none of them.
fn default_line_ops(name: &str, macos: bool) -> Vec<Combo> {
    let k = |key: Key, ctrl, alt, shift, meta| {
        Combo::new(key.ord().into(), false, ctrl, alt, shift, meta)
    };
    let (cmd_ctrl, cmd_meta) = if macos { (false, true) } else { (true, false) };
    match name {
        "script_text_editor/move_up" => vec![k(Key::UP, false, true, false, false)],
        "script_text_editor/move_down" => vec![k(Key::DOWN, false, true, false, false)],
        "script_text_editor/delete_line" => vec![k(Key::K, cmd_ctrl, false, true, cmd_meta)],
        "script_text_editor/duplicate_selection" if macos => {
            vec![k(Key::C, false, false, true, true)]
        }
        "script_text_editor/duplicate_selection" => vec![k(Key::D, true, false, true, false)],
        "script_text_editor/duplicate_lines" if macos => {
            vec![k(Key::DOWN, false, false, true, true)]
        }
        "script_text_editor/duplicate_lines" => vec![k(Key::DOWN, true, true, false, false)],
        _ => Vec::new(),
    }
}

fn combos(events: &Array<Gd<InputEvent>>) -> Vec<Combo> {
    events
        .iter_shared()
        .filter_map(|e| e.try_cast::<InputEventKey>().ok())
        .filter_map(|e| Combo::of_binding(&e))
        .collect()
}

fn array_combos(events: &VarArray) -> Vec<Combo> {
    events
        .iter_shared()
        .filter_map(|v| v.try_to::<Gd<InputEventKey>>().ok())
        .filter_map(|e| Combo::of_binding(&e))
        .collect()
}

fn variant_combos(events: &Variant) -> Vec<Combo> {
    events
        .try_to::<VarArray>()
        .map(|a| array_combos(&a))
        .unwrap_or_default()
}

fn reachable(name: &str) -> bool {
    REACHABLE.iter().any(|prefix| name.starts_with(prefix))
}

/// The entries of an Editor Settings array property of dictionaries.
fn entries(
    settings: &Gd<EditorSettings>,
    property: &str,
    events: &str,
) -> Vec<(String, Vec<Combo>)> {
    let Ok(list) = settings.get(property).try_to::<VarArray>() else {
        return Vec::new();
    };
    list.iter_shared()
        .filter_map(|v| v.try_to::<VarDictionary>().ok())
        .filter_map(|d| {
            let name = d.get("name")?.try_to::<GString>().ok()?.to_string();
            Some((name, variant_combos(&d.get(events)?)))
        })
        .collect()
}

fn shortcut_read(name: String, shortcut: &Gd<Shortcut>) -> ShortcutRead {
    let original = shortcut
        .has_meta("original")
        .then(|| variant_combos(&shortcut.get_meta("original")));
    ShortcutRead {
        name,
        label: shortcut.get_name().to_string(),
        events: array_combos(&shortcut.get_events()),
        original,
    }
}

/// Default events the menus' Shortcuts still have (4.5), with their names.
fn kept_menu_defaults() -> HashMap<Combo, String> {
    let mut roots: Vec<Gd<Node>> = Vec::new();
    if let Some(editor) = EditorInterface::singleton().get_script_editor() {
        roots.push(editor.upcast());
    }
    if let Some(base) = EditorInterface::singleton().get_base_control() {
        roots.extend(
            base.find_children_ex("*")
                .type_("MenuBar")
                .owned(false)
                .done()
                .iter_shared()
                .filter(|n| n.clone().try_cast::<MenuBar>().is_ok()),
        );
    }
    let mut kept = HashMap::new();
    for root in roots {
        for node in root
            .find_children_ex("*")
            .type_("PopupMenu")
            .owned(false)
            .done()
            .iter_shared()
        {
            let Ok(menu) = node.try_cast::<PopupMenu>() else {
                continue;
            };
            for i in 0..menu.get_item_count() {
                let Some(shortcut) = menu.get_item_shortcut(i) else {
                    continue;
                };
                if !shortcut.has_meta("original") {
                    continue;
                }
                let read = shortcut_read(String::new(), &shortcut);
                let original = read.original.unwrap_or_default();
                for event in read.events.into_iter().filter(|e| original.contains(e)) {
                    kept.entry(event).or_insert_with(|| read.label.clone());
                }
            }
        }
    }
    kept
}

/// Vim's Insert mode has the key for the same (`i_CTRL-H`, `i_CTRL-J`,
/// `i_CTRL-M`, and Shift+Enter as Enter): the engine keeps it, so a macro
/// has it too.
fn vim_does_the_same(action: &str, key: Combo) -> bool {
    let ctrl = |code: i64| key == Combo::new(code, false, true, false, false, false);
    let shift = |code: Key| key == Combo::new(code.ord().into(), false, false, false, true, false);
    match action {
        "ui_text_backspace" => ctrl(72),
        "ui_text_newline" => ctrl(74) || ctrl(77) || shift(Key::ENTER) || shift(Key::KP_ENTER),
        _ => false,
    }
}

/// The default keys of a built-in action: the initial value of its project
/// setting, or of its macOS entry there
/// (`InputMap::get_builtins_with_feature_overrides_applied()`).
fn default_events(name: &str, macos: bool) -> Option<Vec<Combo>> {
    let settings = ProjectSettings::singleton();
    let read = |path: &str| {
        let action = settings.property_get_revert(path);
        let events = action.try_to::<VarDictionary>().ok()?.get("events")?;
        Some(variant_combos(&events))
    };
    macos
        .then(|| read(&format!("input/{name}.macos")))
        .flatten()
        .or_else(|| read(&format!("input/{name}")))
}

/// The events a changed action has beside its defaults, or all of them when
/// its defaults cannot be read.
fn added_events(events: &[Combo], defaults: Option<&[Combo]>) -> Vec<Combo> {
    let theirs = |e: &Combo| defaults.is_some_and(|d| d.contains(e));
    events.iter().copied().filter(|e| !theirs(e)).collect()
}

/// Read everything from the live editor.
pub(crate) fn read() -> Bindings {
    let Some(mut settings) = EditorInterface::singleton().get_editor_settings() else {
        return Bindings::default();
    };
    let macos = Os::singleton().has_feature("macos");
    let mut shortcuts = Vec::new();
    let mut line_ops = Vec::new();
    let kept = if settings.has_method("get_shortcut_list") {
        let names = settings
            .call("get_shortcut_list", &[])
            .to::<PackedStringArray>();
        for name in names.as_slice() {
            let name = name.to_string();
            if !reachable(&name) {
                continue;
            }
            let Ok(shortcut) = settings
                .call("get_shortcut", &[name.to_variant()])
                .try_to::<Gd<Shortcut>>()
            else {
                continue;
            };
            let read = shortcut_read(name, &shortcut);
            if let Some(at) = LINE_OPS.iter().position(|op| *op == read.name) {
                line_ops.extend(read.events.iter().map(|e| (at, *e)));
            }
            shortcuts.push(read);
        }
        None
    } else {
        let changed = entries(&settings, "shortcuts", "shortcuts");
        for (at, name) in LINE_OPS.into_iter().enumerate() {
            let events = match changed.iter().find(|(n, _)| n == name) {
                Some((_, events)) => events.clone(),
                None => default_line_ops(name, macos),
            };
            line_ops.extend(events.into_iter().map(|e| (at, e)));
        }
        shortcuts.extend(changed.into_iter().filter(|(name, _)| reachable(name)).map(
            |(name, events)| ShortcutRead {
                name,
                label: String::new(),
                events,
                original: None,
            },
        ));
        Some(kept_menu_defaults())
    };
    let mut map = InputMap::singleton();
    let changed: HashMap<String, Vec<Combo>> =
        entries(&settings, "builtin_action_overrides", "events")
            .into_iter()
            .collect();
    let actions: Vec<ActionRead> = COMMAND_ACTIONS
        .into_iter()
        .chain(TYPING_ACTIONS)
        .filter_map(|name| {
            if !map.has_action(name) {
                return None;
            }
            Some(ActionRead {
                name: name.to_owned(),
                events: combos(&map.action_get_events(name)),
                added: changed.get(name).map_or_else(Vec::new, |events| {
                    added_events(events, default_events(name, macos).as_deref())
                }),
            })
        })
        .collect();
    let bindings = Bindings::build(&shortcuts, kept.as_ref(), &actions, &line_ops);
    log::debug!(
        "bindings: {} user-assigned, {} bound, {} line operations",
        bindings.user.len() + bindings.user_typing.len(),
        bindings.bound.len() + bindings.bound_typing.len(),
        bindings.line_ops.len()
    );
    bindings
}

/// Whether one of Godot's text-editing actions binds the event exactly.
pub(crate) fn is_text_action(event: &Gd<InputEventKey>) -> bool {
    let map = InputMap::singleton();
    TEXT_ACTIONS.iter().any(|action| {
        map.has_action(*action) && event.is_action_ex(*action).exact_match(true).done()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(code: i64, ctrl: bool, alt: bool, shift: bool) -> Combo {
        Combo::new(code, false, ctrl, alt, shift, false)
    }

    /// Select All, a command, with these keys and those the user gave it.
    fn select_all(events: &[Combo], added: &[Combo]) -> ActionRead {
        action("ui_text_select_all", events, added)
    }

    fn action(name: &str, events: &[Combo], added: &[Combo]) -> ActionRead {
        ActionRead {
            name: name.into(),
            events: events.to_vec(),
            added: added.to_vec(),
        }
    }

    const UP: i64 = 4194320;
    const J: i64 = 74;
    const K: i64 = 75;

    #[test]
    fn an_added_event_is_user_assigned_and_a_kept_default_is_not() {
        let shortcuts = [ShortcutRead {
            name: "script_text_editor/delete_line".into(),
            label: String::new(),
            events: vec![c(K, true, false, true), c(68, true, true, false)],
            original: Some(vec![c(K, true, false, true)]),
        }];
        let b = Bindings::build(&shortcuts, None, &[], &[]);
        assert!(b.user_assigned(&[c(68, true, true, false); 2]));
        assert!(!b.user_assigned(&[c(K, true, false, true); 2]));
        assert!(b.godot_binds(&[c(K, true, false, true); 2]));
    }

    /// 4.5: the changed entry lists every event; the menu Shortcut's
    /// `original` takes the kept default out.
    #[test]
    fn on_4_5_the_menu_defaults_take_out_the_kept_events() {
        let shortcuts = [ShortcutRead {
            name: "script_text_editor/delete_line".into(),
            label: String::new(),
            events: vec![c(K, true, false, true), c(68, true, true, false)],
            original: None,
        }];
        let kept: HashMap<Combo, String> = [(c(K, true, false, true), "Delete Line".into())].into();
        let b = Bindings::build(&shortcuts, Some(&kept), &[], &[]);
        assert!(b.user_assigned(&[c(68, true, true, false); 2]));
        assert!(!b.user_assigned(&[c(K, true, false, true); 2]));
    }

    #[test]
    fn a_shortcut_without_defaults_counts_every_event() {
        let shortcuts = [ShortcutRead {
            name: "editor/x".into(),
            label: String::new(),
            events: vec![c(J, true, false, false)],
            original: None,
        }];
        let b = Bindings::build(&shortcuts, None, &[], &[]);
        assert!(b.user_assigned(&[c(J, true, false, false); 2]));
    }

    #[test]
    fn only_the_keys_beside_the_defaults_were_added() {
        let (old, new) = (c(UP, true, false, false), c(UP, true, true, false));
        assert_eq!(added_events(&[old, new], Some(&[old])), [new]);
        assert_eq!(added_events(&[new], Some(&[old])), [new]);
        assert_eq!(added_events(&[old, new], None), [old, new], "no defaults");
        let b = Bindings::build(&[], None, &[select_all(&[old, new], &[new])], &[]);
        assert!(!b.user_assigned(&[old; 2]));
        assert!(b.godot_binds(&[old; 2]));
        assert!(b.user_assigned(&[new; 2]));
    }

    /// Down on `ui_down` moves in lists and Enter on `ui_accept` presses
    /// buttons: neither acts in the script.
    #[test]
    fn an_action_counts_where_it_acts_in_the_script() {
        let key = c(K, true, false, false);
        let facts = |name: &str| {
            let b = Bindings::build(&[], None, &[action(name, &[key], &[key])], &[]);
            (
                (b.user_assigned(&[key; 2]), b.godot_binds(&[key; 2])),
                (b.user_typing(&[key; 2]), b.typing_binds(&[key; 2])),
            )
        };
        let (yes, no) = ((true, true), (false, false));
        for name in COMMAND_ACTIONS {
            assert_eq!(facts(name), (yes, no), "{name}");
        }
        for name in TYPING_ACTIONS {
            assert_eq!(facts(name), (no, yes), "{name}");
        }
        for name in [
            "ui_accept",
            "ui_down",
            "ui_filedialog_refresh",
            "ui_text_completion_accept",
            "ui_text_completion_query",
            "ui_text_submit",
            "ui_text_added_later",
        ] {
            assert_eq!(facts(name), (no, no), "{name}");
        }
        let both = [
            action("ui_text_newline", &[key], &[key]),
            select_all(&[key], &[key]),
        ];
        let b = Bindings::build(&[], None, &both, &[]);
        assert!(b.user_assigned(&[key; 2]) && b.user_typing(&[key; 2]));
    }

    #[test]
    fn a_key_vim_has_for_the_same_stays_vims() {
        let ctrl = |code| c(code, true, false, false);
        let shift = |code: Key| c(code.ord().into(), false, false, true);
        for (name, key, same) in [
            ("ui_text_backspace", ctrl(72), true),
            ("ui_text_newline", ctrl(J), true),
            ("ui_text_newline", ctrl(77), true),
            ("ui_text_newline", shift(Key::ENTER), true),
            ("ui_text_newline", shift(Key::KP_ENTER), true),
            ("ui_text_newline", ctrl(72), false),
            ("ui_text_newline_blank", shift(Key::ENTER), false),
            ("ui_text_backspace", ctrl(J), false),
        ] {
            let b = Bindings::build(&[], None, &[action(name, &[key], &[key])], &[]);
            assert_eq!(b.user_typing(&[key; 2]), !same, "{name} {key:?}");
            assert_eq!(b.typing_binds(&[key; 2]), !same, "{name} {key:?}");
        }
    }

    #[test]
    fn every_text_action_has_a_scope() {
        for name in TEXT_ACTIONS {
            assert!(Scope::of_action(name).is_some(), "{name}");
        }
    }

    #[test]
    fn actions_are_bound_but_not_user_assigned() {
        let b = Bindings::build(
            &[],
            None,
            &[select_all(&[c(J, true, false, false)], &[])],
            &[],
        );
        assert!(b.godot_binds(&[c(J, true, false, false); 2]));
        assert!(!b.user_assigned(&[c(J, true, false, false); 2]));
    }

    #[test]
    fn modifiers_match_exactly() {
        let b = Bindings::build(
            &[],
            None,
            &[select_all(&[c(UP, false, true, false)], &[])],
            &[],
        );
        assert!(!b.godot_binds(&[c(UP, false, true, true); 2]));
        assert!(!b.godot_binds(&[c(UP, false, false, false); 2]));
    }

    #[test]
    fn a_physical_binding_matches_the_physical_key() {
        let physical = Combo::new(J, true, true, false, false, false);
        let b = Bindings::build(&[], None, &[select_all(&[physical], &[])], &[]);
        let typed = [Combo::new(1086, false, true, false, false, false), physical];
        assert!(b.godot_binds(&typed));
        assert!(!b.godot_binds(&[Combo::new(J, false, true, false, false, false); 2]));
    }

    #[test]
    fn the_4_5_line_operation_defaults() {
        let alt_up = Combo::new(Key::UP.ord().into(), false, false, true, false, false);
        assert_eq!(
            default_line_ops("script_text_editor/move_up", false),
            [alt_up]
        );
        assert!(default_line_ops("script_text_editor/join_lines", false).is_empty());
        let mac = default_line_ops("script_text_editor/delete_line", true);
        assert_eq!(
            mac,
            [Combo::new(
                Key::K.ord().into(),
                false,
                false,
                false,
                true,
                true
            )]
        );
        for name in LINE_OPS.iter().filter(|n| !n.ends_with("join_lines")) {
            assert_eq!(default_line_ops(name, false).len(), 1, "{name}");
        }
    }

    fn line_keys(ops: &[(usize, Combo)]) -> Vec<(String, LineOp)> {
        let b = Bindings::build(&[], None, &[], ops);
        let mut keys: Vec<(String, LineOp)> = b
            .line_keys()
            .iter()
            .map(|(k, op)| (k.to_vim_notation().to_string(), *op))
            .collect();
        keys.sort_by(|a, b| a.0.cmp(&b.0));
        keys
    }

    #[test]
    fn the_default_line_keys_name_their_operation() {
        for macos in [false, true] {
            let ops: Vec<(usize, Combo)> = LINE_OPS
                .iter()
                .enumerate()
                .flat_map(|(at, name)| {
                    default_line_ops(name, macos)
                        .into_iter()
                        .map(move |c| (at, c))
                })
                .collect();
            let keys = line_keys(&ops);
            assert_eq!(keys.len(), 5, "{keys:?}");
            if !macos {
                let of = |name: &str| keys.iter().find(|(k, _)| k == name).map(|k| k.1);
                assert_eq!(of("<M-Up>"), Some(LineOp::MoveUp));
                assert_eq!(of("<M-Down>"), Some(LineOp::MoveDown));
                assert_eq!(of("<C-S-k>"), Some(LineOp::Delete));
                assert_eq!(of("<C-S-d>"), Some(LineOp::DuplicateSelection));
                assert_eq!(of("<C-M-Down>"), Some(LineOp::DuplicateLines));
            }
        }
    }

    /// `CodeTextEditor::input` tests the shortcuts in the order of
    /// `LINE_OPS`; Join Lines has no method in the 4.5 API.
    #[test]
    fn a_key_of_two_line_operations_runs_the_first() {
        let key = c(J, true, true, false);
        assert_eq!(line_keys(&[(4, key), (2, key)])[0].1, LineOp::Delete);
        assert_eq!(line_keys(&[(2, key), (4, key)])[0].1, LineOp::Delete);
        assert_eq!(line_keys(&[(4, key), (3, key)]), []);
    }

    #[test]
    fn a_letter_with_a_modifier_is_the_same_key_in_either_case() {
        use vim_core::keymap::Modifiers;
        let k = |c, m| KeyEvent::new(VimKey::Char(c), m);
        let cs = Modifiers::CTRL | Modifiers::SHIFT;
        assert!(same_key(k('k', cs), k('K', cs)));
        assert!(!same_key(k('k', cs), k('k', Modifiers::CTRL)));
        assert!(!same_key(k('k', Modifiers::NONE), k('K', Modifiers::NONE)));
    }

    #[test]
    fn user_keys_keep_their_shortcut() {
        let shortcuts = [ShortcutRead {
            name: "script_text_editor/toggle_comment".into(),
            label: "Toggle Comment".into(),
            events: vec![c(K, true, false, false), c(J, true, true, false)],
            original: Some(vec![c(K, true, false, false)]),
        }];
        let keys = [c(65, true, false, false), c(88, true, false, false)];
        let actions = [select_all(&keys, &keys[1..])];
        let b = Bindings::build(&shortcuts, None, &actions, &[]);
        assert_eq!(
            b.user_bindings(),
            [
                (
                    c(J, true, true, false),
                    "\"Toggle Comment\" (script_text_editor/toggle_comment)"
                ),
                (keys[1], "ui_text_select_all"),
            ]
        );
        let kept_default = [c(K, true, false, false); 2];
        assert!(b.shortcut_binds(&kept_default));
        assert_eq!(
            b.shortcut_name(&kept_default),
            Some("\"Toggle Comment\" (script_text_editor/toggle_comment)")
        );
        assert!(
            !b.shortcut_binds(&[c(65, true, false, false); 2]),
            "an action is not an editor shortcut"
        );
    }

    #[test]
    fn a_4_5_menu_default_is_a_named_shortcut() {
        let kept: HashMap<Combo, String> =
            [(c(79, true, false, false), "Open Scene...".into())].into();
        let b = Bindings::build(&[], Some(&kept), &[], &[]);
        let typed = [c(79, true, false, false); 2];
        assert!(b.godot_binds(&typed));
        assert!(!b.user_assigned(&typed));
        assert_eq!(b.shortcut_name(&typed), Some("\"Open Scene...\""));
    }

    #[test]
    fn a_combo_names_its_key_as_the_engine_does() {
        assert_eq!(
            c(Key::A.ord().into(), true, false, false).key_event(),
            Some(KeyEvent::ctrl('a'))
        );
        assert_eq!(
            c(Key::K.ord().into(), true, false, true)
                .key_event()
                .map(|k| k.to_vim_notation().to_string()),
            Some("<C-S-k>".to_owned())
        );
        assert_eq!(
            Combo::new(-5, false, false, false, false, false).key_event(),
            None
        );
    }

    #[test]
    fn only_script_editor_paths_are_reachable() {
        assert!(reachable("script_text_editor/move_up"));
        assert!(reachable("editor/command_palette"));
        assert!(reachable("shader_text_editor/toggle_shader_preview"));
        assert!(reachable("shader_text_editor/goto_next_shader_preview"));
        assert!(!reachable("spatial_editor/focus_origin"));
        assert!(!reachable("ui_text_scroll_up"));
    }
}
