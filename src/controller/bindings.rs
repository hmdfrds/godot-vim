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
//! `original` (editor_settings.cpp:1996-2001 at 4.6.3-stable), so every
//! event of an overridden action counts, defaults included.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use godot::classes::{
    EditorInterface, EditorSettings, InputEvent, InputEventKey, InputMap, MenuBar, Node, Os,
    PopupMenu, Shortcut,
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

/// Where a user-assigned key comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UserBinding {
    /// The shortcut or action, as [`Bindings::shortcut_name`] names it.
    pub(crate) name: String,
    /// A built-in action override: Godot keeps no defaults for it, so its
    /// default keys count as the user's too.
    pub(crate) all_events: bool,
}

/// What Godot binds, for the route.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Bindings {
    user: HashMap<Combo, UserBinding>,
    bound: HashSet<Combo>,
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
    /// defaults); `actions` the events of every `ui_*` action; `overrides`
    /// the events of built-in actions the user changed, by action;
    /// `line_ops` the events of [`LINE_OPS`], by position there.
    pub(crate) fn build(
        shortcuts: &[ShortcutRead],
        kept: Option<&HashMap<Combo, String>>,
        actions: &[Combo],
        overrides: &[(String, Combo)],
        line_ops: &[(usize, Combo)],
    ) -> Self {
        let mut user = HashMap::new();
        let mut names: HashMap<Combo, Vec<String>> = HashMap::new();
        let mut bound: HashSet<Combo> = actions.iter().copied().collect();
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
                user.entry(*event).or_insert_with(|| UserBinding {
                    name: name.clone(),
                    all_events: false,
                });
            }
        }
        for (action, event) in overrides {
            bound.insert(*event);
            user.entry(*event).or_insert_with(|| UserBinding {
                name: action.clone(),
                all_events: true,
            });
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

    /// Every user-assigned key, in a stable order.
    pub(crate) fn user_bindings(&self) -> Vec<(Combo, &UserBinding)> {
        let mut list: Vec<(Combo, &UserBinding)> = self.user.iter().map(|(c, u)| (*c, u)).collect();
        list.sort_by(|a, b| (&a.1.name, a.0.code, a.0.mods).cmp(&(&b.1.name, b.0.code, b.0.mods)));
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
    let actions: Vec<Combo> = map
        .get_actions()
        .iter_shared()
        .filter(|a| a.to_string().starts_with("ui_"))
        .flat_map(|a| combos(&map.action_get_events(&a)))
        .collect();
    let overrides: Vec<(String, Combo)> = entries(&settings, "builtin_action_overrides", "events")
        .into_iter()
        .flat_map(|(name, events)| events.into_iter().map(move |e| (name.clone(), e)))
        .collect();
    let bindings = Bindings::build(&shortcuts, kept.as_ref(), &actions, &overrides, &line_ops);
    log::debug!(
        "bindings: {} user-assigned, {} bound, {} line operations",
        bindings.user.len(),
        bindings.bound.len(),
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
        let b = Bindings::build(&shortcuts, None, &[], &[], &[]);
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
        let b = Bindings::build(&shortcuts, Some(&kept), &[], &[], &[]);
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
        let b = Bindings::build(&shortcuts, None, &[], &[], &[]);
        assert!(b.user_assigned(&[c(J, true, false, false); 2]));
    }

    #[test]
    fn a_builtin_override_counts_its_defaults_too() {
        let overrides = [
            ("ui_x".to_owned(), c(UP, true, false, false)),
            ("ui_x".to_owned(), c(UP, true, true, false)),
        ];
        let b = Bindings::build(&[], None, &[c(UP, true, false, false)], &overrides, &[]);
        assert!(b.user_assigned(&[c(UP, true, false, false); 2]));
        assert!(b.user_assigned(&[c(UP, true, true, false); 2]));
    }

    #[test]
    fn actions_are_bound_but_not_user_assigned() {
        let b = Bindings::build(&[], None, &[c(J, true, false, false)], &[], &[]);
        assert!(b.godot_binds(&[c(J, true, false, false); 2]));
        assert!(!b.user_assigned(&[c(J, true, false, false); 2]));
    }

    #[test]
    fn modifiers_match_exactly() {
        let b = Bindings::build(&[], None, &[c(UP, false, true, false)], &[], &[]);
        assert!(!b.godot_binds(&[c(UP, false, true, true); 2]));
        assert!(!b.godot_binds(&[c(UP, false, false, false); 2]));
    }

    #[test]
    fn a_physical_binding_matches_the_physical_key() {
        let physical = Combo::new(J, true, true, false, false, false);
        let b = Bindings::build(&[], None, &[physical], &[], &[]);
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
        let b = Bindings::build(&[], None, &[], &[], ops);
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
    fn user_keys_keep_their_shortcut_and_whether_defaults_count() {
        let shortcuts = [ShortcutRead {
            name: "script_text_editor/toggle_comment".into(),
            label: "Toggle Comment".into(),
            events: vec![c(K, true, false, false), c(J, true, true, false)],
            original: Some(vec![c(K, true, false, false)]),
        }];
        let overrides = [
            ("ui_text_select_all".to_owned(), c(65, true, false, false)),
            ("ui_text_select_all".to_owned(), c(88, true, false, false)),
        ];
        let b = Bindings::build(&shortcuts, None, &[], &overrides, &[]);
        let users: Vec<(String, bool)> = b
            .user_bindings()
            .into_iter()
            .map(|(_, u)| (u.name.clone(), u.all_events))
            .collect();
        assert_eq!(
            users,
            [
                (
                    "\"Toggle Comment\" (script_text_editor/toggle_comment)".to_owned(),
                    false
                ),
                ("ui_text_select_all".to_owned(), true),
                ("ui_text_select_all".to_owned(), true),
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
        let b = Bindings::build(&[], Some(&kept), &[], &[], &[]);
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
