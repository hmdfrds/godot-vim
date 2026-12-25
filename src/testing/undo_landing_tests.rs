//! Godot's undo and redo moving Vim's undo history
//! (`controller::undo_route` in `on`) on `MockHost`.

use vim_core::execution::VimEngine;
use vim_core::primitives::{Mode, NodeId};

use super::mock_host::Harness;
use crate::bridge::port::TextEditorPort;
use crate::controller::sync::{EditClass, SelectionMode};
use crate::controller::undo_route::GodotUndoMode;
use crate::state::undo_journal::UndoCounters;
use crate::testing::MockTextEdit;
use crate::types::StatusMessage;

fn set_mode(h: &mut Harness, mode: GodotUndoMode) {
    h.shell_state_mut().godot_undo_mut().session = Some(mode);
}

/// An attached buffer where Godot's undo moves the tree.
fn routing(text: &str) -> Harness {
    let mut h = Harness::new(text);
    h.attach_pull();
    set_mode(&mut h, GodotUndoMode::On);
    h
}

fn routing_with(config: &str, text: &str) -> Harness {
    let mut engine = VimEngine::new();
    let _ = crate::config::source_text(&mut engine, config);
    let mut h = Harness::with_engine(engine, text);
    h.attach_pull();
    set_mode(&mut h, GodotUndoMode::On);
    h
}

fn hit(n: u64) -> UndoCounters {
    UndoCounters {
        label_hit: n,
        ..UndoCounters::default()
    }
}

fn miss(n: u64) -> UndoCounters {
    UndoCounters {
        route_miss: n,
        ..UndoCounters::default()
    }
}

fn node(h: &Harness) -> NodeId {
    h.current_node().0
}

fn status_text(h: &Harness) -> String {
    h.status().text().unwrap_or_default().to_owned()
}

/// Godot's `undo()` with no `text_changed` after it yet.
fn undo_unpulled(h: &mut Harness) {
    h.godot_edit(MockTextEdit::undo);
}

/// What Godot holds: the text, the version and both ends of its history.
fn godot_side(h: &Harness) -> (String, u32, bool, bool) {
    let editor = h.editor();
    (
        editor.get_text(),
        editor.get_version(),
        editor.has_undo(),
        editor.has_redo(),
    )
}

/// What an undo leaves in the engine besides the text.
#[derive(Debug, PartialEq)]
struct Left {
    text: String,
    node: (NodeId, u64),
    marks: Vec<(char, Option<usize>)>,
    last_visual: String,
    changelist: String,
    jumplist: String,
    selections: String,
}

fn left(h: &Harness) -> Left {
    let state = h.engine().state();
    let mark = |name: char| {
        let name = vim_core::primitives::MarkName::new(name)?;
        state.marks().get(name).map(|m| m.offset().get())
    };
    Left {
        text: h.text(),
        node: h.current_node(),
        marks: ['[', ']', '.', 'a', '<', '>', '\'', '`']
            .into_iter()
            .map(|name| (name, mark(name)))
            .collect(),
        last_visual: format!("{:?}", state.last_visual()),
        changelist: format!("{:?}", state.changelist()),
        jumplist: format!("{:?}", state.jump_list()),
        selections: format!("{:?}", state.multi_cursor().selections()),
    }
}

// ── The landing ─────────────────────────────────────────────────────────

/// `x x`, Godot's undo, then `u`: the tree is on the first `x`'s node, so
/// `u` goes on back and a second `u` finds nothing older.
#[test]
fn godot_undo_lands_and_u_goes_on() {
    let mut h = routing("abc def");
    h.feed("x");
    let first = node(&h);
    h.feed("x");
    h.godot_undo();
    assert_eq!(h.text(), "bc def");
    assert_eq!(node(&h), first);
    assert_eq!(h.undo_counters(), hit(1));

    h.feed("u");
    assert_eq!(h.text(), "abc def");
    assert_eq!(node(&h), NodeId::ROOT);
    assert!(!h.engine().undo_tree().can_undo(), "nothing older");
    h.feed("<C-r><C-r>");
    assert_eq!(h.text(), "c def");
}

/// `x x u`, then Godot's undo takes the `u` back: the tree redoes to the
/// second `x`, and `<C-r>` finds nothing newer.
#[test]
fn godot_undo_of_u_redoes_the_tree() {
    let mut h = routing("abc def");
    h.feed("xx");
    let second = node(&h);
    h.feed("u");
    h.godot_undo();
    assert_eq!(h.text(), "c def");
    assert_eq!(node(&h), second);
    assert!(!h.engine().undo_tree().can_redo(), "nothing newer");
}

