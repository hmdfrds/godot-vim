//! Godot's undo of part of a Vim change: the node is cut in the part Godot
//! kept and the rest (`controller::undo_route` in `on`) on `MockHost`.

use vim_core::primitives::{MarkName, Mode, NodeId};

use super::mock_host::Harness;
use crate::bridge::port::TextEditorPort;
use crate::controller::undo_route::{
    classify, fail_cut_at, CutStep, GodotUndoMode, MissReason, Outcome, Split,
};
use crate::controller::view::Route;
use crate::state::undo_journal::{Relabel, UndoCounters};
use crate::state::undo_store::PeekStep;
use crate::testing::MockTextEdit;

/// An attached buffer where Godot's undo moves the tree.
fn routing(text: &str) -> Harness {
    let mut h = Harness::new(text);
    h.attach_pull();
    h.shell_state_mut().godot_undo_mut().session = Some(GodotUndoMode::On);
    h
}

fn cuts(n: u64) -> UndoCounters {
    UndoCounters {
        split_ok: n,
        ..UndoCounters::default()
    }
}

/// The text the undo store gives for `node`, walked from the first text.
fn tree_text(h: &Harness, first: &str, node: NodeId) -> String {
    let tree = h.engine().undo_tree();
    let mut path = Vec::new();
    let mut at = node;
    while let Some(parent) = tree.node_info(at).and_then(|n| n.parent()) {
        path.push(PeekStep::Redo(at));
        at = parent;
    }
    path.reverse();
    h.undo_store()
        .peek_text(&path, first)
        .expect("every change on the way is stored")
}

/// The tree, the engine and the text cache hold Godot's text, and Godot's
/// version names the current node.
#[track_caller]
fn agrees(h: &Harness, first: &str) {
    let (node, seq) = h.current_node();
    let text = h.text();
    assert_eq!(tree_text(h, first, node), text, "the tree's text");
    assert_eq!(h.agreed_text(), text, "the text cache");
    assert_eq!(h.engine().shadow_text(), Some(text.as_str()), "the engine");
    let label = h.live_label().map(|l| (l.node, l.seq));
    assert_eq!(label, Some((node, seq)), "the live label");
}

/// Every label names a node whose text is its version's text.
#[track_caller]
fn labels_hold(h: &Harness, first: &str, texts: &[(u32, &str)]) {
    let versions: Vec<u32> = texts.iter().map(|(version, _)| *version).collect();
    assert_eq!(h.journal().versions(), versions);
    for (version, text) in texts {
        let label = h.journal().label(*version).expect("a label");
        assert_eq!(tree_text(h, first, label.node), *text, "v{version}");
        assert!(label.same_text(text), "v{version}");
    }
}

/// Godot's `undo()` then its pull, which must not write Godot.
#[track_caller]
fn godot_undo(h: &mut Harness) {
    h.godot_edit(MockTextEdit::undo);
    let (text, version) = (h.text(), h.editor().get_version());
    h.pull_signal();
    assert_eq!((h.text(), h.editor().get_version()), (text, version));
}

#[track_caller]
fn godot_redo(h: &mut Harness) {
    h.godot_edit(MockTextEdit::redo);
    let (text, version) = (h.text(), h.editor().get_version());
    h.pull_signal();
    assert_eq!((h.text(), h.editor().get_version()), (text, version));
}

/// `0Rabc<Esc>` over `xyz`: one node, and Godot's versions 2, 4 and 6 for
/// `ayz`, `abz` and `abc`.
fn replaced() -> Harness {
    let mut h = routing("xyz");
    h.feed("0Rabc<Esc>");
    assert_eq!(h.journal().versions(), [0, 6]);
    h
}

fn live_split(h: &Harness) -> Split {
    match h.live_outcome() {
        Outcome::Split(split) => split,
        other => panic!("no split: {other}"),
    }
}

// ── The cut ─────────────────────────────────────────────────────────────

/// Three keys of one Replace session are three Godot steps. After two of
/// Godot's undos and one redo the tree is on `abz` with the rest of the
/// session as its redo, so `<C-r>` gives all of it back.
#[test]
fn split_redo_then_ctrl_r() {
    let mut h = replaced();
    h.godot_undo();
    assert_eq!(h.text(), "abz");
    h.godot_undo();
    assert_eq!(h.text(), "ayz");
    h.godot_redo();
    assert_eq!(h.text(), "abz");
    h.feed("<C-r>");
    assert_eq!(h.text(), "abc");
}

/// After every press of Godot's undo and redo through one Replace session
/// the tree holds Godot's text, and Godot is not written.
#[test]
fn split_keeps_text_and_tree_equal() {
    let mut h = replaced();
    for (text, counted) in [("abz", cuts(1)), ("ayz", cuts(2))] {
        godot_undo(&mut h);
        assert_eq!(h.text(), text);
        agrees(&h, "xyz");
        assert_eq!(h.undo_counters(), counted);
    }
    godot_undo(&mut h);
    assert_eq!(h.text(), "xyz");
    agrees(&h, "xyz");
    assert_eq!(h.current_node().0, NodeId::ROOT);
    for text in ["ayz", "abz", "abc"] {
        godot_redo(&mut h);
        assert_eq!(h.text(), text);
        agrees(&h, "xyz");
    }
    let counted = UndoCounters {
        split_ok: 3,
        label_hit: 3,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), counted);
}

