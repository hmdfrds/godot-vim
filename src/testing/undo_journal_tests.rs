//! The undo journal and the classifier of Godot's undo and redo
//! (`state::undo_journal`, `controller::undo_route`) on `MockHost`.

use vim_core::execution::{ExternalEditKind, VimEngine};
use vim_core::primitives::NodeId;
use vim_core::state::Marks;

use super::mock_host::Harness;
use crate::bridge::port::TextEditorPort;
use crate::controller::sync::SelectionMode;
use crate::controller::undo_route::{classify, Outcome};
use crate::controller::view::Route;
use crate::state::undo_journal::{Relabel, UndoCounters};
use crate::state::undo_store::{Peek, PeekStep};
use crate::testing::MockTextEdit;
use crate::types::StatusMessage;

/// An attached buffer: the attach pull wrote the first label.
fn attached(text: &str) -> Harness {
    let mut h = Harness::new(text);
    h.attach_pull();
    h
}

fn hit(n: u64) -> UndoCounters {
    UndoCounters {
        label_hit: n,
        ..UndoCounters::default()
    }
}

/// The node the live version's label names.
fn live_node(h: &Harness) -> Option<NodeId> {
    h.live_label().map(|l| l.node)
}

/// Godot's `undo()` with no `text_changed` after it yet.
fn undo_unpulled(h: &mut Harness) {
    h.godot_edit(MockTextEdit::undo);
}

/// What `TextEdit::set_text` does with history on.
fn set_text(m: &mut MockTextEdit, text: &str) {
    let last = m.get_line_count() - 1;
    let end = m.get_line(last).chars().count() as i32;
    m.begin_complex_operation();
    m.remove_text(0, 0, last, end);
    m.insert_text(text, 0, 0);
    m.end_complex_operation();
    m.set_caret_line(0);
    m.set_caret_column(0);
}

/// What the rest of the editor sees: the text, Godot's version and both
/// ends of its history, the tree's node and the mode.
fn observed(
    h: &Harness,
) -> (
    String,
    u32,
    bool,
    bool,
    (NodeId, u64),
    vim_core::primitives::Mode,
) {
    let editor = h.editor();
    (
        h.text(),
        editor.get_version(),
        editor.has_undo(),
        editor.has_redo(),
        h.current_node(),
        h.mode(),
    )
}

/// Move the tree to the parent of its node, and nothing else.
fn step_up(h: &mut Harness) {
    let tree = h.engine_mut().undo_tree_mut();
    let _ = tree.undo(&mut Marks::default(), &mut None);
}

// ── Where labels are written ────────────────────────────────────────────

/// An arrow in Replace ends the undo node and opens the next group in one
/// key, as in Insert (Vim: `edit.c` `ins_left` calls `start_arrow`, which
/// stops the insert; the next typed character begins a new undo entry). The
/// version that holds `foo` is labelled though that entry ends with a group
/// open, so Godot's undo of the `b` lands on the first node.
#[test]
fn label_at_insert_break() {
    let mut h = attached("xyz");
    h.feed("Rfoo<Left>");
    let first = h.current_node().0;
    assert_ne!(first, NodeId::ROOT, "the arrow ended the first node");
    assert_eq!(live_node(&h), Some(first));
    h.feed("b<Esc>");
    assert_eq!(h.text(), "fob");

    h.godot_undo();
    assert_eq!(h.text(), "foo");
    assert_eq!(h.undo_counters(), hit(1));
}