/// After a landing Godot's own redo holds the step a Vim `<C-r>` makes, so
/// that `<C-r>` is counted as one Godot could have made.
#[test]
fn ctrl_r_after_a_landing_is_native_eligible() {
    let mut h = routing("abc def");
    h.feed("xx");
    h.godot_undo();
    assert_eq!(h.undo_counters().native_eligible, 0);
    h.feed("<C-r>");
    assert_eq!(h.text(), "c def");
    assert_eq!(h.undo_counters().native_eligible, 1);
}

/// Godot's redo lands the same way.
#[test]
fn godot_redo_lands() {
    let mut h = routing("abc def");
    h.feed("xx");
    let second = node(&h);
    h.godot_undo();
    h.godot_undo();
    assert_eq!(node(&h), NodeId::ROOT);
    h.godot_redo();
    h.godot_redo();
    assert_eq!(h.text(), "c def");
    assert_eq!(node(&h), second);
    assert_eq!(h.undo_counters(), hit(4));
}

/// An edit Godot made itself is a node too: Godot's undo of it lands on
/// the node before, and `u` undoes the `x`.
#[test]
fn label_landing_after_rebases() {
    let mut h = routing("abc def");
    h.feed("x");
    let deleted = node(&h);
    h.godot_edit_notified(|m| m.insert_text("#", 0, 0));
    assert_eq!(h.text(), "#bc def");
    assert_ne!(node(&h), deleted);

    h.godot_undo();
    assert_eq!(h.text(), "bc def");
    assert_eq!(node(&h), deleted);
    assert_eq!(h.undo_counters(), hit(1));
    h.feed("u");
    assert_eq!(h.text(), "abc def");
}

/// Two of Godot's undos in one pull are one move over two nodes.
#[test]
fn two_undos_in_one_pull_land_once() {
    let mut h = routing("abcde");
    h.feed("x");
    let first = node(&h);
    h.feed("xx");
    undo_unpulled(&mut h);
    undo_unpulled(&mut h);
    h.pull_signal();
    assert_eq!(h.text(), "bcde");
    assert_eq!(node(&h), first);
    assert_eq!(h.undo_counters(), hit(1));
}

/// `x` three times, `3u`, then one Godot undo: Godot holds the `3u` as one
/// step, so all three come back and the tree redoes three nodes in one move.
#[test]
fn counted_u_then_godot_undo() {
    let mut h = routing("abcdef");
    h.feed("xxx");
    let third = node(&h);
    h.feed("3u");
    assert_eq!(h.text(), "abcdef");
    assert_eq!(node(&h), NodeId::ROOT);

    h.godot_undo();
    assert_eq!(h.text(), "def");
    assert_eq!(node(&h), third);
    assert_eq!(h.undo_counters().label_hit, 1);
    assert_eq!(h.undo_counters().route_miss, 0);
}

/// The move writes nothing to Godot and leaves no message: Godot's own
/// undo shows none, where a typed `u` shows one (vim-core `undo.rs`
/// `format_navigation_message`).
#[test]
fn apply_effect_writes_no_text() {
    let mut h = routing("abc def\nsecond");
    h.feed("xjx");
    undo_unpulled(&mut h);
    let before = godot_side(&h);
    let pulled = h.pull_signal();
    assert_eq!(
        pulled.edit.map(|e| e.class),
        Some(EditClass::GodotUndo),
        "the pull saw the undo"
    );
    assert_eq!(godot_side(&h), before);
    assert_eq!(h.agreed_text(), before.0);
    assert_eq!(h.engine().shadow_text(), Some(before.0.as_str()));
    assert_eq!(h.status(), &StatusMessage::None);
    assert_eq!(h.undo_counters(), hit(1));
}

/// Shadow counts the same landing and moves nothing: the change is a new
/// node, and `u` brings the `x` back, as in 2.0.
#[test]
fn shadow_mode_moves_nothing() {
    let mut h = routing("abc def");
    set_mode(&mut h, GodotUndoMode::Shadow);
    h.feed("xx");
    let second = node(&h);
    h.godot_undo();
    assert_eq!(h.undo_counters(), hit(1));
    let forward = node(&h);
    assert_ne!(forward, second);
    assert_eq!(
        h.engine().undo_tree().current_info().parent(),
        Some(second),
        "a new node under the second x"
    );
    h.feed("u");
    assert_eq!(h.text(), "c def");
}

/// The build's default is still shadow.
#[test]
fn the_default_mode_is_shadow() {
    let mut h = Harness::new("abc def");
    h.attach_pull();
    assert_eq!(
        h.shell_state_mut().godot_undo().mode(),
        GodotUndoMode::Shadow
    );
    h.feed("xx");
    let second = node(&h);
    h.godot_undo();
    assert_eq!(h.engine().undo_tree().current_info().parent(), Some(second));
}