/// `u` from the kept part goes before the whole change, and `<C-r>` twice
/// gives it back: the kept part, then the rest.
#[test]
fn u_finishes_the_change_and_ctrl_r_gives_it_back() {
    let mut h = replaced();
    godot_undo(&mut h);
    h.feed("u");
    assert_eq!(h.text(), "xyz");
    assert_eq!(h.current_node().0, NodeId::ROOT);
    h.feed("<C-r>");
    assert_eq!(h.text(), "abz");
    h.feed("<C-r>");
    assert_eq!(h.text(), "abc");
    h.feed("<C-r>");
    assert_eq!(h.text(), "abc", "nothing newer");
}

/// After two presses the kept part's first label is gone and the top label
/// names the new rest: every label's node holds its version's text.
#[test]
fn split_twice_labels() {
    let mut h = replaced();
    godot_undo(&mut h);
    labels_hold(&h, "xyz", &[(0, "xyz"), (4, "abz"), (6, "abc")]);
    godot_undo(&mut h);
    labels_hold(&h, "xyz", &[(0, "xyz"), (2, "ayz"), (6, "abc")]);
    let rest = h.journal().label(6).expect("a label").node;
    let parent = h
        .engine()
        .undo_tree()
        .node_info(rest)
        .and_then(|n| n.parent());
    assert_eq!(parent, Some(h.current_node().0), "the rest is the redo");
}

/// Godot's redo into the version whose label the second press dropped cuts
/// the rest the other way: the tree goes on to `abz`, with `abc` after it.
#[test]
fn split_partial_redo() {
    let mut h = replaced();
    godot_undo(&mut h);
    godot_undo(&mut h);
    let before = h.current_node().0;
    let jumps = h.jumplist_len();

    godot_redo(&mut h);
    assert_eq!(h.text(), "abz");
    agrees(&h, "xyz");
    assert_eq!(h.undo_counters(), cuts(3));
    labels_hold(&h, "xyz", &[(0, "xyz"), (2, "ayz"), (4, "abz"), (6, "abc")]);
    let tree = h.engine().undo_tree();
    assert_eq!(tree.current_info().parent(), Some(before));
    // The tree did not move before the cut, so there is no jump.
    assert_eq!(h.jumplist_len(), jumps);

    godot_redo(&mut h);
    assert_eq!(h.text(), "abc");
    agrees(&h, "xyz");
    assert_eq!(h.undo_counters().label_hit, 1);
}

/// The node that was cut stays beside the kept part: `:undolist` has it as
/// a leaf of one change, and the rest as a leaf of two.
#[test]
fn split_leaves_the_old_node_as_a_branch() {
    let mut h = replaced();
    let (old, _) = h.current_node();
    godot_undo(&mut h);
    let (kept, _) = h.current_node();
    let tree = h.engine().undo_tree();
    assert_eq!(
        tree.node_info(old).and_then(|n| n.parent()),
        Some(NodeId::ROOT)
    );
    assert_eq!(
        tree.node_info(kept).and_then(|n| n.parent()),
        Some(NodeId::ROOT)
    );
    assert_eq!(tree_text(&h, "xyz", old), "abc");

    h.feed(":undolist<CR>");
    assert_eq!(
        h.status().text(),
        Some("number  changes  time\n1        1  09:00:00\n3        2  09:00:00\n")
    );
}

/// A cut from the middle of a longer history, with the tree elsewhere: the
/// tree goes to the parent of the node first.
#[test]
fn split_from_another_node() {
    let mut h = routing("xyz\nsecond");
    h.feed("0Rabc<Esc>");
    h.feed("jx");
    h.feed("u");
    assert_eq!(h.text(), "abc\nsecond");
    // Godot's stack: the `u`, the `x`, then the session's last key.
    godot_undo(&mut h);
    godot_undo(&mut h);
    godot_undo(&mut h);
    assert_eq!(h.text(), "abz\nsecond");
    agrees(&h, "xyz\nsecond");
    assert_eq!(h.undo_counters().split_ok, 1);
}

/// A pending operator and count go with the cut, as with a landing, and the
/// cut records one jump, as a typed `u` does.
#[test]
fn split_drops_the_pending_operator() {
    let mut h = replaced();
    let jumps = h.jumplist_len();
    h.feed("2d");
    assert!(!h.engine().pending_command_display().is_empty());
    godot_undo(&mut h);
    assert_eq!(h.mode(), Mode::Normal);
    assert!(h.engine().pending_command_display().is_empty());
    assert_eq!(h.jumplist_len(), jumps + 1);
    h.feed("l");
    assert_eq!(h.text(), "abz", "the l is a motion of its own");
    agrees(&h, "xyz");
}

