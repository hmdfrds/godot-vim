//! `editor` and `editor.nav`: the attached `CodeEdit`.
//!
//! `editor` is a Barrier in every mode: the panel plane never acts on a key
//! typed in the script editor, so every key reaches the engine and Godot by
//! the `gui_input` path, and a user's `:nmap` needs no arbitration seam.
//!
//! `editor.nav` is never classified. It holds the rules a config gives the
//! editor (`panelmap editor.nav ...`, and through its parent every `panel`
//! rule), and [`crate::actions::bind::editor_keys`] turns the ones that
//! resolve to an action into Normal-mode engine mappings, armed for each
//! typed key (`controller::EditorKeyMappings`). So a panel key keeps
//! working in the editor in Normal mode, and a user's own mapping on it
//! wins.

use crate::actions::caps::Caps;
use crate::actions::surface::{Anchor, Forest, Seal, SurfacePath, SurfaceSpec};

use super::Provider;

pub(crate) static EDITOR: SurfaceSpec = SurfaceSpec {
    id: "editor",
    // A root, not a child of `panel`: reaching `panel` from here would let
    // its Ctrl+hjkl rules consume Backspace in Insert mode.
    parent: None,
    seal: Seal::Barrier,
    grants: |_| Caps::empty(),
    probe: |chain| chain.attached_editor_focused().then_some(Anchor::Node(0)),
    overlay: None,
    on_key: None,
    // Moot: a Barrier resolves nothing.
    refuses_positional: true,
};

pub(crate) static EDITOR_NAV: SurfaceSpec = SurfaceSpec {
    id: "editor.nav",
    parent: Some("panel"),
    seal: Seal::Open,
    grants: |_| Caps::empty(),
    probe: |_| None,
    overlay: None,
    on_key: None,
    // The engine mappings are built from typed keys only: inside the editor
    // a Dvorak Ctrl+d is half-page down, never panel-left by position.
    refuses_positional: true,
};

/// The path `editor.nav`'s rules resolve on, anchored at the attached
/// `CodeEdit` as the panel plane anchored it when it still acted in the
/// editor: a `CodeEdit`'s own caps, typed probes only.
pub(crate) fn nav_path(forest: &Forest) -> SurfacePath {
    SurfacePath {
        ids: forest.path_from(EDITOR_NAV.id),
        anchor: Anchor::Node(0),
        caps: Caps::TEXTENTRY,
        seal: EDITOR_NAV.seal,
        anchor_refuses_positional: EDITOR_NAV.refuses_positional,
    }
}

pub(crate) const PROVIDER: Provider = Provider {
    tag: "godotvim.editor",
    surfaces: &[&EDITOR, &EDITOR_NAV],
    // Verbs stayed in `specs::SHIPPED` when P2 extracted them; see `Provider`.
    actions: &[],
    // None: `<C-h>` lives on `panel`, `editor.nav`'s declared parent, and
    // `editor` is a Barrier that cannot take a rule at all.
    defaults: "",
    preset: "",
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::surface::fixtures::*;
    use crate::actions::surface::FocusChain;

    const ATTACHED: i64 = 7;

    fn editor() -> FocusChain {
        FocusChain {
            nodes: vec![code_edit(ATTACHED), plain("CodeTextEditor", 8)],
            attached_editor: Some(id(ATTACHED)),
            ..Default::default()
        }
    }

    #[test]
    fn the_attached_editor_is_one_barrier() {
        assert_eq!((EDITOR.probe)(&editor()), Some(Anchor::Node(0)));
        assert_eq!(EDITOR.seal, Seal::Barrier);
        assert_eq!(EDITOR.parent, None);
    }

    #[test]
    fn editor_nav_is_never_classified() {
        assert_eq!((EDITOR_NAV.probe)(&editor()), None);
        assert_eq!(EDITOR_NAV.parent, Some("panel"));
        assert_eq!(EDITOR_NAV.seal, Seal::Open);
    }

    #[test]
    fn the_nav_path_carries_a_code_edits_caps_and_reaches_panel() {
        let forest = crate::actions::providers::forest();
        let path = nav_path(&forest);
        assert_eq!(path.ids, vec!["editor.nav", "panel"]);
        assert_eq!(path.caps, code_edit(ATTACHED).widget_caps());
        assert!(path.anchor_refuses_positional);
    }

    #[test]
    fn a_code_edit_that_is_not_ours_is_not_the_editor() {
        // It falls through to `foreign`. Attachment is instance identity,
        // not class identity.
        let theirs = FocusChain {
            nodes: vec![code_edit(9)],
            attached_editor: Some(id(ATTACHED)),
            ..Default::default()
        };
        assert_eq!((EDITOR.probe)(&theirs), None);
    }

    #[test]
    fn with_nothing_attached_the_editor_does_not_claim() {
        let orphan = FocusChain {
            nodes: vec![code_edit(9)],
            attached_editor: None,
            ..Default::default()
        };
        assert_eq!((EDITOR.probe)(&orphan), None);
    }
}