// ── Modes and pending input ─────────────────────────────────────────────

/// Visual is left first, then the undo lands: Normal mode, nothing
/// selected, and `u` goes on back.
#[test]
fn visual_godot_undo_routes() {
    let mut h = routing("abcdef");
    h.feed("x");
    let first = node(&h);
    h.feed("xvl");
    assert!(h.mode().is_visual());
    h.godot_undo();
    assert_eq!(h.mode(), Mode::Normal);
    assert_eq!(h.selection(), None);
    assert_eq!(h.text(), "bcdef");
    assert_eq!(node(&h), first);
    assert_eq!(h.undo_counters(), hit(1));
    h.feed("u");
    assert_eq!(h.text(), "abcdef");
}

/// A waiting operator, count or register is dropped before the move: the
/// next key is a command of its own.
#[test]
fn oppending_godot_undo_routes() {
    for pending in ["d", "3", "\"a", "2d", "\"ay"] {
        let mut h = routing("abc def ghi");
        h.feed("x");
        let first = node(&h);
        h.feed("x");
        h.feed(pending);
        assert!(
            !h.engine().pending_command_display().is_empty(),
            "{pending} waits"
        );
        h.godot_undo();
        assert_eq!(h.text(), "bc def ghi", "{pending}");
        assert_eq!(node(&h), first, "{pending}");
        assert_eq!(h.mode(), Mode::Normal, "{pending}");
        assert!(
            h.engine().pending_command_display().is_empty(),
            "{pending} is gone"
        );
        assert_eq!(h.undo_counters(), hit(1), "{pending}");

        h.feed("w");
        assert_eq!(h.text(), "bc def ghi", "{pending}: w only moves");
        h.feed("u");
        assert_eq!(h.text(), "abc def ghi", "{pending}");
    }
}

/// In shadow the operator stays, as in 2.0.
#[test]
fn shadow_keeps_the_pending_operator() {
    let mut h = routing("abc def ghi");
    set_mode(&mut h, GodotUndoMode::Shadow);
    h.feed("xxd");
    h.godot_undo();
    assert!(!h.engine().pending_command_display().is_empty());
}

/// A mapping prefix waits for its next key: no move, the change is a new
/// node as in 2.0, and the prefix still waits.
#[test]
fn pending_mapping_godot_undo_is_recorded() {
    let mut h = routing_with("nnoremap ,a x", "abc def");
    h.feed("xx");
    let second = node(&h);
    h.feed(",");
    assert!(h.engine().has_pending_mapping());

    h.godot_undo();
    assert_eq!(h.text(), "bc def");
    assert_eq!(h.undo_counters(), miss(1));
    assert_eq!(h.engine().undo_tree().current_info().parent(), Some(second));
    assert!(h.engine().has_pending_mapping());
}

/// On the command line the undo moves nothing: a new node, and the command
/// line stays open.
#[test]
fn cmdline_godot_undo_takes_the_forward_node() {
    let mut h = routing("abc def");
    h.feed("xx");
    let second = node(&h);
    h.feed(":");
    h.godot_undo();
    assert!(h.mode().is_command_line());
    assert_eq!(h.text(), "bc def");
    assert_eq!(h.undo_counters(), miss(1));
    assert_eq!(h.engine().undo_tree().current_info().parent(), Some(second));
}

/// `:s///c` opens no prompt on `MockHost`: after its keys the mode is
/// Normal with no prompt state, and the undo lands. With a prompt open the
/// route records the change as a new node instead.
#[test]
fn confirm_keys_leave_no_prompt_and_the_undo_lands() {
    let mut h = routing("abc def");
    h.feed("x");
    h.feed(":s/b/B/gc<CR>");
    assert!(h.engine().state().substitute_confirm().is_none());
    assert_eq!(h.mode(), Mode::Normal);
    h.godot_undo();
    assert_eq!(h.text(), "abc def");
    assert_eq!(node(&h), NodeId::ROOT);
    assert_eq!(h.undo_counters(), hit(1));
}

/// Visual that cannot be left while a host request is pending: no move.
#[test]
fn visual_with_pending_request_takes_the_forward_node() {
    let mut h = Harness::deferring_files("abc def\nsecond");
    h.attach_pull();
    set_mode(&mut h, GodotUndoMode::On);
    h.feed("x");
    let deleted = node(&h);
    h.feed(":w<CR>");
    assert_eq!(h.pending_requests(), 1);
    h.press(0, 1);
    h.drag(0, 3, SelectionMode::Pointer);
    h.release(SelectionMode::Pointer);
    assert!(h.mode().is_visual());

    h.godot_undo();
    assert!(h.mode().is_visual());
    assert_eq!(h.text(), "abc def\nsecond");
    assert_eq!(h.undo_counters(), miss(1));
    assert_eq!(
        h.engine().undo_tree().current_info().parent(),
        Some(deleted)
    );
}