/// A session typed at three carets: the cut leaves one caret and one engine
/// cursor, as a landing does, and `u` takes all three lines back.
#[test]
fn multicursor_split_collapses() {
    const TEXT: &str = "abcd\nefgh\nijkl";
    let mut h = routing(TEXT);
    h.editor_mut().add_caret(1, 0);
    h.editor_mut().add_caret(2, 0);
    h.feed("Rxy<Esc>");
    assert_eq!(h.text(), "xycd\nxygh\nxykl");
    assert!(h.engine().state().multi_cursor().is_active());

    godot_undo(&mut h);
    assert_eq!(h.text(), "xbcd\nxfgh\nxjkl");
    agrees(&h, TEXT);
    assert_eq!(h.undo_counters(), cuts(1));
    assert!(!h.engine().state().multi_cursor().is_active());
    assert_eq!(h.editor().get_caret_count(), 1);
    h.feed("u");
    assert_eq!(h.text(), TEXT);
    h.feed("<C-r><C-r>");
    assert_eq!(h.text(), "xycd\nxygh\nxykl");
}

/// In shadow the same press is counted and recorded as a new node.
#[test]
fn shadow_mode_cuts_nothing() {
    let mut h = replaced();
    h.shell_state_mut().godot_undo_mut().session = Some(GodotUndoMode::Shadow);
    let (old, _) = h.current_node();
    godot_undo(&mut h);
    assert_eq!(h.undo_counters(), cuts(1));
    let tree = h.engine().undo_tree();
    assert_eq!(tree.current_info().parent(), Some(old));
}

/// A macro being recorded gets nothing from a cut, as it gets nothing from
/// the new node of a press that is not cut.
#[test]
fn split_while_recording_adds_no_keys() {
    let recorded = |mode| {
        let mut h = replaced();
        h.shell_state_mut().godot_undo_mut().session = Some(mode);
        h.feed("qa");
        godot_undo(&mut h);
        h.feed("lq");
        h.register('a')
    };
    assert_eq!(recorded(GodotUndoMode::On), Some("l".to_owned()));
    assert_eq!(recorded(GodotUndoMode::Shadow), Some("l".to_owned()));
}

/// After a block `c`, Godot's undo takes back only what `<Esc>` put on the
/// other lines: the node is cut there.
#[test]
fn block_change_partial_undo_splits() {
    const TEXT: &str = "one\ntwo\nthree four\n";
    let mut h = routing(TEXT);
    h.feed("j0<C-v>jcXY<Esc>");
    assert_eq!(h.text(), "one\nXYwo\nXYhree four\n");
    godot_undo(&mut h);
    assert_eq!(h.text(), "one\nXYwo\nhree four\n");
    agrees(&h, TEXT);
    assert_eq!(h.undo_counters(), cuts(1));
    h.feed("u");
    assert_eq!(h.text(), TEXT);
    h.feed("<C-r><C-r>");
    assert_eq!(h.text(), "one\nXYwo\nXYhree four\n");
}

/// A click in Replace does not end the node, so Godot's undo of what was
/// typed after it stops inside the node and cuts it.
#[test]
fn click_in_replace_then_godot_undo_splits() {
    let mut h = routing("xyz");
    h.feed("Rfoo");
    h.place_caret(0, 1);
    h.caret_step(Route::Caret);
    h.feed("b<Esc>");
    assert_eq!(h.text(), "fbo");
    godot_undo(&mut h);
    assert_eq!(h.text(), "foo");
    agrees(&h, "xyz");
    assert_eq!(h.undo_counters(), cuts(1));
    h.feed("u");
    assert_eq!(h.text(), "xyz");
    h.feed("<C-r><C-r>");
    assert_eq!(h.text(), "fbo");
}

/// Godot keeps 1024 operations, so a chain can lose its head and its undo
/// end inside it. That is a cut like any other.
#[test]
fn cap_cut_chain_split_is_consistent() {
    let mut h = routing("xyz");
    h.feed("Ra<Esc>");
    h.godot_edit_notified(|m| {
        for _ in 0..1023 {
            m.insert_text("-", 0, 3);
        }
    });
    for _ in 0..1024 {
        h.godot_edit(MockTextEdit::undo);
    }
    assert!(!h.editor().has_undo());
    h.pull_signal();
    assert_eq!(h.text(), "yz");
    agrees(&h, "xyz");
    assert_eq!(h.undo_counters(), cuts(1));
    h.feed("u");
    assert_eq!(h.text(), "xyz");
}

// ── The saved text ──────────────────────────────────────────────────────

