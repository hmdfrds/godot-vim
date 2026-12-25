//! Godot's undo of part of a Vim change: the node is cut in the part Godot
//! kept and the rest (`controller::undo_route` in `on`) on `MockHost`.

use super::mock_host::Harness;
use crate::controller::undo_route::GodotUndoMode;

/// An attached buffer where Godot's undo moves the tree.
fn routing(text: &str) -> Harness {
    let mut h = Harness::new(text);
    h.attach_pull();
    h.shell_state_mut().godot_undo_mut().session = Some(GodotUndoMode::On);
    h
}

/// Three keys of one Replace session are three Godot steps. After two of
/// Godot's undos and one redo the tree is on `abz` with the rest of the
/// session as its redo, so `<C-r>` gives all of it back.
#[test]
#[ignore = "needs the split of a change Godot undid in part"]
fn split_redo_then_ctrl_r() {
    let mut h = routing("xyz");
    h.feed("0Rabc<Esc>");
    h.godot_undo();
    assert_eq!(h.text(), "abz");
    h.godot_undo();
    assert_eq!(h.text(), "ayz");
    h.godot_redo();
    assert_eq!(h.text(), "abz");
    h.feed("<C-r>");
    assert_eq!(h.text(), "abc");
}