/// With a typed Insert session open the undo belongs to the session: no
/// counter, no move, Insert goes on.
#[test]
fn typed_insert_godot_undo_merges() {
    let mut h = routing("abc def");
    h.feed("x");
    let deleted = node(&h);
    h.feed("ifoo");
    h.godot_undo();
    assert_eq!(h.text(), "fobc def");
    assert_eq!(h.mode(), Mode::Insert);
    assert!(h.engine().undo_tree().has_pending_group());
    assert_eq!(node(&h), deleted);
    assert_eq!(h.undo_counters(), UndoCounters::default());

    h.feed("<Esc>u");
    assert_eq!(h.text(), "bc def", "one node for the session");
}

/// Insert `<C-o>`, then Godot's undo: it lands, the one-shot Normal stays
/// open, its command runs and Insert goes on, as after `<C-o>u` (Vim:
/// `edit.c` `edit()`, `restart_edit`).
#[test]
fn ctrl_o_godot_undo_lands_and_insert_goes_on() {
    let mut h = Harness::godot_typing("abc def");
    h.attach_pull();
    set_mode(&mut h, GodotUndoMode::On);
    h.type_keys("x");
    let deleted = node(&h);
    h.type_keys("if<C-o>");
    assert!(h.engine().state().return_to().is_some());

    h.godot_undo();
    assert_eq!(h.text(), "bc def");
    assert_eq!(node(&h), deleted);
    assert!(h.engine().state().return_to().is_some());
    assert!(!h.engine().undo_tree().has_pending_group());
    assert_eq!(h.undo_counters(), hit(1));

    h.type_keys("l");
    assert_eq!(h.mode(), Mode::Insert, "the one-shot is used up");
    h.type_keys("g");
    assert_eq!(h.text(), "bgc def", "g is typed");
    h.type_keys("<Esc>");

    // The same session typed with the `f` never there.
    let mut typed = Harness::godot_typing("abc def");
    typed.attach_pull();
    typed.type_keys("xi<C-o>lg<Esc>");
    assert_eq!(typed.text(), h.text());
    for key in ["u", "u", "<C-r>", "<C-r>"] {
        h.type_keys(key);
        typed.type_keys(key);
        assert_eq!(h.text(), typed.text(), "{key}");
    }
}

// ── Several carets ──────────────────────────────────────────────────────

/// A node made at three carets: the move gives the engine its three
/// cursors back, and Godot's undo leaves one caret, so they collapse.
#[test]
fn multicursor_node_collapses() {
    let mut h = routing("abcd\nefgh\nijkl");
    h.editor_mut().add_caret(1, 0);
    h.editor_mut().add_caret(2, 0);
    h.feed("x");
    assert_eq!(h.text(), "bcd\nfgh\njkl");
    let first = node(&h);
    h.feed("x");
    assert!(h.engine().state().multi_cursor().is_active());

    h.godot_undo();
    assert_eq!(h.text(), "bcd\nfgh\njkl");
    assert_eq!(node(&h), first);
    assert!(!h.engine().state().multi_cursor().is_active());
    assert_eq!(h.editor().get_caret_count(), 1);
    assert_eq!(h.undo_counters(), hit(1));

    h.feed("x");
    assert_eq!(h.text(), "cd\nfgh\njkl", "one caret deletes");
    h.feed("uu");
    assert_eq!(h.text(), "abcd\nefgh\nijkl");
}

// ── The saved text ──────────────────────────────────────────────────────

/// A move onto the node of the last write, at a version Godot does not
/// read as saved: the tab reads saved again and the resource gets the text.
#[test]
fn saved_point_by_label_move() {
    let mut h = routing("one\ntwo");
    h.feed("x");
    h.godot_save();
    h.feed("x");
    h.feed("u");
    assert!(!h.modified(), "u tagged its own version");
    let writes = h.resource_writes().len();
    let names = h.name_changes();

    h.godot_undo();
    assert_eq!(h.text(), "e\ntwo");
    assert!(h.modified());
    h.godot_undo();
    assert_eq!(h.text(), "ne\ntwo");
    assert!(!h.modified(), "the landing is the saved node");
    assert_eq!(h.resource_writes().len(), writes + 1);
    assert_eq!(
        h.resource_writes().last().map(String::as_str),
        Some("ne\ntwo")
    );
    assert_eq!(h.name_changes(), names + 1);
    assert_eq!(h.undo_counters().label_hit, 2);

    // The tag was godot-vim's own: no save is counted for it.
    let pulled = h.pull_signal();
    assert!(pulled.save_point.is_some_and(|p| p.self_tagged));
}