/// The rest of a saved node holds the saved text, and so does the rest
/// that takes its label: coming back to either reads saved.
#[test]
fn saved_point_split_adds_rest() {
    let mut h = replaced();
    h.godot_save();
    h.pull_signal();
    let saved = h.current_node().1;
    assert_eq!(h.saved_seqs(), [saved]);

    godot_undo(&mut h);
    assert!(h.modified());
    godot_redo(&mut h);
    assert!(!h.modified());
    let first_rest = h.current_node().1;
    assert_eq!(h.saved_seqs(), [saved, first_rest]);

    godot_undo(&mut h);
    godot_undo(&mut h);
    assert_eq!(h.text(), "ayz");
    assert!(h.modified());
    godot_redo(&mut h);
    godot_redo(&mut h);
    assert_eq!(h.text(), "abc");
    assert!(!h.modified());
    let last_rest = h.current_node().1;
    assert!(h.saved_seqs().contains(&last_rest));
    assert_ne!(last_rest, first_rest);

    // At a version Godot does not read as saved, the node decides.
    h.feed("x");
    assert!(h.modified());
    h.feed("u");
    assert_eq!(h.text(), "abc");
    assert!(!h.modified());
}

/// A kept part that was saved does not make the rest of its next cut
/// saved: that rest holds another text.
#[test]
fn rest_of_a_saved_kept_part_is_not_saved() {
    let mut h = replaced();
    godot_undo(&mut h);
    h.godot_save();
    h.pull_signal();
    let kept = h.current_node().1;
    assert_eq!(h.saved_seqs(), [kept]);
    godot_undo(&mut h);
    assert_eq!(h.saved_seqs(), [kept]);
}

/// A kept part with the text of the last write, which another node holds:
/// it reads saved, now and when `u` comes back to it. A part with another
/// text does not.
#[test]
fn kept_part_with_the_saved_text_reads_saved() {
    let mut h = routing("xyz");
    h.feed("0ra");
    h.feed("lrb");
    assert_eq!(h.text(), "abz");
    h.godot_save();
    h.pull_signal();
    h.feed("uu");
    h.feed("0Rabc<Esc>");
    assert!(h.modified());
    let writes = h.resource_writes().len();

    godot_undo(&mut h);
    assert_eq!(h.text(), "abz");
    assert_eq!(h.undo_counters().split_ok, 1);
    assert!(!h.modified());
    assert!(h.saved_seqs().contains(&h.current_node().1));
    assert_eq!(h.resource_writes().len(), writes + 1);

    godot_undo(&mut h);
    assert_eq!(h.text(), "ayz");
    assert_eq!(h.undo_counters().split_ok, 2);
    assert!(h.modified());
    assert!(!h.saved_seqs().contains(&h.current_node().1));

    godot_redo(&mut h);
    h.feed("x");
    assert!(h.modified());
    h.feed("u");
    assert_eq!(h.text(), "abz");
    assert!(!h.modified());
}

/// Godot's save in the middle of a Replace session, then its undo back to
/// the saved text: the kept part there reads saved, also after a change
/// and `u`.
#[test]
fn save_inside_a_session_marks_the_kept_part() {
    let mut h = routing("xyz");
    h.feed("0Ra");
    h.godot_save();
    h.pull_signal();
    h.feed("bc<Esc>");
    godot_undo(&mut h);
    assert_eq!(h.text(), "abz");
    assert!(h.modified());
    assert!(!h.saved_seqs().contains(&h.current_node().1));
    godot_undo(&mut h);
    assert_eq!(h.text(), "ayz");
    assert_eq!(h.undo_counters().split_ok, 2);
    assert!(!h.modified());
    assert!(h.saved_seqs().contains(&h.current_node().1));

    h.feed("x");
    assert!(h.modified());
    h.feed("u");
    assert_eq!(h.text(), "ayz");
    assert!(!h.modified());
    agrees(&h, "xyz");
}

// ── A part that would change nothing ────────────────────────────────────

/// Godot's undo all the way down and its redo all the way up again, with
/// the tree, the text and every label checked after each press. Returns the
/// texts on the way down.
fn down_and_up(h: &mut Harness, first: &str) -> Vec<String> {
    let mut texts = std::collections::BTreeMap::new();
    #[track_caller]
    fn check(h: &Harness, first: &str, texts: &mut std::collections::BTreeMap<u32, String>) {
        agrees(h, first);
        texts.insert(h.editor().get_version(), h.text());
        for version in h.journal().versions() {
            let label = h.journal().label(version).expect("a label");
            if let Some(text) = texts.get(&version) {
                assert_eq!(&tree_text(h, first, label.node), text, "v{version}");
            }
        }
    }
    check(h, first, &mut texts);
    let mut down = Vec::new();
    while h.editor().has_undo() {
        godot_undo(h);
        check(h, first, &mut texts);
        down.push(h.text());
    }
    while h.editor().has_redo() {
        godot_redo(h);
        check(h, first, &mut texts);
    }
    down
}

fn nodes(h: &Harness) -> usize {
    h.engine().undo_tree().snapshot().nodes.len()
}

