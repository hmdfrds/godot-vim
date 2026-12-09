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

use std::collections::HashSet;

use godot::classes::{
    EditorInterface, EditorSettings, InputEvent, InputEventKey, InputMap, MenuBar, Node, Os,
    PopupMenu, Shortcut,
};
use godot::global::Key;
use godot::prelude::*;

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
    fn of_binding(event: &Gd<InputEventKey>) -> Option<Self> {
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
    pub(crate) name: String,
    pub(crate) events: Vec<Combo>,
    /// The defaults, when Godot recorded them.
    pub(crate) original: Option<Vec<Combo>>,
}

/// What Godot binds, for the route.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Bindings {
    user: HashSet<Combo>,
    bound: HashSet<Combo>,
    line_ops: HashSet<Combo>,
}

impl Bindings {
    /// From what was read. `shortcuts` are reachable editor shortcuts;
    /// `kept` are default events a 4.5 menu Shortcut still has (`None` on
    /// 4.6+, whose shortcuts carry their own defaults); `actions` the
    /// events of every `ui_*` action; `overrides` the events of built-in
    /// actions the user changed.
    pub(crate) fn build(
        shortcuts: &[ShortcutRead],
        kept: Option<&HashSet<Combo>>,
        actions: &[Combo],
        overrides: &[Combo],
        line_ops: &[Combo],
    ) -> Self {
        let mut user = HashSet::new();
        let mut bound: HashSet<Combo> = actions.iter().copied().collect();
        for shortcut in shortcuts {
            bound.extend(shortcut.events.iter().copied());
            let added = shortcut
                .events
                .iter()
                .filter(|e| match (&shortcut.original, kept) {
                    (Some(original), _) => !original.contains(e),
                    (None, Some(kept)) => !kept.contains(e),
                    (None, None) => true,
                });
            user.extend(added.copied());
        }
        user.extend(overrides.iter().copied());
        bound.extend(overrides.iter().copied());
        if let Some(kept) = kept {
            bound.extend(kept.iter().copied());
        }
        Self {
            user,
            bound,
            line_ops: line_ops.iter().copied().collect(),
        }
    }

    pub(crate) fn user_assigned(&self, typed: &[Combo; 2]) -> bool {
        typed.iter().any(|c| self.user.contains(c))
    }

    pub(crate) fn godot_binds(&self, typed: &[Combo; 2]) -> bool {
        typed.iter().any(|c| self.bound.contains(c))
    }

    pub(crate) fn is_line_op(&self, typed: &[Combo; 2]) -> bool {
        typed.iter().any(|c| self.line_ops.contains(c))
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
        events: array_combos(&shortcut.get_events()),
        original,
    }
}

/// Default events the menus' Shortcuts still have (4.5).
fn kept_menu_defaults() -> HashSet<Combo> {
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
    let mut kept = HashSet::new();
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
                kept.extend(read.events.into_iter().filter(|e| original.contains(e)));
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
            if LINE_OPS.contains(&read.name.as_str()) {
                line_ops.extend(read.events.iter().copied());
            }
            shortcuts.push(read);
        }
        None
    } else {
        let changed = entries(&settings, "shortcuts", "shortcuts");
        for name in LINE_OPS {
            match changed.iter().find(|(n, _)| n == name) {
                Some((_, events)) => line_ops.extend(events.iter().copied()),
                None => line_ops.extend(default_line_ops(name, macos)),
            }
        }
        shortcuts.extend(changed.into_iter().filter(|(name, _)| reachable(name)).map(
            |(name, events)| ShortcutRead {
                name,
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
    let overrides: Vec<Combo> = entries(&settings, "builtin_action_overrides", "events")
        .into_iter()
        .flat_map(|(_, events)| events)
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
            events: vec![c(K, true, false, true), c(68, true, true, false)],
            original: None,
        }];
        let kept: HashSet<Combo> = [c(K, true, false, true)].into();
        let b = Bindings::build(&shortcuts, Some(&kept), &[], &[], &[]);
        assert!(b.user_assigned(&[c(68, true, true, false); 2]));
        assert!(!b.user_assigned(&[c(K, true, false, true); 2]));
    }

    #[test]
    fn a_shortcut_without_defaults_counts_every_event() {
        let shortcuts = [ShortcutRead {
            name: "editor/x".into(),
            events: vec![c(J, true, false, false)],
            original: None,
        }];
        let b = Bindings::build(&shortcuts, None, &[], &[], &[]);
        assert!(b.user_assigned(&[c(J, true, false, false); 2]));
    }

    #[test]
    fn a_builtin_override_counts_its_defaults_too() {
        let overrides = [c(UP, true, false, false), c(UP, true, true, false)];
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