/// Godot's undo back to the saved text with no label to land on: the node
/// recorded for it holds the saved text, so coming back to it reads saved.
/// In shadow it does not, as in 2.0.
#[test]
fn miss_at_saved_hash_reads_clean() {
    let keys = |h: &mut Harness| {
        h.feed("x");
        h.godot_save();
        let saved = h.editor().get_version();
        h.feed("x");
        h.journal_mut().drop_label(saved);
        h.godot_undo();
        assert_eq!(h.text(), "ne\ntwo");
        assert_eq!(h.undo_counters().route_miss, 1);
        assert!(!h.modified(), "Godot is back on its saved version");
        h.feed("x");
        h.feed("u");
        assert_eq!(h.text(), "ne\ntwo");
    };
    let mut h = routing("one\ntwo");
    keys(&mut h);
    assert!(!h.modified(), "the recorded node holds the saved text");

    let mut shadow = routing("one\ntwo");
    set_mode(&mut shadow, GodotUndoMode::Shadow);
    keys(&mut shadow);
    assert!(shadow.modified());
}

/// The same at a version Godot does not read as saved: the tab is tagged
/// saved there, as after a landing.
#[test]
fn miss_at_saved_hash_is_tagged_saved() {
    let mut h = routing("one\ntwo");
    h.feed("x");
    h.godot_save();
    let saved = h.editor().get_version();
    h.feed("x");
    h.feed("u");
    assert_ne!(h.editor().get_saved_version(), saved, "u tagged its own");
    h.godot_undo();
    h.journal_mut().drop_label(saved);
    let names = h.name_changes();

    h.godot_undo();
    assert_eq!(h.text(), "ne\ntwo");
    assert_eq!(h.undo_counters().route_miss, 1);
    assert!(!h.modified());
    assert_eq!(h.name_changes(), names + 1);
}

// ── Equal texts ─────────────────────────────────────────────────────────

/// One Godot step whose net change is nothing, undone by Godot: the texts
/// are equal and the tree moves all the same, so `u` finds nothing older.
#[test]
fn equal_text_undo_moves_the_tree() {
    let mut h = routing("abc def");
    h.feed(":normal! xP<CR>");
    assert_eq!(h.text(), "abc def");
    assert_ne!(node(&h), NodeId::ROOT);
    assert_ne!(h.editor().get_version(), 0);

    undo_unpulled(&mut h);
    // What Godot's undo restores with the text: a selection.
    h.godot_edit(|m| crate::controller::sync::SyncPort::select(m, (0, 1), (0, 3)));
    let before = godot_side(&h);
    let pulled = h.pull_signal();
    assert_eq!(pulled.edit.map(|e| e.class), Some(EditClass::GodotUndo));
    assert_eq!(godot_side(&h), before);
    assert_eq!(node(&h), NodeId::ROOT);
    assert!(!h.engine().undo_tree().can_undo(), "nothing older");
    assert_eq!(h.selection(), None, "the view step ran");
    assert_eq!((h.caret(), h.engine_cursor()), ((0, 1), (0, 1)));
}

/// Two Godot versions with one text and one node, and Godot's undo between
/// them: a landing on the node the tree is on. Nothing moves, so no jump is
/// recorded.
#[test]
fn landing_on_the_current_node_records_no_jump() {
    let mut h = routing("one\ntwo\nthree\nfour");
    h.feed("x");
    let at = node(&h);
    h.godot_edit_notified(|m| {
        m.begin_complex_operation();
        m.insert_text("Z", 0, 0);
        m.remove_text(0, 0, 0, 1);
        m.end_complex_operation();
    });
    assert_eq!(node(&h), at, "no text changed, no node");
    h.feed("jjj");
    let jumps = h.jumplist_len();

    undo_unpulled(&mut h);
    let pulled = h.pull_signal();
    assert_eq!(pulled.edit.map(|e| e.class), Some(EditClass::GodotUndo));
    assert_eq!(node(&h), at);
    assert_eq!(h.undo_counters().label_hit, 1);
    assert_eq!(h.jumplist_len(), jumps);
}