/// `<BS>` in Replace gives the old letters back, so a session can pass the
/// same text twice. Godot's undo onto the text the rest above a kept part
/// holds cuts nothing: the tree lands on that rest, and the version names it.
#[test]
fn text_of_the_rest_lands_on_it() {
    let mut h = routing("xyz");
    h.feed("0Rab<BS><BS>cd<Esc>");
    assert_eq!(h.text(), "cdz");
    for text in ["cyz", "xyz", "ayz", "abz"] {
        godot_undo(&mut h);
        assert_eq!(h.text(), text);
    }
    // The start of the session has no node: the `ayz` before it is new.
    let counted = UndoCounters {
        split_ok: 2,
        label_hit: 1,
        split_miss: 1,
        route_miss: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), counted);
    let rest = h.journal().label(6).expect("a label");
    let made = nodes(&h);

    godot_undo(&mut h);
    assert_eq!(h.text(), "ayz");
    assert_eq!(h.current_node(), (rest.node, rest.seq));
    assert_eq!(nodes(&h), made, "no new node");
    let counted = UndoCounters {
        label_hit: 2,
        ..counted
    };
    assert_eq!(h.undo_counters(), counted);
    agrees(&h, "xyz");

    godot_redo(&mut h);
    assert_eq!(h.text(), "abz");
    godot_redo(&mut h);
    assert_eq!(h.text(), "ayz");
    assert_eq!(h.current_node(), (rest.node, rest.seq));
    assert_eq!(nodes(&h), made);
}

/// The same sessions, and one that ends on a text it had before, walked all
/// the way down and up: the tree holds Godot's text after every press, and
/// `u` and `<C-r>` go on from where Godot's redo ended.
#[test]
fn sessions_that_pass_a_text_twice_stay_equal() {
    let cases = [
        (
            "0Rab<BS><BS>cd<Esc>",
            vec!["cyz", "xyz", "ayz", "abz", "ayz", "xyz"],
        ),
        ("0Ra<BS>bc<Esc>", vec!["byz", "xyz", "ayz", "xyz"]),
        ("0Rabc<BS><Esc>", vec!["abc", "abz", "ayz", "xyz"]),
        ("0Rab<BS>b<Esc>", vec!["ayz", "abz", "ayz", "xyz"]),
    ];
    for (keys, texts) in cases {
        let mut h = routing("xyz");
        h.feed(keys);
        let end = h.text();
        assert_eq!(down_and_up(&mut h, "xyz"), texts, "{keys}");
        assert_eq!(h.text(), end, "{keys}");
        h.feed("u");
        assert_eq!(h.text(), texts[0], "{keys}");
        h.feed("<C-r>");
        assert_eq!(h.text(), end, "{keys}");
        agrees(&h, "xyz");
    }
}

/// Godot's undo onto the text of the parent, at a version with no label of
/// its own: the tree lands on the parent, so `u` finds nothing older.
#[test]
fn text_of_the_parent_lands_on_it() {
    let mut h = routing("xyz");
    h.feed("0Ra<BS>bc<Esc>");
    assert_eq!(h.journal().versions(), [0, 4, 8]);
    h.journal_mut().drop_label(4);
    godot_undo(&mut h);
    assert_eq!(h.text(), "byz");
    let made = nodes(&h);

    godot_undo(&mut h);
    assert_eq!(h.text(), "xyz");
    assert_eq!(h.current_node().0, NodeId::ROOT);
    assert_eq!(nodes(&h), made, "no new node");
    let counted = UndoCounters {
        split_ok: 1,
        label_hit: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), counted);
    agrees(&h, "xyz");
    h.feed("u");
    assert_eq!(h.text(), "xyz");
    h.feed("<C-r>");
    assert_eq!(h.text(), "byz");
}

/// Two of Godot's undos before one pull, onto a text the session had
/// before and ends on: nothing is cut, and the version names the node.
#[test]
fn text_of_the_node_lands_on_it() {
    let mut h = routing("xyz");
    h.feed("0Rab<BS>b<Esc>");
    assert_eq!(h.text(), "abz");
    let node = h.current_node();
    let made = nodes(&h);
    h.godot_edit(MockTextEdit::undo);
    h.godot_edit(MockTextEdit::undo);
    assert_eq!(h.text(), "abz");
    h.pull_signal();
    assert_eq!(h.current_node(), node);
    assert_eq!(nodes(&h), made);
    let counted = UndoCounters {
        label_hit: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), counted);
    agrees(&h, "xyz");
}