/// A caret the host moved in Replace (a click) does not end the node: one
/// node holds both sides of it, and Godot's undo of the `b` is a split.
#[test]
fn click_in_replace_keeps_the_group_open() {
    let mut h = attached("xyz");
    h.feed("Rfoo");
    h.place_caret(0, 1);
    h.caret_step(Route::Caret);
    assert!(h.engine().undo_tree().has_pending_group());
    assert_eq!(h.current_node().0, NodeId::ROOT);
    assert_eq!(h.live_label(), None);
    h.feed("b<Esc>");
    assert_eq!(h.text(), "fbo");
    assert_eq!(h.journal().versions(), [0, 8]);

    h.godot_undo();
    assert_eq!(h.text(), "foo");
    let expected = UndoCounters {
        split_ok: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
}

/// `<C-g>u` at the end of a mapping is the same break: the pass ends with
/// the new group empty, so the first node is labelled and Godot's undo of
/// what follows lands on it.
#[test]
fn break_at_the_end_of_a_pass_is_labelled() {
    let mut engine = VimEngine::new();
    let _ = crate::config::source_text(&mut engine, "inoremap ;; ;<C-g>u");
    let mut h = Harness::with_engine(engine, "xyz");
    h.attach_pull();
    h.feed("ia;;b<Esc>");
    assert_eq!(h.text(), "a;bxyz");

    h.godot_undo();
    assert_eq!(h.text(), "a;xyz");
    assert_eq!(h.undo_counters(), hit(1));
}

/// A break with text on both sides inside one pass: no version ever holds
/// the first node's text, so it has no label. Godot's undo into the pass is
/// then no landing: the labels around it are not a node and its parent.
#[test]
fn break_inside_one_pass_is_a_miss() {
    let mut engine = VimEngine::new();
    let _ = crate::config::source_text(&mut engine, "inoremap ;; ;<C-g>u,");
    let mut h = Harness::with_engine(engine, "xyz");
    h.attach_pull();
    h.feed("ia;;b<Esc>");
    assert_eq!(h.text(), "a;,bxyz");
    let labelled: Vec<NodeId> = h
        .journal()
        .versions()
        .into_iter()
        .filter_map(|v| h.journal().label(v))
        .map(|l| l.node)
        .collect();
    assert_eq!(labelled.len(), 2, "the start and the end: {labelled:?}");

    undo_unpulled(&mut h);
    undo_unpulled(&mut h);
    h.pull_signal();
    assert_eq!(h.text(), "axyz");
    let expected = UndoCounters {
        route_miss: 1,
        split_miss: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
}

/// A change that changes no text pushes no Godot operation, so two nodes
/// share one version: its label follows the current node.
#[test]
fn identity_node_takes_the_label() {
    let mut h = attached("abc def");
    h.feed("x");
    let deleted = h.current_node().0;
    let version = h.editor().get_version();
    assert_eq!(live_node(&h), Some(deleted));

    h.feed("guu");
    assert_eq!(h.editor().get_version(), version, "no Godot operation");
    let identity = h.current_node().0;
    assert_ne!(identity, deleted);
    assert_eq!(live_node(&h), Some(identity));

    h.feed("u");
    assert_eq!(h.editor().get_version(), version);
    assert_eq!(live_node(&h), Some(deleted));
}

#[test]
fn labels_only_when_the_node_holds_the_text() {
    let mut h = attached("abc");
    h.feed("ifoo");
    assert_eq!(h.live_label(), None, "a group with text in it is open");
    h.feed("<Esc>");
    assert_eq!(live_node(&h), Some(h.current_node().0));
}

#[test]
fn signal_pull_writes_the_label() {
    let mut h = attached("abc");
    h.feed("x");
    h.godot_undo();
    let forward = h.current_node().0;
    assert_eq!(live_node(&h), Some(forward), "no key ran after the pull");
}

/// A Godot edit and a key before the deferred signal: the key's entry pulls
/// first, and the node that pull made is labelled before the key edits.
#[test]
fn pull_node_is_labelled_before_the_keys_edit() {
    let mut h = attached("abc def");
    h.godot_edit(|m| m.insert_text("Z", 0, 0));
    h.feed("x");
    assert_eq!(h.text(), "Zbc def", "the caret goes with the insert");

    h.godot_undo();
    assert_eq!(h.text(), "Zabc def");
    assert_eq!(h.undo_counters(), hit(1));
}

/// An external edit vim-core finds unreconciled while an Insert group is
/// open: it commits the group, records the edit as a node of its own and
/// reopens a group. The live version names the edit's node, and nothing
/// names the committed Insert node.
#[test]
fn drift_edit_in_insert_labels_its_node() {
    let mut h = attached("abc def");
    h.feed("if");
    h.godot_edit(|m| m.insert_text("Z", 0, 5));
    h.feed_after_silent_refresh("g");
    assert_eq!(h.drift_nodes(), 1);
    let edit = h.current_node().0;
    h.pull_signal();

    assert_eq!(live_node(&h), Some(edit));
    let named: Vec<NodeId> = h
        .journal()
        .versions()
        .into_iter()
        .filter_map(|v| h.journal().label(v))
        .map(|l| l.node)
        .collect();
    assert_eq!(named, [NodeId::ROOT, edit]);
}

// ── Truncating and forgetting ───────────────────────────────────────────

#[test]
fn label_truncated_before_forward_ops() {
    let mut h = attached("abc def");
    h.feed("xx");
    assert_eq!(h.journal().versions(), [0, 1, 2]);
    h.godot_undo();
    assert_eq!(
        h.journal().versions(),
        [0, 1, 2],
        "the redo area keeps its label"
    );

    h.feed("x");
    assert_eq!(h.journal().versions(), [0, 1, 3]);
}

/// The pull finds Godot's history gone: the tree is fenced, and every
/// label and the floor go with it.
#[test]
fn label_forgotten_on_fence() {
    let mut h = attached("abc def");
    h.feed("xx");
    h.godot_edit(|m| {
        set_text(m, "new");
        m.clear_undo_history();
    });
    let pulled = h.pull_signal();
    assert!(pulled.edit.is_some_and(|e| e.fenced));

    let version = h.editor().get_version();
    assert_eq!(h.journal().versions(), [version]);
    assert_eq!(h.journal().floor(), Some(version));
    assert_eq!(live_node(&h), Some(NodeId::ROOT));
}

/// The other place that drops the history: the `text_set` reload.
#[test]
fn label_forgotten_on_reload_without_history() {
    let mut h = attached("abc def");
    h.feed("xx");
    h.godot_edit(|m| {
        set_text(m, "new");
        m.clear_undo_history();
    });
    h.text_set_without_history();
    assert!(h.journal().versions().is_empty());
    assert_eq!(h.journal().floor(), None);

    h.pull_signal();
    let version = h.editor().get_version();
    assert_eq!(h.journal().floor(), Some(version));
    assert_eq!(live_node(&h), Some(NodeId::ROOT));
}

#[test]
fn label_forgotten_on_prune() {
    let mut h = attached("abcdef");
    h.feed(":set ul=1<CR>");
    h.feed("xxx");
    let tree = h.engine().undo_tree();
    for version in h.journal().versions() {
        let label = h.journal().label(version).expect("label");
        assert!(
            tree.node_info(label.node)
                .is_some_and(|n| n.sequence() == label.seq),
            "v{version} names a pruned node"
        );
    }
    assert_eq!(live_node(&h), Some(h.current_node().0));
}

/// A node whose stored change is replaced by one ending in another text
/// loses its label; replaced by one ending in the same text, it keeps it.
#[test]
fn label_forgotten_on_overwrite() {
    let mut h = attached("abc def");
    h.feed("x");
    let node = h.current_node().0;
    let version = h.editor().get_version();
    let buffer = h.shell_state_mut().buffer(Harness::editor_id());
    buffer.record_undo_node(node, "abc def", "bc def");
    assert!(h.journal().label(version).is_some(), "the same text");

    let buffer = h.shell_state_mut().buffer(Harness::editor_id());
    buffer.record_undo_node(node, "abc def", "abc");
    assert_eq!(h.journal().label(version), None);
    assert_eq!(h.journal().versions(), [0]);
}

/// A tab switch detaches: labels are kept and none is written. The attach
/// pull records what Godot changed meanwhile as one node and labels it.
#[test]
fn reattach_keeps_floor() {
    let mut h = attached("abc def");
    h.feed("x");
    h.leave_buffer();
    h.godot_edit(|m| m.insert_text("Z", 0, 0));
    assert_eq!(h.journal().versions(), [0, 1]);

    h.attach_pull();
    assert_eq!(h.journal().floor(), Some(0));
    assert_eq!(h.journal().versions(), [0, 1, 2]);
    assert_eq!(live_node(&h), Some(h.current_node().0));
}

/// A background tab reloaded from disk loses Godot's history: the attach
/// pull fences, the journal starts again, and Godot's undo of the next
/// change lands.
#[test]
fn background_reload_then_ctrlz_lands() {
    let mut h = attached("abc def");
    h.feed("x");
    h.leave_buffer();
    h.godot_edit(|m| {
        set_text(m, "from disk");
        m.clear_undo_history();
        m.tag_saved_version();
    });
    h.attach_pull();
    assert_eq!(h.journal().versions().len(), 1);

    h.feed("x");
    h.godot_undo();
    assert_eq!(h.text(), "from disk");
    assert_eq!(h.undo_counters(), hit(1));
}

// ── Unsure: the tree and the text may disagree ──────────────────────────

/// `xx`, then the second node's stored change is lost and `u` skips it.
fn after_a_skipped_step() -> Harness {
    let mut h = attached("abc def");
    h.feed("xx");
    let node = h.current_node().0;
    h.undo_store_mut().finish_entry(&[node], |_| None);
    h.feed("u");
    assert_eq!(h.text(), "c def", "the step was skipped");
    h
}

#[test]
fn skipped_step_writes_no_label() {
    let mut h = after_a_skipped_step();
    let ahead = h.current_node().0;
    assert!(h.journal().is_unsure());
    assert_ne!(live_node(&h), Some(ahead));

    h.pull_signal();
    assert_ne!(live_node(&h), Some(ahead), "nor in a later entry");
    let expected = UndoCounters {
        label_unchecked: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
}

/// A step whose stored change does not fit the text takes the nearest
/// checkpoint's text, which is another node's.
#[test]
fn checkpoint_fallback_writes_no_label() {
    let text = "a".repeat(100);
    let mut h = attached(&text);
    for _ in 0..70 {
        h.feed("x");
    }
    let node = h.current_node().0;
    h.undo_store_mut()
        .record(node, "longer before", "longer after!");
    let before = h.text();
    h.feed("u");
    assert_ne!(h.text(), before, "the fallback gave a text");
    assert!(h.journal().is_unsure());
    let reached = h.current_node().0;
    assert_ne!(live_node(&h), Some(reached));

    h.pull_signal();
    assert_ne!(live_node(&h), Some(reached));
    assert_eq!(h.undo_counters().label_unchecked, 1);
}

/// A node made from the live text holds it, whatever the tree was doing.
#[test]
fn new_change_clears_unsure() {
    let mut h = after_a_skipped_step();
    h.feed("x");
    assert!(!h.journal().is_unsure());
    assert_eq!(live_node(&h), Some(h.current_node().0));
}

/// While unsure a landing is decided by the label's length and hash alone.
#[test]
fn unsure_land_skips_the_peek() {
    let mut h = after_a_skipped_step();
    h.godot_undo();
    assert_eq!(h.text(), "bc def");
    let expected = UndoCounters {
        label_hit: 1,
        label_unchecked: 2,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
    assert!(
        !h.journal().is_unsure(),
        "the pull's node holds the live text"
    );
}

/// A panic after the engine committed its node and before Godot was
/// written leaves the tree one node ahead of the text. No label names that
/// node, in the recovery or in the next entry.
#[test]
fn panic_then_entry_writes_no_label() {
    let mut h = attached("abc def");
    h.feed("x");
    let before = h.current_node().0;
    h.panic_before_commit();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.feed("x")));
    assert!(caught.is_err());
    h.recover_from_panic();

    let ahead = h.current_node().0;
    assert_ne!(ahead, before, "the engine committed the node");
    assert_eq!(h.text(), "bc def", "and Godot was not written");
    h.pull_signal();
    assert_eq!(live_node(&h), Some(before));
    assert!(h.journal().is_unsure());
}

// ── The classifier ──────────────────────────────────────────────────────

#[test]
fn multi_pop_one_pull() {
    let mut h = attached("abc def");
    h.feed("xxx");
    undo_unpulled(&mut h);
    undo_unpulled(&mut h);
    h.pull_signal();
    assert_eq!(h.text(), "bc def");
    assert_eq!(h.undo_counters(), hit(1));
}

/// Godot's redo lands the same way. A Vim `u` is counted when Godot's own
/// stack holds the same step, which it does not once that `u` is on it.
#[test]
fn redo_lands_and_native_steps_are_counted() {
    let mut h = attached("abc def");
    h.feed("xx");
    h.feed("u");
    assert_eq!(h.undo_counters().native_eligible, 1);
    h.feed("u");
    assert_eq!(h.undo_counters().native_eligible, 1);

    h.godot_undo();
    assert_eq!(h.text(), "bc def");
    h.godot_redo();
    assert_eq!(h.text(), "abc def");
    let expected = UndoCounters {
        label_hit: 2,
        native_eligible: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
}

/// A label below a version where Godot had nothing left to undo is not a
/// step its stack holds.
#[test]
fn native_steps_stop_at_godots_bottom() {
    let mut h = attached("abc def");
    h.feed("xx");
    let version = h.editor().get_version();
    h.journal_mut().note_bottom(version);
    h.feed("u");
    assert_eq!(h.undo_counters().native_eligible, 0);
}

/// One Godot operation whose net change is nothing, undone by Godot: the
/// texts are equal, and the pull classifies it all the same. The node's
/// stored change is empty, which checks nothing, so the landing counts as
/// unchecked. In shadow nothing else differs from off.
#[test]
fn equal_text_undo_is_classified() {
    let keys = |h: &mut Harness| {
        h.feed(":normal! xP<CR>");
        assert_eq!(h.text(), "abc def");
        assert_ne!(h.editor().get_version(), 0);
        h.godot_undo();
    };
    let mut h = attached("abc def");
    h.feed(":vimdebug godotundo shadow<CR>");
    keys(&mut h);
    let expected = UndoCounters {
        label_hit: 1,
        label_unchecked: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);

    let mut base = attached("abc def");
    base.feed(":vimdebug godotundo off<CR>");
    keys(&mut base);
    assert_eq!(base.undo_counters(), UndoCounters::default());
    assert_eq!(observed(&h), observed(&base));
}

#[test]
fn cmdline_godot_undo_is_a_miss() {
    let mut h = attached("abc def");
    h.feed("x:");
    h.godot_undo();
    assert!(h.mode().is_command_line());
    let expected = UndoCounters {
        route_miss: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
}

/// Visual that cannot be left while a host request is pending: the mode at
/// the classifier is still Visual.
#[test]
fn visual_with_pending_request_is_a_miss() {
    let mut h = Harness::deferring_files("abc def\nsecond");
    h.attach_pull();
    h.feed("x:w<CR>");
    assert_eq!(h.pending_requests(), 1);
    h.press(0, 1);
    h.drag(0, 3, SelectionMode::Pointer);
    h.release(SelectionMode::Pointer);
    assert!(h.mode().is_visual());

    h.godot_undo();
    assert!(h.mode().is_visual());
    assert_eq!(h.text(), "abc def\nsecond");
    let expected = UndoCounters {
        route_miss: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
}

/// `:s///c` does not reach its prompt on `MockHost`: the keys leave Normal
/// mode with no prompt state, so Godot's undo after them lands.
#[test]
fn confirm_prompt_godot_undo() {
    let mut h = attached("abc def");
    h.feed("x:s/b/B/gc<CR>");
    assert!(h.engine().state().substitute_confirm().is_none());
    assert!(h.mode().is_normal());
    h.godot_undo();
    assert_eq!(h.undo_counters(), hit(1));
}

/// `:m` is one change of two nodes and one Godot step: Godot's undo lands on
/// the node before both.
#[test]
fn godot_undo_of_a_move_lands() {
    let mut h = attached("a\nb\nc");
    h.feed("x");
    let before = h.current_node();
    h.feed(":m+1<CR>");
    assert_eq!(h.text(), "b\n\nc");
    let moved = h.current_node().0;
    let info = |h: &Harness, node| h.engine().undo_tree().node_info(node).expect("a node");
    assert!(info(&h, moved).joined());
    let first = info(&h, moved).parent().expect("a parent");
    assert!(info(&h, first).goes_on() && !h.journal().names(first));

    undo_unpulled(&mut h);
    let live = h.editor().get_text();
    let version = h.editor().get_version();
    let outcome = classify(
        h.journal(),
        h.engine().undo_tree(),
        h.undo_store(),
        &h.agreed_text(),
        &live,
        version,
    );
    let land = Outcome::Land {
        node: before.0,
        seq: before.1,
        checked: true,
    };
    assert_eq!(outcome, land);
    h.pull_signal();
    assert_eq!(h.text(), "\nb\nc");
    assert_eq!(h.undo_counters(), hit(1));
}

/// Vim's `u` of a `:m` walks two nodes where Godot has one step.
#[test]
fn u_of_a_move_is_native_eligible() {
    let mut h = attached("a\nb\nc");
    h.feed("x:m+1<CR>");
    h.feed("u");
    assert_eq!(h.text(), "\nb\nc");
    assert_eq!(h.undo_counters().native_eligible, 1);
}

/// `:undojoin` in a mapping makes one change of two Godot steps. Godot's undo
/// of the second stops inside the change, where no Vim command goes.
#[test]
fn godot_undo_inside_a_change_is_a_miss() {
    let mut engine = VimEngine::new();
    let _ = crate::config::source_text(&mut engine, "nnoremap Q :undojoin<CR>x");
    let mut h = Harness::with_engine(engine, "abc def");
    h.attach_pull();
    h.feed("xQ");
    assert_eq!(h.text(), "c def");
    let joined = h.current_node().0;
    let tree = h.engine().undo_tree();
    assert!(tree.node_info(joined).is_some_and(|n| n.joined()));

    h.godot_undo();
    assert_eq!(h.text(), "bc def");
    let expected = UndoCounters {
        route_miss: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
    assert_ne!(h.current_node().0, joined, "recorded as a new node");

    for text in ["c def", "abc def"] {
        h.feed("u");
        assert_eq!(h.text(), text);
    }
    assert!(!h.journal().is_unsure());
    assert_eq!(live_node(&h), Some(h.current_node().0));
}

/// The same inside the text of the second node, which would be a split of
/// half a change.
#[test]
fn godot_undo_into_a_joined_node_is_a_miss() {
    let mut engine = VimEngine::new();
    let _ = crate::config::source_text(&mut engine, "nnoremap Q :undojoin<CR>Rfoo<Esc>");
    let mut h = Harness::with_engine(engine, "abcdef");
    h.attach_pull();
    h.feed("xQ");
    assert_eq!(h.text(), "fooef");
    let expected = UndoCounters {
        route_miss: 1,
        ..UndoCounters::default()
    };
    h.godot_undo();
    assert_eq!(h.undo_counters(), expected, "{}", h.text());
}

/// Godot's undo of part of a node whose change goes on in a joined node: no
/// Vim command stops there, so it is no split.
#[test]
fn godot_undo_of_part_of_a_change_that_goes_on_is_a_miss() {
    let mut engine = VimEngine::new();
    let _ = crate::config::source_text(&mut engine, "nnoremap Q :undojoin<CR>x");
    let mut h = Harness::with_engine(engine, "xyz def");
    h.attach_pull();
    h.feed("Rab<Esc>");
    let first = h.current_node().0;
    h.feed("wQ");
    assert_eq!(h.text(), "abz ef");
    let info = |h: &Harness, node| h.engine().undo_tree().node_info(node).expect("a node");
    assert!(info(&h, h.current_node().0).joined());
    assert!(info(&h, first).goes_on());

    undo_unpulled(&mut h);
    undo_unpulled(&mut h);
    let live = h.editor().get_text();
    assert_eq!(live, "ayz def", "inside the first node");
    let outcome = classify(
        h.journal(),
        h.engine().undo_tree(),
        h.undo_store(),
        &h.agreed_text(),
        &live,
        h.editor().get_version(),
    );
    assert_eq!(
        outcome,
        Outcome::Miss(crate::controller::undo_route::MissReason::InsideChange)
    );
    h.pull_signal();
    let expected = UndoCounters {
        route_miss: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
}

/// Insert `<C-o>` leaves no undo group open: what was typed is a node by
/// then. Godot's undo in the one-shot Normal is classified like any other,
/// and so is the next one after `<Esc><Esc>`: the first `<Esc>` cancels the
/// command and Insert goes on (`edit.c` `edit()`, `restart_edit`).
#[test]
fn ctrl_o_godot_undo_is_classified() {
    let mut h = Harness::godot_typing("abc def");
    h.attach_pull();
    h.type_keys("xif<C-o>");
    assert!(!h.engine().undo_tree().has_pending_group());
    assert!(h.engine().state().return_to().is_some());

    h.godot_undo();
    assert_eq!(h.text(), "bc def");
    assert_eq!(h.undo_counters(), hit(1));

    h.type_keys("<Esc><Esc>");
    h.godot_undo();
    assert_eq!(h.text(), "abc def");
    assert_eq!(h.undo_counters(), hit(2));
}

/// After one `<Esc>` Insert goes on with a group open: Godot's undo belongs to
/// that session, and what it took back is the session's change.
#[test]
fn ctrl_o_esc_godot_undo_stays_in_insert() {
    let mut h = Harness::godot_typing("abc def");
    h.attach_pull();
    h.type_keys("xif<C-o><Esc>");
    assert!(h.mode().is_insert());
    assert!(h.engine().undo_tree().has_pending_group());

    h.godot_undo();
    assert_eq!(h.text(), "bc def");
    assert!(h.mode().is_insert());
    assert_eq!(h.undo_counters(), UndoCounters::default());

    h.type_keys("<Esc>");
    for text in ["fbc def", "bc def", "abc def"] {
        h.feed("u");
        assert_eq!(h.text(), text);
    }
    assert_eq!(h.orphaned_undo_groups(), 0);
}

/// With an undo group open the change belongs to the open session: nothing
/// is classified and no counter moves.
#[test]
fn open_group_is_not_classified() {
    let mut h = attached("abc def");
    h.feed("x");
    h.feed("ifoo");
    assert!(h.engine().undo_tree().has_pending_group());
    undo_unpulled(&mut h);
    assert!(!h.classify_godot_undo());
    assert_eq!(h.undo_counters(), UndoCounters::default());
}

#[test]
fn pending_mapping_is_a_miss() {
    let mut engine = VimEngine::new();
    let _ = crate::config::source_text(&mut engine, "nnoremap ,a x");
    let mut h = Harness::with_engine(engine, "abc def");
    h.attach_pull();
    h.feed("x,");
    assert!(h.engine().has_pending_mapping());

    h.godot_undo();
    assert_eq!(h.text(), "abc def");
    let expected = UndoCounters {
        route_miss: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
}

/// A label that passes its length and hash while its node does not hold
/// the text: counted, dropped, and no landing.
#[test]
fn label_wrong_counted() {
    let mut h = attached("abc def");
    h.feed("x");
    let (node, seq) = h.current_node();
    h.journal_mut().write_text(0, node, seq, "abc def");

    h.godot_undo();
    let expected = UndoCounters {
        route_miss: 1,
        label_wrong: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
    assert_ne!(live_node(&h), Some(node), "the entry's end wrote a new one");
}

/// A landing below the first text godot-vim saw.
#[test]
fn below_the_floor_is_preattach() {
    let mut h = Harness::new("abc def");
    h.godot_edit(|m| m.insert_text("Z", 0, 0));
    h.attach_pull();
    assert_eq!(h.journal().floor(), Some(1));

    h.godot_undo();
    let expected = UndoCounters {
        route_preattach: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
}

/// A failed macro (its `j` has no line to go to) leaves no group open: the
/// replay's change is one committed node, and Godot's undo of it lands.
#[test]
fn failed_macro_leaves_no_open_group() {
    let mut h = attached("abc def\nsecond");
    h.feed("Gqqibar<Esc>jq");
    h.feed("@q");
    assert_eq!(h.text(), "abc def\nbabarrsecond");
    assert_eq!(h.orphaned_undo_groups(), 0);
    assert!(!h.engine().undo_tree().has_pending_group());
    assert_eq!(live_node(&h), Some(h.current_node().0));

    h.godot_undo();
    assert_eq!(h.text(), "abc def\nbarsecond");
    assert_eq!(h.orphaned_undo_groups(), 0);
    assert_eq!(h.undo_counters(), hit(1));
}

/// Godot keeps 1024 operations and drops the oldest, so a chain loses its
/// head: undoing the rest of it ends on a version inside the chain. The
/// labels around it are the chain's node and its parent, so it is a split.
#[test]
fn cap_cut_chain_pop() {
    let mut h = attached("xyz");
    h.feed("Ra<Esc>");
    assert_eq!(
        h.journal().versions(),
        [0, 2],
        "one chain of two operations"
    );
    h.godot_edit_notified(|m| {
        for _ in 0..1023 {
            m.insert_text("-", 0, 3);
        }
    });
    for _ in 0..1024 {
        undo_unpulled(&mut h);
    }
    assert_eq!(h.editor().get_version(), 1);
    assert!(!h.editor().has_undo());
    h.pull_signal();

    assert_eq!(h.text(), "yz");
    let expected = UndoCounters {
        split_ok: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
    assert_eq!(h.journal().bottom(), Some(1));
}

/// The split's relabelling over two partial undos of `Rabc`: the kept part
/// takes the live version and the rest the top label; a second split of the
/// kept part drops its label and moves the top label to the new rest.
#[test]
fn classifier_relabels_repeated_press() {
    let mut h = attached("xyz");
    h.feed("0Rabc<Esc>");
    assert_eq!(h.journal().versions(), [0, 6]);

    let split_at = |h: &Harness, agreed: &str, live: &str, version: u32| {
        let outcome = classify(
            h.journal(),
            h.engine().undo_tree(),
            h.undo_store(),
            agreed,
            live,
            version,
        );
        match outcome {
            Outcome::Split(split) => split,
            other => panic!("v{version}: {other}"),
        }
    };
    // What acting on a split leaves: the kept part under the parent, the
    // rest under it, and the tree on the kept part.
    let act = |h: &mut Harness, parent: &str, live: &str, end: &str, relabel: &Relabel| {
        let mut made = Vec::new();
        while h.current_node().0 != NodeId::ROOT {
            step_up(h);
        }
        for (before, after) in [(parent, live), (live, end)] {
            h.engine_mut().set_shadow_text(before);
            crate::controller::reconcile::reconcile_external_text_change(
                h.engine_mut(),
                before,
                after,
                0,
                ExternalEditKind::HostNotified,
            );
            let node = h
                .engine_mut()
                .take_last_external_edit_node()
                .expect("a node");
            h.undo_store_mut().record(node, before, after);
            made.push((node, h.current_node().1));
        }
        step_up(h);
        h.journal_mut()
            .apply_relabel(relabel, made[0], made[1], live);
        (made[0], made[1])
    };

    let first = split_at(&h, "abc", "abz", 4);
    assert_eq!(first.parent, NodeId::ROOT);
    assert_eq!(
        (first.parent_text.as_str(), first.end_text.as_str()),
        ("xyz", "abc")
    );
    let relabel = Relabel {
        kept: 4,
        rest: 6,
        dropped: None,
    };
    assert_eq!(first.relabel, relabel);
    let (kept, rest) = act(&mut h, "xyz", "abz", "abc", &first.relabel);
    assert_eq!(h.journal().versions(), [0, 4, 6]);
    assert_eq!(h.journal().label(6).map(|l| l.node), Some(rest.0));

    let second = split_at(&h, "abz", "ayz", 2);
    assert_eq!(second.node, kept.0);
    assert_eq!(
        (second.parent_text.as_str(), second.end_text.as_str()),
        ("xyz", "abc")
    );
    let relabel = Relabel {
        kept: 2,
        rest: 6,
        dropped: Some(4),
    };
    assert_eq!(second.relabel, relabel);
    let (kept, rest) = act(&mut h, "xyz", "ayz", "abc", &second.relabel);
    assert_eq!(h.journal().versions(), [0, 2, 6]);
    assert_eq!(h.journal().label(2).map(|l| l.node), Some(kept.0));
    assert_eq!(h.journal().label(6).map(|l| l.node), Some(rest.0));
}

// ── The mode switch ─────────────────────────────────────────────────────

/// Shadow and Off give the same text, tree and Godot state on the same
/// keys; only the counters differ.
#[test]
fn shadow_mode_records_like_2_0() {
    let keys = |h: &mut Harness| {
        h.feed("xx0Rab<Esc>");
        h.godot_undo();
        h.godot_undo();
        h.feed("u");
        h.godot_redo();
        h.feed("x");
        h.godot_undo();
    };
    let mut shadow = attached("abc def");
    shadow.feed(":vimdebug godotundo shadow<CR>");
    keys(&mut shadow);
    let mut off = attached("abc def");
    off.feed(":vimdebug godotundo off<CR>");
    keys(&mut off);

    assert_eq!(observed(&shadow), observed(&off));
    assert_eq!(shadow.journal().versions(), off.journal().versions());
    assert_ne!(shadow.undo_counters(), UndoCounters::default());
    assert_eq!(off.undo_counters(), UndoCounters::default());
}

#[test]
fn godotundo_switch_applies_at_next_pull() {
    let mut h = attached("abc def");
    h.feed("x");
    undo_unpulled(&mut h);
    // The command's own entry pulls the undo first, still in on.
    h.feed(":vimdebug godotundo off<CR>");
    assert_eq!(h.undo_counters(), hit(1));
    assert_eq!(
        h.status(),
        &StatusMessage::Info("godotundo off: Godot's undo is recorded, not classified".into())
    );

    h.feed("x");
    h.godot_undo();
    assert_eq!(h.undo_counters(), hit(1), "off counts nothing");
}

/// Labels are written in every mode, so a switch to `on` finds the journal
/// full and the first Godot undo after it lands.
#[test]
fn off_then_on_lands() {
    let mut h = attached("abc def");
    h.feed(":vimdebug godotundo off<CR>");
    h.feed("x");
    h.feed(":vimdebug godotundo on<CR>");
    assert_eq!(
        h.status(),
        &StatusMessage::Info("godotundo on: Godot's undo moves Vim's undo history".into())
    );
    h.godot_undo();
    assert_eq!(h.undo_counters(), hit(1));
    assert_eq!(h.text(), "abc def");
    assert_eq!(h.current_node().0, NodeId::ROOT, "the tree moved");
}

#[test]
fn godotundo_shows_the_mode_its_source_and_the_counters() {
    let mut h = attached("abc def");
    h.feed("x");
    h.godot_undo();
    h.feed(":vimdebug godotundo<CR>");
    assert_eq!(
        h.status(),
        &StatusMessage::Info(
            "godotundo on (default; setting plugins/GodotVim/debug/godot_undo) \
             label_hit=1 label_miss=0 split_ok=0 split_miss=0 route_miss=0 \
             route_preattach=0 label_wrong=0 label_unchecked=0 native_eligible=0"
                .into()
        )
    );
}

#[test]
fn godotundo_bad_argument() {
    let mut h = attached("abc def");
    h.feed(":vimdebug godotundo maybe<CR>");
    let text = h.status().text().unwrap_or_default().to_owned();
    assert!(matches!(h.status(), StatusMessage::Error(_)), "{text}");
    assert!(
        text.contains("maybe") && text.contains("godotundo [off|shadow|on]"),
        "{text}"
    );
}

/// vim-core does not claim Ctrl+Shift+Z in Normal mode, so the key reaches
/// Godot's redo.
#[test]
fn c_s_z_unclaimed() {
    let h = Harness::new("abc");
    let key = vim_core::execution::parse_keys_from_string("<C-S-z>")[0];
    assert_eq!(h.engine().claim_key(key), vim_core::keymap::KeyClaim::Host);
}

// ── The store ───────────────────────────────────────────────────────────

/// A group begun twice and ended once is one node: its stored change runs
/// from the outer begin to the end, over both edits.
#[test]
fn nested_begin_one_node() {
    let mut h = attached("a");
    let node = NodeId::new(1);
    let store = h.undo_store_mut();
    store.begin_group("a");
    store.begin_group("ab");
    assert!(!store.end_group(node, "abc"), "nothing to replace");
    assert!(!store.has_pending());
    assert_eq!(
        store.peek_text(&[PeekStep::Undo(node)], "abc").as_deref(),
        Some("a")
    );
}

/// The walk takes a checkpoint's text when a stored change does not fit;
/// the peek never does.
#[test]
fn peek_text_no_fallback() {
    let text = "a".repeat(100);
    let mut h = attached(&text);
    for _ in 0..70 {
        h.feed("x");
    }
    let node = h.current_node().0;
    let live = h.text();
    h.undo_store_mut()
        .record(node, "longer before", "longer after!");
    let path = [PeekStep::Undo(node)];
    assert_eq!(h.undo_store().peek(&path, &live), Peek::Mismatch);
    assert_eq!(h.undo_store().peek_text(&path, &live), None);
    assert!(h.undo_store_mut().undo_step(node, &live).is_some());
}

/// A Godot undo while Godot types an Insert session belongs to the open
/// session: nothing is classified. Here it takes back all that was typed,
/// so `<Esc>` commits a node that changes nothing, which takes the label of
/// the version it shares. Godot's next undo lands; the empty change on the
/// way checks nothing, so the landing counts as unchecked.
#[test]
fn undo_after_a_session_godot_emptied_lands() {
    let mut h = Harness::godot_typing("abc def");
    h.attach_pull();
    h.type_keys("xifg");
    assert!(h.engine().undo_tree().has_pending_group());
    h.godot_undo();
    assert_eq!(h.text(), "bc def");
    assert_eq!(h.undo_counters(), UndoCounters::default());

    h.type_keys("<Esc>");
    let session = h.current_node().0;
    assert_eq!(h.journal().versions(), [0, 1]);
    assert_eq!(live_node(&h), Some(session));

    h.godot_undo();
    assert_eq!(h.text(), "abc def");
    let expected = UndoCounters {
        label_hit: 1,
        label_unchecked: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), expected);
}

// ── Cost ────────────────────────────────────────────────────────────────

/// Microseconds for one label write and for one classified landing whose
/// peek walks `nodes` stored changes, on a buffer of `lines` lines. The
/// best of several runs: the bound is on the work, not on the machine's
/// other load.
fn label_and_land_cost(lines: usize, nodes: usize) -> (u128, u128) {
    let text: String = (0..lines)
        .map(|n| format!("line of text number {n}\n"))
        .collect();
    let mut h = attached(&text);
    for _ in 0..nodes {
        h.feed("x");
    }
    let agreed = h.text();
    let (node, seq) = h.current_node();
    for _ in 0..nodes {
        undo_unpulled(&mut h);
    }
    let live = h.editor().get_text();
    let version = h.editor().get_version();
    let mut label = u128::MAX;
    let mut land = u128::MAX;
    for round in 0..20_u32 {
        let fresh = 1_000_000 + round;
        let start = std::time::Instant::now();
        h.journal_mut().write_text(fresh, node, seq, &agreed);
        label = label.min(start.elapsed().as_micros());
        h.journal_mut().truncate_above(fresh - 1);

        let start = std::time::Instant::now();
        let outcome = classify(
            h.journal(),
            h.engine().undo_tree(),
            h.undo_store(),
            &agreed,
            &live,
            version,
        );
        land = land.min(start.elapsed().as_micros());
        assert!(
            matches!(outcome, Outcome::Land { checked: true, .. }),
            "{outcome}"
        );
    }
    (label, land)
}

/// The budgets hold in an optimised build; a debug build only reports.
#[test]
fn label_and_peek_cost() {
    for lines in [1_000, 10_000] {
        let (label, land) = label_and_land_cost(lines, 1);
        let (_, long) = label_and_land_cost(lines, 64);
        eprintln!("{lines} lines: label {label} us, landing {land} us, 64-node landing {long} us");
        if lines == 10_000 && !cfg!(debug_assertions) {
            assert!(label + land <= 500, "label {label} us + landing {land} us");
            assert!(long <= 2_000, "64-node landing {long} us");
        }
    }
}