/// The same with the start text saved: the buffer reads saved, on a node of
/// the saved set.
#[test]
fn equal_text_undo_onto_the_saved_text_reads_clean() {
    let mut h = routing("abc def");
    h.godot_save();
    h.feed(":normal! xP<CR>");
    assert!(h.modified());
    h.godot_undo();
    assert_eq!(node(&h), NodeId::ROOT);
    assert!(!h.modified());
    assert_eq!(
        h.resource_writes().last().map(String::as_str),
        Some("abc def")
    );
}

/// Ctrl+S then Ctrl+Z in one frame: the saved node is the one that was left,
/// not the one of the write before it. `<C-r>` onto it reads saved, and `u`
/// back does not.
#[test]
fn save_then_undo_before_the_pull_moves_the_saved_point() {
    for mode in [GodotUndoMode::On, GodotUndoMode::Off] {
        let mut h = routing("xyz");
        set_mode(&mut h, mode);
        h.feed("x");
        let saved = h.current_node().1;
        h.godot_save();
        h.godot_undo();
        assert_eq!(h.text(), "xyz");
        assert_eq!(h.saved_seqs(), [saved], "{mode:?}");
        assert!(h.modified(), "{mode:?}");
        h.feed(if mode == GodotUndoMode::On {
            "<C-r>"
        } else {
            "u"
        });
        assert_eq!(h.text(), "yz");
        assert!(!h.modified(), "{mode:?}");
        h.feed("u");
        assert_eq!(h.text(), "xyz");
        assert!(h.modified(), "{mode:?}");
    }
}

/// The same inside a session, where the saved text has no node: the part cut
/// at that text later reads saved.
#[test]
fn save_then_undo_inside_a_session_keeps_the_saved_text() {
    let mut h = routing("xyz");
    h.feed("Rb");
    h.godot_save();
    h.godot_undo();
    assert_eq!(h.text(), "xyz");
    h.feed("ba<Esc>");
    h.godot_undo();
    assert_eq!(h.text(), "byz");
    assert_eq!(h.undo_counters().split_ok, 1);
    assert!(!h.modified());
}

/// `u` back to the saved text, then a save that also changes the text (trim
/// on save) before the next pull: that save counts, and `u` back to what was
/// saved before it reads changed.
#[test]
fn a_save_after_u_to_the_saved_text_is_seen() {
    let mut h = routing("xyz");
    h.feed("xu");
    assert!(!h.modified());
    h.godot_edit(|editor| editor.insert_text("ab", 0, 0));
    h.godot_save();
    h.pull_signal();
    assert_eq!(h.saved_seqs(), [h.current_node().1]);
    h.feed("u");
    assert_eq!(h.text(), "xyz");
    assert!(h.modified());
}

/// A clean buffer in the background, undone by Godot and saved: a save of an
/// older version, not a file read again. The labels Godot's redo needs stay.
#[test]
fn undone_and_saved_in_the_background_is_no_reload() {
    let mut h = routing("xyz");
    h.feed("x");
    h.godot_save();
    h.pull_signal();
    let changed = h.current_node().1;
    let pulled = h.visit_other_buffer(|editor| {
        editor.undo();
        editor.tag_saved_version();
    });
    assert_eq!(pulled.edit.map(|e| e.class), Some(EditClass::GodotUndo));
    assert_eq!(node(&h), NodeId::ROOT);
    assert_eq!(h.saved_seqs(), [0]);
    h.godot_edit(MockTextEdit::redo);
    h.pull_signal();
    assert_eq!(h.text(), "yz");
    assert_eq!(h.current_node().1, changed);
}

/// In shadow the equal-text undo is still no edit to the rest of the pull.
#[test]
fn equal_text_undo_in_shadow_is_no_edit() {
    let mut h = routing("abc def");
    set_mode(&mut h, GodotUndoMode::Shadow);
    h.feed(":normal! xP<CR>");
    let at = node(&h);
    undo_unpulled(&mut h);
    let pulled = h.pull_signal();
    assert_eq!(pulled.edit, None);
    assert_eq!(node(&h), at);
}

// ── Unsure ──────────────────────────────────────────────────────────────

/// A landing puts the tree on the node whose label matches the live text,
/// so the tree and the text agree again.
#[test]
fn acted_land_clears_unsure() {
    let mut h = routing("abc def");
    h.feed("x");
    let first = node(&h);
    h.feed("x");
    let second = node(&h);
    h.undo_store_mut().finish_entry(&[second], |_| None);
    h.feed("u");
    assert_eq!(h.text(), "c def", "the step was skipped");
    assert!(h.journal().is_unsure());
    assert_eq!(node(&h), first, "the tree is one node off the text");

    h.godot_undo();
    assert_eq!(h.text(), "bc def");
    assert_eq!(node(&h), first);
    assert!(!h.journal().is_unsure());
    assert_eq!(
        h.live_label().map(|l| l.node),
        Some(first),
        "labels are written again"
    );
}