/// The text of a node whose change goes on is no place to land, by its text
/// as little as by its label.
#[test]
fn text_of_a_node_inside_a_change_is_a_miss() {
    const TEXT: &str = "a\nb\nc";
    let mut h = routing(TEXT);
    h.feed("x");
    h.feed(":m+1<CR>");
    let tree = h.engine().undo_tree();
    let joined = tree.current_info();
    let inside = tree
        .node_info(joined.parent().expect("a parent"))
        .expect("a node");
    assert!(joined.joined() && inside.goes_on());
    let top = h.editor().get_version();
    assert_eq!(h.live_label().map(|l| l.node), Some(joined.id()));
    let (inside, seq) = (inside.id(), inside.sequence());
    let before = tree_text(&h, TEXT, inside);
    h.journal_mut().write_text(top - 2, inside, seq, &before);
    let outcome = classify(
        h.journal(),
        h.engine().undo_tree(),
        h.undo_store(),
        &h.text(),
        &before,
        top - 1,
    );
    assert_eq!(outcome, Outcome::Miss(MissReason::InsideChange));
}

/// A landing by its text on a node that holds the last write, at a version
/// Godot does not read as saved: the tab reads saved again.
#[test]
fn text_of_a_saved_rest_reads_saved() {
    let mut h = routing("xyz");
    h.feed("0Rab<BS><BS>cd<Esc>");
    for _ in 0..3 {
        godot_undo(&mut h);
    }
    assert_eq!(h.text(), "ayz");
    h.godot_save();
    h.pull_signal();
    godot_undo(&mut h);
    assert_eq!(h.text(), "abz");
    assert!(h.modified());
    let names = h.name_changes();

    h.godot_edit(MockTextEdit::undo);
    h.pull_signal();
    assert_eq!(h.text(), "ayz");
    assert!(!h.modified(), "the rest holds the saved text");
    assert_eq!(h.name_changes(), names + 1);
    assert!(h.saved_seqs().contains(&h.current_node().1));

    h.godot_edit(MockTextEdit::undo);
    h.pull_signal();
    assert_eq!(h.text(), "xyz");
    assert!(h.modified());
}

// ── What is not cut ─────────────────────────────────────────────────────

/// While the tree and the text may disagree nothing is cut: the press is
/// counted and recorded as a new node.
#[test]
fn split_while_unsure_is_a_miss() {
    let mut h = replaced();
    let (old, _) = h.current_node();
    h.journal_mut().mark_unsure();
    godot_undo(&mut h);
    assert_eq!(h.text(), "abz");
    let counted = UndoCounters {
        split_miss: 1,
        route_miss: 1,
        // Counted where the tree was marked.
        label_unchecked: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), counted);
    let tree = h.engine().undo_tree();
    assert_eq!(tree.current_info().parent(), Some(old));
    assert_eq!(h.agreed_text(), "abz");
}

/// What a failed cut must leave alone.
#[derive(Debug, PartialEq)]
struct Kept {
    tree: String,
    store: String,
    labels: Vec<(u32, NodeId, u64)>,
    agreed: String,
    shadow: Option<String>,
    unsure: bool,
}

fn kept(h: &Harness) -> Kept {
    let journal = h.journal();
    let label = |version: u32| {
        let label = journal.label(version).expect("a label");
        (version, label.node, label.seq)
    };
    Kept {
        tree: format!("{:?}", h.engine().undo_tree().snapshot()),
        store: format!("{:?}", h.undo_store()),
        labels: journal.versions().into_iter().map(label).collect(),
        agreed: h.agreed_text(),
        shadow: h.engine().shadow_text().map(str::to_owned),
        unsure: journal.is_unsure(),
    }
}

/// A cut that fails at `step`, called on its own, then the whole press.
fn failing(step: CutStep) -> (Harness, Kept, Kept) {
    let mut h = replaced();
    h.godot_edit(MockTextEdit::undo);
    let split = live_split(&h);
    let before = kept(&h);
    fail_cut_at(Some(step));
    let done = h.cut(&split);
    assert!(!done, "{step:?}");
    let after = kept(&h);
    assert_eq!(h.editor().get_text(), "abz", "Godot is not written");
    (h, before, after)
}

/// The rest of a press whose cut failed: counted as a miss and recorded as
/// a new node under the node that was to be cut.
#[track_caller]
fn falls_back(mut h: Harness, old: NodeId) {
    h.pull_signal();
    fail_cut_at(None);
    assert_eq!(h.text(), "abz");
    let counted = UndoCounters {
        split_miss: 1,
        route_miss: 1,
        ..UndoCounters::default()
    };
    assert_eq!(h.undo_counters(), counted);
    let tree = h.engine().undo_tree();
    assert_eq!(tree.current_info().parent(), Some(old));
    agrees(&h, "xyz");
    h.feed("u");
    assert_eq!(h.text(), "abc");
    h.feed("u");
    assert_eq!(h.text(), "xyz");
}

/// The edit for the kept part gives no node: the tree, the store, the
/// labels and both text copies are as before, and the press is a miss.
#[test]
fn split_failure_changes_nothing() {
    let (h, before, after) = failing(CutStep::Kept);
    assert_eq!(after, before);
    falls_back(h, NodeId::new(1));
}

/// The tree does not reach the parent: the same.
#[test]
fn split_failure_at_the_move_changes_nothing() {
    let (h, before, after) = failing(CutStep::Move);
    assert_eq!(after, before);
    falls_back(h, NodeId::new(1));
}