// ── What cannot be landed on ────────────────────────────────────────────

/// A buffer whose tree has a node inside a change: `x`, then `:m`, which is
/// two nodes. Returns that node and the node of the `x`.
fn with_a_node_inside_a_change() -> (Harness, (NodeId, u64), (NodeId, u64)) {
    let mut h = routing("a\nb\nc");
    h.feed("x");
    let deleted = h.current_node();
    h.feed(":m+1<CR>");
    let tree = h.engine().undo_tree();
    let inside = tree.current_info().parent().expect("a parent");
    let info = tree.node_info(inside).expect("a node");
    assert!(info.goes_on());
    let inside = (inside, info.sequence());
    (h, inside, deleted)
}

/// Godot's undo to a text inside a change of several nodes moves nothing.
#[test]
fn godot_undo_inside_a_change_takes_the_forward_node() {
    let mut h = routing_with("nnoremap Q :undojoin<CR>x", "abcdef");
    h.feed("xQ");
    assert_eq!(h.text(), "cdef");
    let joined = node(&h);
    h.godot_undo();
    assert_eq!(h.text(), "bcdef");
    assert_eq!(h.undo_counters(), miss(1));
    assert_eq!(h.engine().undo_tree().current_info().parent(), Some(joined));
}

/// A landing on a node inside a change is refused before anything is
/// touched: the tree, a waiting operator, the agreed text and the journal
/// are as before.
#[test]
fn land_inside_a_change_changes_nothing() {
    let (mut h, inside, deleted) = with_a_node_inside_a_change();
    h.feed("u");
    assert_eq!(h.current_node(), deleted);
    h.feed("d");
    undo_unpulled(&mut h);
    let agreed = h.agreed_text();
    assert_ne!(h.editor().get_text(), agreed);

    assert!(!h.land_on(inside.0, inside.1));
    assert_eq!(h.current_node(), deleted);
    assert!(!h.engine().pending_command_display().is_empty());
    assert_eq!(h.agreed_text(), agreed);
    assert!(!h.journal().is_unsure());

    // A node that is gone, and a sequence that is not the node's.
    assert!(!h.land_on(NodeId::new(999), 999));
    assert!(!h.land_on(deleted.0, deleted.1 + 100));
    assert_eq!(h.current_node(), deleted);
    assert_eq!(h.agreed_text(), agreed);
}

/// A move that does not end on its node is a bug: a debug build stops.
#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "the tree is not on node")]
fn a_move_that_ends_elsewhere_asserts() {
    let (mut h, inside, _) = with_a_node_inside_a_change();
    h.feed("u");
    let _ = h.move_tree_to(inside.0, inside.1);
}

/// In a release build the tree goes back where it was and the move says no.
#[test]
#[cfg(not(debug_assertions))]
fn a_move_that_ends_elsewhere_puts_the_tree_back() {
    let (mut h, inside, deleted) = with_a_node_inside_a_change();
    h.feed("u");
    assert_eq!(h.current_node(), deleted);
    assert!(!h.move_tree_to(inside.0, inside.1));
    assert_eq!(h.current_node(), deleted);
    assert!(!h.journal().is_unsure());
    h.feed("u");
    assert_eq!(h.text(), "a\nb\nc");
    h.feed("<C-r><C-r>");
    assert_eq!(h.text(), "b\n\nc");
}

// ── The same as a typed undo ────────────────────────────────────────────

const LINES: &str = "one two\nthree four\nfive six\nseven\n";

/// Two harnesses after the same keys: one for typed undo commands, one for
/// Godot's undo.
fn pair(keys: &str) -> (Harness, Harness) {
    let (mut typed, mut routed) = (routing(LINES), routing(LINES));
    typed.feed(keys);
    routed.feed(keys);
    assert_eq!(left(&routed), left(&typed));
    (typed, routed)
}

/// The move leaves what a typed `u` leaves (Vim: `undo.c` `u_undoredo()`
/// restores the marks, the Visual area and the cursor, and sets the
/// previous-context mark with `setpcmark()`): on a line of changes, over a
/// branch, and on a node made at several carets.
#[test]
fn apply_effect_undo_moves_like_u() {
    let keys = "jmaviw<Esc>ggddGpggV<Esc>Gx2g;";
    let (mut typed, mut routed) = pair(keys);
    let before = left(&typed);
    for _ in 0..3 {
        typed.feed("u");
        routed.godot_undo();
        assert_eq!(left(&routed), left(&typed));
    }
    assert_ne!(left(&typed), before);
    typed.feed("<C-r>");
    routed.godot_redo();
    assert_eq!(left(&routed), left(&typed));
}