/// The edit for the rest gives no node: the kept part stays as a leaf with
/// its change stored, and the tree is back on the node with the old labels.
#[test]
fn split_failure_at_the_rest_goes_back() {
    let (h, before, after) = failing(CutStep::Rest);
    assert_eq!(h.current_node().0, NodeId::new(1));
    assert_eq!(after.labels, before.labels);
    assert_eq!(
        (&after.agreed, &after.shadow),
        (&before.agreed, &before.shadow)
    );
    assert!(!after.unsure);
    let tree = h.engine().undo_tree();
    let leaf = tree.node_info(NodeId::new(2)).expect("the kept part");
    assert_eq!(leaf.parent(), Some(NodeId::ROOT));
    assert_eq!(tree_text(&h, "xyz", NodeId::new(2)), "abz");
    falls_back(h, NodeId::new(1));
}

/// The tree does not come back to the kept part: both parts stay as a
/// branch with their changes stored, and the tree is back on the node.
#[test]
fn split_failure_at_the_return_goes_back() {
    let (h, before, after) = failing(CutStep::Return);
    assert_eq!(h.current_node().0, NodeId::new(1));
    assert_eq!(after.labels, before.labels);
    assert_eq!(
        (&after.agreed, &after.shadow),
        (&before.agreed, &before.shadow)
    );
    assert!(!after.unsure);
    assert_eq!(tree_text(&h, "xyz", NodeId::new(3)), "abc");
    falls_back(h, NodeId::new(1));
}

/// A tree that cannot go back after a failed cut is marked: no label is
/// written for it until a change checks out against the text.
#[test]
fn split_failure_that_cannot_go_back_is_unsure() {
    let (mut h, before, after) = failing(CutStep::Back);
    assert!(after.unsure);
    assert_eq!(after.labels, before.labels);
    assert_eq!(after.agreed, before.agreed);
    h.pull_signal();
    fail_cut_at(None);
    assert_eq!(h.text(), "abz");
    assert_eq!(h.agreed_text(), "abz");
}

/// A split the tree no longer fits is refused before anything moves.
#[test]
fn a_split_that_does_not_fit_is_refused() {
    let refused = |h: &mut Harness, split: &Split, why: &str| {
        let before = kept(h);
        assert!(!h.cut(split), "{why}");
        assert_eq!(kept(h), before, "{why}");
    };
    let mut h = replaced();
    h.godot_edit(MockTextEdit::undo);
    let good = live_split(&h);

    let gone = Split {
        node: NodeId::new(9),
        ..good.clone()
    };
    refused(&mut h, &gone, "no such node");
    let other = Split {
        parent: NodeId::new(1),
        ..good.clone()
    };
    refused(&mut h, &other, "not its parent");
    let nothing_kept = Split {
        parent_text: "abz".to_owned(),
        ..good.clone()
    };
    refused(&mut h, &nothing_kept, "the kept part is empty");
    let no_rest = Split {
        end_text: "abz".to_owned(),
        ..good.clone()
    };
    refused(&mut h, &no_rest, "the rest is empty");
}

/// With a group open the two edits would join it.
#[test]
fn a_split_with_a_group_open_is_refused() {
    let mut h = replaced();
    h.godot_edit(MockTextEdit::undo);
    let good = live_split(&h);
    h.feed("i");
    assert!(h.engine().undo_tree().has_pending_group());
    let before = kept(&h);
    assert!(!h.cut(&good));
    assert_eq!(kept(&h), before);
}

/// A node of a change of several nodes, and a node under one, are not cut:
/// no Vim command stops between them.
#[test]
fn a_split_inside_a_change_is_refused() {
    let mut h = routing("a\nb\nc");
    h.feed("x");
    h.feed(":m+1<CR>");
    let tree = h.engine().undo_tree();
    let joined = tree.current_info();
    let inside = tree
        .node_info(joined.parent().expect("a parent"))
        .expect("a node");
    assert!(joined.joined() && inside.goes_on());
    let (joined, inside) = (joined.id(), inside.id());
    let first = inside_parent(&h, inside);
    let relabel = Relabel {
        kept: 99,
        rest: 98,
        dropped: None,
    };
    let split = |parent, node, parent_text: &str, end_text: &str| Split {
        parent,
        node,
        parent_text: parent_text.to_owned(),
        end_text: end_text.to_owned(),
        relabel,
    };
    let live = h.text();
    let before = kept(&h);
    let under = split(inside, joined, "\nb\nc\nmore", "\nb\nc\nmore still");
    assert!(!h.cut(&under), "a joined node, under one that goes on");
    assert_eq!(kept(&h), before);
    let over = split(first, inside, "a\nb\nc\nmore", &format!("{live}!"));
    assert!(!h.cut(&over), "a node whose change goes on");
    assert_eq!(kept(&h), before);
}