/// To another branch in one move: Godot's undo of a `u` and of the change
/// after it. vim-core's `:undo N` records no jump where Vim's does
/// (`undo.c` `undo_time()` goes through `u_undoredo()`), so the typed side
/// makes the same way with `u` and `<C-r>`.
#[test]
fn apply_effect_undo_moves_like_u_over_a_branch() {
    let keys = "jmaviw<Esc>ggddGp";
    let (mut typed, mut routed) = pair(keys);
    let top = routed.current_node();
    for h in [&mut typed, &mut routed] {
        h.feed("u");
        h.feed("ggx");
        h.feed("G");
    }
    assert_eq!(left(&routed), left(&typed));

    // Godot: the `x`, then the `u`. Vim: `u` off the `x`, `<C-r>` cannot
    // take the older branch, so `:undo N` goes there.
    undo_unpulled(&mut routed);
    undo_unpulled(&mut routed);
    routed.pull_signal();
    assert_eq!(routed.current_node(), top);
    assert_eq!(routed.undo_counters().label_hit, 1);

    typed.feed(&format!(":undo {}<CR>", top.1));
    assert_eq!(typed.current_node(), top);
    let (mut a, mut b) = (left(&routed), left(&typed));
    // The jump and the previous-context mark: the move records them as `u`
    // does, vim-core's `:undo N` does not.
    for side in [&mut a, &mut b] {
        side.jumplist.clear();
        side.marks.retain(|(name, _)| !matches!(name, '\'' | '`'));
    }
    assert_eq!(a, b);
    assert_ne!(left(&routed).jumplist, left(&typed).jumplist);
}

/// After a landing `u`, `<C-r>`, `g-`, `g+` and `:undo N` go where they go
/// after a typed `:undo N` to the same node.
#[test]
fn landing_leaves_the_current_sequence_like_undo_n() {
    for follow in [
        "u",
        "<C-r>",
        "g-",
        "g+",
        ":undo 3<CR>",
        ":undo 0<CR>",
        "g-g-g+",
    ] {
        // A line of three changes, back by one.
        let mut typed = routing("abcdef");
        let mut routed = routing("abcdef");
        typed.feed("xxx:undo 2<CR>");
        routed.feed("xxx");
        routed.godot_undo();
        assert_eq!(routed.current_node(), typed.current_node(), "{follow}");
        typed.feed(follow);
        routed.feed(follow);
        assert_eq!(routed.text(), typed.text(), "line, {follow}");
        assert_eq!(routed.current_node(), typed.current_node(), "{follow}");

        // Two branches under the first change; back to the older one.
        let mut typed = routing("abcdef");
        let mut routed = routing("abcdef");
        typed.feed("xxurZ:undo 2<CR>");
        routed.feed("xxurZ");
        undo_unpulled(&mut routed);
        undo_unpulled(&mut routed);
        routed.pull_signal();
        assert_eq!(routed.text(), typed.text(), "{follow}");
        assert_eq!(routed.current_node(), typed.current_node(), "{follow}");
        typed.feed(follow);
        routed.feed(follow);
        assert_eq!(routed.text(), typed.text(), "branch, {follow}");
        assert_eq!(routed.current_node(), typed.current_node(), "{follow}");
    }
}

/// After `g-` stopped above a change, the tree's current sequence is not
/// its node's. A landing from there still goes by the node.
#[test]
fn landing_after_a_stop_above() {
    let mut h = routing("abcdef");
    h.feed("x");
    let first = node(&h);
    h.feed("xx");
    h.feed("g-");
    assert_eq!(h.text(), "cdef");
    h.godot_undo();
    assert_eq!(h.text(), "def", "Godot took the g- back");
    h.godot_undo();
    h.godot_undo();
    assert_eq!(h.text(), "bcdef");
    assert_eq!(node(&h), first);
    assert_eq!(h.undo_counters().route_miss, 0);
    h.feed("g-");
    assert_eq!(h.text(), "abcdef");
}

// ── The switch ──────────────────────────────────────────────────────────

/// `:vimdebug godotundo on` acts from the next pull.
#[test]
fn godotundo_on_acts() {
    let mut h = Harness::new("abc def");
    h.attach_pull();
    h.feed("xx");
    h.feed(":vimdebug godotundo on<CR>");
    h.godot_undo();
    h.feed("u");
    assert_eq!(h.text(), "abc def");
    h.feed(":vimdebug godotundo<CR>");
    assert!(
        status_text(&h).starts_with("godotundo on (session; "),
        "{}",
        status_text(&h)
    );
}