fn inside_parent(h: &Harness, node: NodeId) -> NodeId {
    let tree = h.engine().undo_tree();
    tree.node_info(node)
        .and_then(|n| n.parent())
        .expect("a parent")
}

// ── What the undo of the two parts restores ─────────────────────────────

const LINES: &str = "one\ntwo\nthree four\nfive\n";

/// `keys` after a mark `a` on line 4 and a linewise Visual area on line 2,
/// undone as one change with `u`, and as two parts: Godot's undo, which
/// cuts the node, then `u` `u`.
fn whole_and_parts(keys: &str) -> (Harness, Harness) {
    let made = || {
        let mut h = routing(LINES);
        h.feed("4GmaggjlviwV<Esc>2G0l");
        h.feed(keys);
        h
    };
    let mut whole = made();
    whole.feed("u");
    let mut parts = made();
    godot_undo(&mut parts);
    assert_eq!(parts.undo_counters(), cuts(1), "{keys}");
    parts.feed("uu");
    (whole, parts)
}

fn mark(h: &Harness, name: char) -> Option<usize> {
    let name = MarkName::new(name)?;
    let marks = h.engine().state().marks();
    marks.get(name).map(|m| m.offset().get())
}

const KEYS: [&str; 4] = ["oabc<Esc>", "0Rabc<Esc>", "ciwxy<Esc>", "0<C-v>jcXY<Esc>"];

/// The text: both give the text before the change.
#[test]
fn split_marks_text() {
    for keys in KEYS {
        let (whole, parts) = whole_and_parts(keys);
        assert_eq!(parts.text(), LINES, "{keys}");
        assert_eq!(whole.text(), LINES, "{keys}");
        assert_eq!(parts.current_node(), whole.current_node(), "{keys}");
    }
}

/// The cursor: the kept part has the cursor rule of the node it stands for
/// (vim-core `state/undo_tree.rs` `undo_rule_of`, read by `undo`), so after
/// `o` both end where `o` was pressed, (1, 1), not on the first edit.
#[test]
fn split_marks_cursor() {
    for keys in KEYS {
        let (whole, parts) = whole_and_parts(keys);
        assert_eq!(parts.caret(), whole.caret(), "{keys}");
        assert_eq!(parts.engine_cursor(), whole.engine_cursor(), "{keys}");
        assert_eq!(parts.mode(), whole.mode(), "{keys}");
    }
    let (whole, parts) = whole_and_parts("oabc<Esc>");
    assert_eq!((whole.caret(), parts.caret()), ((1, 1), (1, 1)));
}

/// The change marks `'[`, `']` and `'.` (vim-core `state/undo_tree.rs`
/// `undo` gives the changed lines, `execution/effect_processor.rs` sets
/// `'.` from them). Each part has its own lines, so after an undone `o`
/// `'.` is on the line the kept part changed (8) where the undo of the
/// whole change has the line above (4). A known limit; the other changes
/// here give the same marks.
#[test]
fn split_marks_change_marks() {
    let change_marks = |h: &Harness| ['[', ']', '.'].map(|name| mark(h, name));
    let (whole, parts) = whole_and_parts("oabc<Esc>");
    assert_eq!(change_marks(&whole), [Some(8), Some(8), Some(4)]);
    assert_eq!(change_marks(&parts), [Some(8), Some(8), Some(8)]);
    for keys in &KEYS[1..] {
        let (whole, parts) = whole_and_parts(keys);
        assert_eq!(change_marks(&parts), change_marks(&whole), "{keys}");
    }
}

/// A local mark set before the change (vim-core `state/undo_tree.rs`
/// `undo`: the node's marks are swapped with the live ones; every host edit
/// keeps them): `` `a `` goes to the same place.
#[test]
fn split_marks_local_mark() {
    for keys in KEYS {
        let (mut whole, mut parts) = whole_and_parts(keys);
        assert_eq!(mark(&parts, 'a'), Some(19), "{keys}");
        assert_eq!(mark(&whole, 'a'), Some(19), "{keys}");
        whole.feed("`a");
        parts.feed("`a");
        assert_eq!(parts.caret(), (3, 0), "{keys}");
        assert_eq!(whole.caret(), (3, 0), "{keys}");
    }
}

/// The last Visual area (vim-core `state/undo_tree.rs` `undo`: the node's
/// area is swapped with the live one): `gv` selects the same.
#[test]
fn split_marks_last_visual() {
    for keys in KEYS {
        let (mut whole, mut parts) = whole_and_parts(keys);
        let area = |h: &Harness| {
            let state = h.engine().state();
            (state.last_visual(), mark(h, '<'), mark(h, '>'))
        };
        assert_eq!(area(&parts), area(&whole), "{keys}");
        whole.feed("gv");
        parts.feed("gv");
        assert_eq!(parts.mode(), whole.mode(), "{keys}");
        assert!(parts.mode().is_visual_or_select(), "{keys}");
        assert_eq!(parts.selection(), whole.selection(), "{keys}");
    }
}
