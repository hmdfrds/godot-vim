//! Random keys, Godot undos, saves and edits on `MockHost`, with the undo
//! tree, the labels and the saved state checked after every step.
//!
//! The checks do not ask the code they test. A version's text is what Godot
//! showed at that version. A node's text is its stored changes applied one
//! after the other from the first text (`ChangeSet::apply`). Which versions
//! must have a label, and for which node, is kept here from the rules of
//! `state::undo_journal`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use proptest::prelude::*;
use proptest::sample::select;
use proptest::test_runner::{Config, RngSeed, TestError, TestRunner};
use vim_core::execution::{MultiCursorContext, VimEngine};
use vim_core::primitives::NodeId;
use vim_core::state::MultiCursorCommand;

use super::mock_host::Harness;
use crate::bridge::port::TextEditorPort;
use crate::controller::undo_route::{GodotUndoMode, MissReason, Outcome};
use crate::controller::view::Route;
use crate::state::sync::text_hash;
use crate::state::undo_journal::UndoCounters;
use crate::state::undo_store::PEEK_LIMIT;
use crate::testing::{GodotTypes, MockTextEdit};

/// `Q` joins an `x` to the change before it, `,a` leaves a prefix waiting,
/// `;;` has an undo break in the middle of one pass.
const CONFIG: &str = "nnoremap Q :undojoin<CR>x\nnnoremap ,a x\ninoremap ;; ;<C-g>u,";

const TEXTS: &[&str] = &[
    "xyz",
    "abc abd\nxyz\nabc\n",
    "one two\n\tthree four\n\nfive\nsix",
    "h\u{e9} \u{65e5}\u{672c} x\nab\n",
    "",
];

const EDITS: &[&str] = &[
    "x",
    "dw",
    "p",
    "P",
    "dd",
    ">>",
    "J",
    "~",
    "ra",
    "r\u{e9}",
    ".",
    "yyp",
    "3x",
    "0<C-v>jcXY<Esc>",
    "<C-v>jlrb",
    "<C-v>jAq<Esc>",
    ":m+1<CR>",
    ":s/[a-c]/x/g<CR>",
    ":g/a/s//b/<CR>",
    ":normal! xP<CR>",
    "xQ",
    "guu",
    "guiw",
    "oab<Esc>",
];

const MOTIONS: &[&str] = &["0", "$", "w", "b", "j", "k", "G", "gg", "l", "h"];

/// The keys of one session typed one by one. Few letters, so that a session
/// comes back to a text it had.
const TYPED: &[&str] = &["a", "b", "x", "y", "<BS>", "\u{e9}"];

/// What one step of a case does. Its `Debug` text is enough to write the case
/// down as a test.
#[derive(Debug, Clone)]
enum Step {
    /// One Normal mode command.
    Keys(&'static str),
    /// `R`, typed by the engine.
    Replace(Vec<Typed>),
    /// Insert, opened with these keys and typed by Godot.
    Insert(&'static str, Vec<Typed>),
    /// The command at a caret on every line, then Godot's undos while the
    /// carets are there.
    Carets(&'static str, u8),
    UndoTo(u8),
    /// Godot's undo or redo.
    Godot(Press),
    /// Godot's undos or redos one after the other, each with its signal.
    Walk {
        redo: bool,
        times: u8,
    },
    /// Godot's undo while these keys wait for more, then the next keys.
    Waiting(&'static str, Press, &'static str),
    /// Insert, `<C-o>`, then Godot's undo and the rest of the session.
    OneShot(Press),
    Save {
        pulled: bool,
    },
    /// `:w`.
    Write,
    /// An edit Godot makes: `ops` steps of its own history before one pull.
    GodotEdit {
        ops: u8,
        at: u8,
        pulled: bool,
    },
    /// An edit and Godot's undos in one frame.
    SameFrame {
        undos: u8,
        edit_first: bool,
        undo_last: bool,
    },
    /// Record this, then run it where it fails.
    Macro(&'static str, u8),
    OtherBuffer(Away),
}

#[derive(Debug, Clone, Copy)]
struct Press {
    redo: bool,
    /// Presses before one pull.
    times: u8,
    /// The key whose entry pulls, or the signal alone.
    key: Option<&'static str>,
}

#[derive(Debug, Clone, Copy)]
enum Typed {
    Key(&'static str),
    Click(u8, u8),
    Save,
    Godot { redo: bool },
}

#[derive(Debug, Clone, Copy)]
enum Away {
    Nothing,
    Undo,
    Edit,
    Save,
    UndoAndSave,
}

#[derive(Debug, Clone)]
struct Case {
    on: bool,
    /// Four texts in ten are the short one: more texts come back.
    text: &'static str,
    /// A journal of 8 labels.
    small_journal: bool,
    undolevels: Option<u8>,
    /// Godot has history from before godot-vim saw the text.
    edited_before: bool,
    steps: Vec<Step>,
}

fn press() -> impl Strategy<Value = Press> {
    (
        any::<bool>(),
        prop_oneof![4 => Just(1u8), 3 => Just(2), 1 => 3u8..6],
        prop_oneof![
            4 => Just(None),
            2 => Just(Some("l")),
            1 => select(&["x", "u", "<C-r>", "g-", "Rb<Esc>"][..]).prop_map(Some),
        ],
    )
        .prop_map(|(redo, times, key)| Press { redo, times, key })
}

fn typed() -> impl Strategy<Value = Typed> {
    prop_oneof![
        16 => select(TYPED).prop_map(Typed::Key),
        2 => select(&["<Left>", "<Right>", "<CR>", ";;"][..]).prop_map(Typed::Key),
        1 => (0u8..4, 0u8..6).prop_map(|(line, col)| Typed::Click(line, col)),
        1 => Just(Typed::Save),
        1 => any::<bool>().prop_map(|redo| Typed::Godot { redo }),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    let session = || prop::collection::vec(typed(), 1..8);
    prop_oneof![
        8 => select(EDITS).prop_map(Step::Keys),
        5 => select(MOTIONS).prop_map(Step::Keys),
        10 => session().prop_map(Step::Replace),
        6 => (select(&["i", "a", "A", "o", "I", "cw"][..]), session())
            .prop_map(|(open, keys)| Step::Insert(open, keys)),
        2 => (select(&["x", "Rab<Esc>", "Rxy<BS><Esc>"][..]), 0u8..5)
            .prop_map(|(keys, undos)| Step::Carets(keys, undos)),
        5 => select(&["u", "<C-r>", "2u", "3u", "2<C-r>", "g-", "g+",
                      ":earlier 1f<CR>", ":later 1f<CR>"][..]).prop_map(Step::Keys),
        2 => any::<u8>().prop_map(Step::UndoTo),
        12 => press().prop_map(Step::Godot),
        12 => (prop::bool::weighted(0.4), 1u8..7).prop_map(|(redo, times)| Step::Walk { redo, times }),
        3 => (
            select(&["d", "2d", "\"a", "3", ",", ":", "vl", "Vj", "<C-v>jl", "qa"][..]),
            press(),
            select(&["l", "<Esc>", "w"][..]),
        ).prop_map(|(keys, press, after)| Step::Waiting(keys, press, after)),
        1 => press().prop_map(Step::OneShot),
        3 => any::<bool>().prop_map(|pulled| Step::Save { pulled }),
        2 => Just(Step::Write),
        3 => (1u8..4, any::<u8>(), any::<bool>())
            .prop_map(|(ops, at, pulled)| Step::GodotEdit { ops, at, pulled }),
        2 => (0u8..3, any::<bool>(), any::<bool>())
            .prop_map(|(undos, edit_first, undo_last)| Step::SameFrame {
                undos,
                edit_first,
                undo_last,
            }),
        1 => (
            select(&["ibar<Esc>jx", "Rab<Esc>fZx", "ifoo<C-o>fZbar<Esc>x", "xjRb<Esc>j"][..]),
            1u8..4,
        ).prop_map(|(keys, count)| Step::Macro(keys, count)),
        1 => select(&[Away::Nothing, Away::Undo, Away::Edit, Away::Save, Away::UndoAndSave][..])
            .prop_map(Step::OtherBuffer),
    ]
}

fn case() -> impl Strategy<Value = Case> {
    (
        prop::bool::weighted(0.75),
        prop_oneof![2 => Just(TEXTS[0]), 3 => select(TEXTS)],
        prop::bool::weighted(0.25),
        prop::option::weighted(0.1, 3u8..12),
        prop::bool::weighted(0.1),
        prop::collection::vec(step(), 1..=64),
    )
        .prop_map(
            |(on, text, small_journal, undolevels, edited_before, steps)| Case {
                on,
                text,
                small_journal,
                undolevels,
                edited_before,
                steps,
            },
        )
}

/// The single keys of `keys`.
fn split_keys(keys: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = keys;
    while let Some(first) = rest.chars().next() {
        let end = match rest.find('>') {
            Some(end) if first == '<' => end + 1,
            _ => first.len_utf8(),
        };
        out.push(&rest[..end]);
        rest = &rest[end..];
    }
    out
}

type Counts = BTreeMap<String, u64>;

/// One node as first seen.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    parent: Option<u64>,
    text: String,
}

/// What two runs of one case in two modes must share after a step.
#[derive(Debug, PartialEq, Eq)]
struct Trace {
    text: String,
    version: u32,
    caret: (i32, i32),
    mode: String,
    modified: bool,
    tree: Vec<(u64, Option<u64>)>,
    at: u64,
}

struct World {
    h: Harness,
    mode: GodotUndoMode,
    first: String,
    /// Whether labels can go for no reason but the cap.
    small_journal: bool,
    /// What Godot showed at each version.
    texts: BTreeMap<u32, String>,
    /// Every node there was, by its sequence.
    seen: BTreeMap<u64, Seen>,
    /// The versions with a label and the sequence of the node each names.
    labels: BTreeMap<u32, u64>,
    /// The rest of each kept part, by sequence.
    rests: BTreeMap<u64, u64>,
    /// The kept parts that were cut from a kept part.
    cut_twice: BTreeSet<u64>,
    /// The node the last cut took the end of its rest from.
    cut_end: u64,
    /// The highest version agreed on.
    newest: u32,
    /// The text of the last write.
    saved: Option<String>,
    /// Edited before the attach and not written since: the text Godot loaded
    /// was never seen.
    never_saw_saved: bool,
    /// The version of a save made inside an open undo group.
    saved_in_group: Option<u32>,
    /// A save no pull saw yet.
    save_unseen: bool,
    /// A version Godot went to with no change of text and none of node.
    same_text: Option<u32>,
    counts: Counts,
}

/// Where the engine stood before an entry.
struct Before {
    agreed: u32,
    live: u32,
    live_text: String,
    text: String,
    at: (NodeId, u64),
    next: u64,
    group_open: bool,
    /// The highest version agreed on.
    newest: u32,
    counters: UndoCounters,
    labelled: Option<u64>,
    outcome: Outcome,
    /// A mode that takes Godot's undo to the tree, with no prefix waiting.
    routes: bool,
    /// The nodes that read saved; `None` while a save waits for its pull.
    saved_seqs: Option<Vec<u64>>,
}

impl World {
    fn new(case: &Case, mode: GodotUndoMode) -> Self {
        let mut engine = VimEngine::new();
        let _ = crate::config::source_text(&mut engine, CONFIG);
        let mut h = Harness::with_engine(engine, case.text);
        h.defer_files();
        h.editor_mut()
            .set_godot_types(GodotTypes::gdscript(false, 4));
        h.shell_state_mut().godot_undo_mut().session = Some(mode);
        if case.small_journal {
            h.journal_mut().set_cap(8);
        } else {
            h.journal_mut();
        }
        if let Some(levels) = case.undolevels {
            h.engine_mut()
                .options_mut()
                .set_undolevels(Some(usize::from(levels)));
        }
        let mut world = Self {
            h,
            mode,
            first: case.text.to_owned(),
            small_journal: case.small_journal,
            texts: BTreeMap::new(),
            seen: BTreeMap::new(),
            labels: BTreeMap::new(),
            rests: BTreeMap::new(),
            cut_twice: BTreeSet::new(),
            cut_end: 0,
            newest: 0,
            saved: Some(case.text.to_owned()),
            never_saw_saved: case.edited_before,
            saved_in_group: None,
            save_unseen: false,
            same_text: None,
            counts: Counts::new(),
        };
        world.observe();
        if case.edited_before {
            world.raw(|m| m.insert_text("b", 0, 0));
            world.raw(|m| m.insert_text("a", 0, 0));
        }
        let before = world.before();
        world.h.attach_pull();
        world.follow_labels(&before);
        world.check();
        world
    }

    fn count(&mut self, what: impl Into<String>) {
        *self.counts.entry(what.into()).or_default() += 1;
    }

    fn version(&self) -> u32 {
        self.h.editor().get_version()
    }

    /// Godot shows one text at one version, always.
    fn observe(&mut self) {
        let (version, text) = (self.version(), self.h.text());
        let known = self.texts.entry(version).or_insert_with(|| text.clone());
        assert_eq!(*known, text, "Godot's version {version} has two texts");
    }

    /// Something Godot does with no signal yet.
    fn raw(&mut self, edit: impl FnOnce(&mut MockTextEdit)) {
        self.h.godot_edit(edit);
        self.observe();
    }

    fn save(&mut self) {
        self.h.godot_save();
        self.note_save();
    }

    fn note_save(&mut self) {
        // Tagged again at the version it had, which no pull can see.
        self.never_saw_saved &= self.h.editor().get_saved_version() == 0;
        self.saved = Some(self.h.text());
        let open = self.h.engine().undo_tree().has_pending_group();
        self.saved_in_group = open.then(|| self.version());
        self.save_unseen = true;
    }

    fn before(&self) -> Before {
        let tree = self.h.engine().undo_tree();
        let live = self.version();
        Before {
            agreed: self.h.agreed_version(),
            live,
            live_text: self.h.text(),
            text: self.h.agreed_text(),
            at: self.h.current_node(),
            next: tree.next_sequence(),
            group_open: tree.has_pending_group(),
            newest: self.newest,
            counters: self.h.undo_counters(),
            labelled: self.labels.get(&live).copied(),
            outcome: self.h.live_outcome(),
            routes: (self.h.mode().is_normal() || self.h.mode().is_operator_pending())
                && !self.h.engine().has_pending_mapping(),
            saved_seqs: (!self.save_unseen).then(|| self.h.saved_seqs()),
        }
    }

    fn typing(&self) -> bool {
        let mode = self.h.mode();
        mode.is_insert() || mode.is_replace()
    }

    /// The label of the live version, which is right by the texts.
    fn live_seq(&self, version: u32) -> Option<u64> {
        self.h.journal().label(version).map(|l| l.seq)
    }

    fn drop_labels_above(&mut self, version: u32) {
        self.labels.retain(|v, _| *v <= version);
    }

    /// Which labels an entry leaves, by the rules of the journal.
    fn follow_labels(&mut self, before: &Before) {
        self.save_unseen = false;
        if before.live != before.agreed {
            if before.live_text == before.text {
                self.same_text = Some(before.live);
            }
            if before.live > self.newest {
                self.drop_labels_above(before.agreed);
            }
            let cut = self.h.undo_counters().split_ok > before.counters.split_ok;
            if cut && self.mode == GodotUndoMode::On {
                self.follow_cut(before.live, before.next, before.next + 1);
            } else if !before.group_open {
                if let Some(seq) = self.live_seq(before.live) {
                    self.labels.insert(before.live, seq);
                }
            }
        }
        // A caret Godot moved seals the open group before the key runs.
        let sealed = self.live_seq(before.live).filter(|s| *s >= before.next);
        if let Some(seq) = sealed.filter(|_| before.group_open) {
            self.labels.insert(before.live, seq);
        }
        let version = self.version();
        self.newest = self.newest.max(before.live).max(version);
        if version > before.live {
            self.drop_labels_above(before.live);
        }
        let tree = self.h.engine().undo_tree();
        let (node, seq) = self.h.current_node();
        let rests = !tree.has_pending_group() || self.node_text(node) == self.h.text();
        if rests {
            self.labels.insert(version, seq);
        }
    }

    /// The live version names the kept part. The nearest label above names
    /// the rest; when it named a kept part whose rest has the next label, it
    /// goes and that next one names the new rest.
    fn follow_cut(&mut self, live: u32, kept: u64, rest: u64) {
        let above: Vec<(u32, u64)> = self
            .labels
            .range(live + 1..)
            .map(|(v, s)| (*v, *s))
            .take(2)
            .collect();
        let second = match above[..] {
            [(_, cut), (_, next)] => self.rests.get(&cut) == Some(&next),
            _ => false,
        };
        if second {
            self.cut_twice.insert(kept);
            self.labels.remove(&above[0].0);
            self.labels.insert(above[1].0, rest);
            self.cut_end = above[1].1;
        } else {
            let (version, cut) = *above.first().expect("a cut below a label");
            self.labels.insert(version, rest);
            self.cut_end = cut;
        }
        self.labels.insert(live, kept);
        self.rests.insert(kept, rest);
    }

    fn key(&mut self, key: &str) {
        let before = self.before();
        self.h.type_keys(key);
        if self.h.agreed_version() != self.version() {
            // Godot typed and the caret stayed: `text_changed` pulls.
            self.h.pull_signal();
        }
        self.observe();
        if self.h.run_write() {
            self.note_save();
            self.count("step: write answered");
        }
        self.follow_labels(&before);
        self.quick_check();
    }

    fn keys(&mut self, keys: &str) {
        for key in split_keys(keys) {
            self.key(key);
        }
    }

    fn signal(&mut self) {
        let before = self.before();
        self.h.pull_signal();
        assert_eq!(
            (self.h.text(), self.version()),
            (before.live_text.clone(), before.live),
            "a pull wrote Godot"
        );
        self.follow_labels(&before);
        self.quick_check();
    }

    /// Godot's undo or redo, then what pulls it, and what became of it.
    fn press(&mut self, press: Press) {
        let alone = self.h.agreed_version() == self.version();
        for _ in 0..press.times {
            self.raw(if press.redo {
                MockTextEdit::redo
            } else {
                MockTextEdit::undo
            });
        }
        let before = self.before();
        match press.key {
            None => {
                self.signal();
                if alone {
                    self.check_press(&before, press.redo);
                }
            }
            Some("l") if alone && self.h.mode().is_normal() && !self.waiting() => {
                self.key("l");
                self.check_press(&before, press.redo);
            }
            // In Visual vim-core keeps the ends of the area when `g-` makes the
            // text shorter, and the next motion reads outside the text.
            Some("g-") if self.h.mode().is_visual_or_select() => {
                self.signal();
                if !self.h.mode().is_visual_or_select() {
                    self.keys("g-");
                }
            }
            Some(keys) => self.keys(keys),
        }
    }

    fn waiting(&self) -> bool {
        self.h.engine().has_pending_mapping()
            || !self.h.engine().pending_command_display().is_empty()
    }

    /// One press outside a session: where the tree went, against the label it
    /// had, the nodes made and the texts Godot showed.
    fn check_press(&mut self, before: &Before, redo: bool) {
        if before.live == before.agreed {
            self.count("press: nothing to do");
            return;
        }
        if before.live > before.newest {
            self.count("press: a redo to a text not seen before");
            return;
        }
        let after = self.h.undo_counters();
        let was = before.counters;
        let made = self.h.engine().undo_tree().next_sequence() - before.next;
        let (at, seq) = self.h.current_node();
        if before.group_open || self.mode == GodotUndoMode::Off {
            assert_eq!(after, was, "a counter moved");
        }
        if before.group_open {
            assert_eq!((made, seq), (0, before.at.1), "a session goes on");
            self.count("press: inside a session");
            return;
        }
        let changed = u64::from(before.live_text != before.text);
        if self.mode != GodotUndoMode::Off {
            let answers = |c: UndoCounters| {
                [c.label_hit, c.split_ok, c.route_miss, c.route_preattach].map(u128::from)
            };
            let moved: u128 =
                answers(after).iter().sum::<u128>() - answers(was).iter().sum::<u128>();
            assert_eq!(moved, 1, "one answer for one press");
        }
        let lands = after.label_hit > was.label_hit;
        let cuts = after.split_ok > was.split_ok;
        if !(lands || cuts) || self.mode != GodotUndoMode::On {
            assert_eq!(made, changed, "a node of its own for the press");
            if made == 1 {
                let tree = self.h.engine().undo_tree();
                let parent = tree.node_info(at).and_then(|n| n.parent());
                assert_eq!(parent, Some(before.at.0), "under the node before");
            }
        }
        if changed == 0 && !(lands && self.mode == GodotUndoMode::On) {
            self.count("press: no text changed and the tree stays");
            return;
        }
        assert_eq!(self.h.editor().caret_count(), 1, "one caret");
        assert!(!self.h.engine().state().multi_cursor().is_active());
        if self.mode != GodotUndoMode::On {
            self.count("press: recorded");
            return;
        }
        if lands || cuts {
            assert!(
                self.h.engine().pending_command_display().is_empty(),
                "a waiting operator goes with the move"
            );
        }
        if lands {
            assert_eq!(made, 0, "a landing makes no node");
            let known = !self.small_journal && !self.prunes();
            if let Some(labelled) = before.labelled.filter(|_| known) {
                assert_eq!(seq, labelled, "the node the version names");
            }
            self.count(match before.labelled {
                Some(_) if redo => "landing: redo",
                Some(_) => "landing: undo",
                None => "landing: by its text",
            });
            if after.label_unchecked > was.label_unchecked {
                self.count("landing: unchecked");
            }
        } else if cuts {
            assert_eq!(made, 2, "a kept part and a rest");
            self.check_cut(before, redo);
        } else {
            self.check_miss(before, after);
        }
        if !self.never_saw_saved && self.saved.as_deref() == Some(before.live_text.as_str()) {
            if !self.h.modified() {
                self.count("press: back at the saved text");
            } else {
                // As Vim and Godot: another change that came to this text by
                // itself reads changed. A node made just now does not.
                assert!(lands, "back at the text of the last write");
                self.count("landing: the saved text on another node");
            }
        }
    }

    fn check_cut(&mut self, before: &Before, redo: bool) {
        let tree = self.h.engine().undo_tree();
        let info = |id| tree.node_info(id).expect("a node");
        let kept = tree.current_info();
        assert_eq!(kept.sequence(), before.next, "the tree is on the kept part");
        let parent = kept.parent().expect("a parent");
        let snapshot = tree.snapshot();
        let children = |id: NodeId| {
            let node = snapshot.nodes.iter().find(|n| n.id == id);
            node.map(|n| n.children.clone()).unwrap_or_default()
        };
        let rest = children(kept.id());
        assert_eq!(rest.len(), 1, "the rest is the only redo");
        assert_eq!(info(rest[0]).sequence(), before.next + 1);
        let end = self.node_text(rest[0]);
        // The next label above is the end of what was cut.
        let labels = self.h.journal().versions();
        let above = labels.iter().find(|version| **version > before.live);
        let version = above.expect("a label above a cut");
        assert_eq!(self.texts[version], end, "the rest ends where Godot does");
        let was_saved = before.saved_seqs.as_ref();
        if !self.small_journal
            && !self.prunes()
            && was_saved.is_some_and(|seqs| seqs.contains(&self.cut_end))
        {
            let saved = self.h.saved_seqs();
            assert!(
                saved.contains(&(before.next + 1)),
                "the rest of a saved node"
            );
        }
        let whole = |id: &NodeId| self.node_text(*id) == end;
        let old = children(parent);
        let holds = old
            .iter()
            .filter(|id| **id != kept.id())
            .any(|id| whole(id) || children(*id).iter().any(whole));
        assert!(holds, "the node that was cut stays");
        if redo && self.cut_twice.contains(&before.at.1) {
            self.count("cut: partial redo from a part cut twice");
        }
        self.count(if redo {
            "cut: partial redo"
        } else if self.cut_twice.contains(&before.next) {
            "cut: second"
        } else {
            "cut: first"
        });
    }

    fn check_miss(&mut self, before: &Before, after: UndoCounters) {
        let was = before.counters;
        if after.route_preattach > was.route_preattach {
            assert!(before.labelled.is_none() || self.small_journal);
            self.count("miss: before the attach");
            return;
        }
        // A label of a pruned node is there until the next key.
        let stale = after.label_miss > was.label_miss;
        assert!(!stale || self.prunes(), "a stale label");
        assert_eq!(after.label_wrong, was.label_wrong, "a wrong label");
        let reason = match &before.outcome {
            _ if self.h.engine().has_pending_mapping() => MissReason::PendingMapping,
            Outcome::Miss(reason) => *reason,
            outcome => {
                assert!(!before.routes, "{outcome} was not done");
                MissReason::Mode
            }
        };
        if let (Some(seq), MissReason::NoLabel | MissReason::NoSplit) = (before.labelled, reason) {
            assert!(self.small_journal, "the version names node {seq}");
        }
        if matches!(reason, MissReason::NoLabel | MissReason::NoSplit) {
            match self.way_into_change(before.at.1, before.live) {
                Some(true) => panic!("{reason:?} inside a change"),
                Some(false) => self.count("miss: a node of no change on the way"),
                None => {}
            }
        }
        self.count(format!("miss: {reason:?}"));
    }

    /// `Some` when the labels around `version` name a node and its parent;
    /// labels the journal may have dropped give no answer. Whether the change
    /// can be cut: `UndoStore::peek` walks at most `PEEK_LIMIT` nodes from
    /// `from` to it, and checks nothing at one that changes no text.
    fn way_into_change(&self, from: u64, version: u32) -> Option<bool> {
        let below = self.labels.range(..version).next_back();
        let above = self.labels.range(version + 1..).next();
        let ((_, below), (_, above)) = (below?, above?);
        let known = self.seen.contains_key(&from);
        if !known || self.small_journal || self.prunes() {
            return None;
        }
        if self.seen.get(above)?.parent != Some(*below) {
            return None;
        }
        let up = |seq| -> BTreeSet<u64> {
            std::iter::successors(Some(seq), |at| self.seen[at].parent).collect()
        };
        let (here, there) = (up(from), up(*above));
        let changes = |seq: &u64| match self.seen[seq].parent {
            Some(parent) => self.seen[&parent].text != self.seen[seq].text,
            None => true,
        };
        let mut way = here.symmetric_difference(&there);
        Some(changes(above) && way.clone().count() <= PEEK_LIMIT && way.all(changes))
    }

    /// `node`'s text: its changes and those before it, from the first text.
    fn node_text(&self, node: NodeId) -> String {
        let tree = self.h.engine().undo_tree();
        let mut path = Vec::new();
        let mut at = node;
        while let Some(parent) = tree.node_info(at).expect("a live node").parent() {
            path.push(at);
            at = parent;
        }
        let mut text = self.first.clone();
        for node in path.into_iter().rev() {
            let (forward, _) = self.h.undo_store().change(node).expect("a stored change");
            text = forward.apply(&text).expect("a change that fits");
        }
        text
    }

    /// Godot, the text cache and the engine hold one text.
    fn quick_check(&mut self) {
        let text = self.h.text();
        assert_eq!(self.h.agreed_version(), self.version(), "all is pulled");
        assert_eq!(self.h.agreed_text(), text, "the text cache");
        assert_eq!(
            self.h.engine().shadow_text(),
            Some(text.as_str()),
            "vim-core"
        );
        assert_eq!(self.h.editor().empty_complex_pairs(), 0);
        assert_eq!(self.h.orphaned_undo_groups(), 0);
        assert!(!self.h.journal().is_unsure(), "an undo lost a step");
        assert_eq!(self.h.drift_nodes(), 0);
    }

    fn check(&mut self) {
        if self.h.agreed_version() != self.version() {
            return;
        }
        self.quick_check();
        let texts = self.check_tree();
        self.check_labels(&texts);
        self.check_saved(&texts);
    }

    /// Every node's stored change goes both ways, no node changes once made,
    /// and the current one holds the text. Gives each node's text.
    fn check_tree(&mut self) -> BTreeMap<u64, String> {
        let tree = self.h.engine().undo_tree();
        let store = self.h.undo_store();
        let snapshot = tree.snapshot();
        let by_id: BTreeMap<NodeId, _> = snapshot.nodes.iter().map(|n| (n.id, n)).collect();
        let mut texts = BTreeMap::new();
        let mut open = vec![(NodeId::ROOT, None::<u64>, self.first.clone())];
        while let Some((id, parent, text)) = open.pop() {
            let node = by_id[&id];
            for child in &node.children {
                let (forward, inverse) = store.change(*child).expect("a stored change");
                let next = forward.apply(&text).expect("the change fits");
                let back = inverse.apply(&next).expect("its reverse fits");
                assert_eq!(back, text, "the reverse of node {child}");
                open.push((*child, Some(node.sequence), next));
            }
            let now = Seen {
                parent,
                text: text.clone(),
            };
            let first = self
                .seen
                .entry(node.sequence)
                .or_insert_with(|| now.clone());
            assert_eq!(*first, now, "node {id} is not what it was");
            texts.insert(node.sequence, text);
        }
        assert_eq!(texts.len(), snapshot.nodes.len());
        let current = &texts[&tree.current_info().sequence()];
        if tree.has_pending_group() {
            assert_eq!(
                store.pending_text(),
                Some(current.as_str()),
                "the open group"
            );
        } else {
            assert_eq!(*current, self.h.text(), "the current node");
            assert!(!store.has_pending(), "the store has a group open");
        }
        if !self.typing() {
            assert!(!tree.has_pending_group(), "a group is open");
            assert!(!tree.is_merging());
        }
        texts
    }

    fn check_labels(&mut self, texts: &BTreeMap<u64, String>) {
        let journal = self.h.journal();
        let mut named = BTreeMap::new();
        for version in journal.versions() {
            let label = journal.label(version).expect("a label");
            named.insert(version, label.seq);
            let godot = &self.texts[&version];
            assert_eq!(
                (label.len, label.hash),
                (godot.len(), text_hash(godot)),
                "v{version}"
            );
            let node = self.h.engine().undo_tree().node_info(label.node);
            match node.filter(|n| n.sequence() == label.seq) {
                Some(_) => assert_eq!(&texts[&label.seq], godot, "v{version}"),
                // Pruned nodes reach the journal at the end of a key.
                None => assert!(self.prunes(), "v{version} names a node that is gone"),
            }
        }
        if self.small_journal {
            assert!(named.len() <= 9, "the cap: {named:?}");
        } else {
            let alive = |seq: &u64| texts.contains_key(seq);
            self.labels.retain(|_, seq| alive(seq));
            named.retain(|_, seq| alive(seq));
            assert_eq!(named, self.labels, "which versions have labels");
        }
    }

    fn prunes(&self) -> bool {
        self.h
            .engine()
            .options()
            .undolevels()
            .is_some_and(|n| n < 100)
    }

    fn check_saved(&mut self, texts: &BTreeMap<u64, String>) {
        if self.save_unseen {
            return;
        }
        let reads_saved = !self.h.modified();
        let text = self.h.text();
        if reads_saved {
            assert_eq!(self.saved.as_ref(), Some(&text), "what a write saved");
        }
        for seq in self.h.saved_seqs() {
            if let Some(held) = texts.get(&seq) {
                assert_eq!(Some(held), self.saved.as_ref(), "saved node {seq}");
            }
        }
        if self.h.engine().undo_tree().has_pending_group() {
            return;
        }
        if reads_saved && self.saved_in_group == Some(self.version()) {
            // The save gets its node at the next pull.
            self.signal();
            self.saved_in_group = None;
        }
        let (_, seq) = self.h.current_node();
        let on_saved = self.h.saved_seqs().contains(&seq);
        if on_saved {
            let stays = self.same_text == Some(self.version());
            assert!(
                reads_saved || stays,
                "node {seq} is saved and the tab is not"
            );
        } else if !reads_saved && self.saved.as_ref() == Some(&text) {
            self.count("the saved text on a node that reads changed");
        }
    }

    fn typed_step(&mut self, typed: Typed) {
        match typed {
            Typed::Key(keys) => {
                for key in split_keys(keys) {
                    if self.typing() {
                        self.key(key);
                    }
                }
            }
            Typed::Click(line, col) => {
                let line = i32::from(line) % self.h.editor().get_line_count();
                let before = self.before();
                self.h.place_caret(line, i32::from(col));
                self.h.caret_step(Route::Caret);
                self.follow_labels(&before);
                self.quick_check();
                self.count("in a session: click");
            }
            Typed::Save => {
                self.save();
                self.count("in a session: save");
            }
            Typed::Godot { redo } => {
                self.press(Press {
                    redo,
                    times: 1,
                    key: None,
                });
                self.count("in a session: Godot's undo");
            }
        }
    }

    fn session(&mut self, open: &str, keys: &[Typed]) {
        self.keys(open);
        for typed in keys {
            self.typed_step(*typed);
        }
        self.key("<Esc>");
    }

    /// Commands at several carets have faults of their own: `yyp` on the last
    /// line, and `u` past a caret's line then `Ra`, give an offset outside the
    /// text (vim-core). Each step starts at one caret, also after a `u` that
    /// brought a node's carets back.
    fn one_caret(&mut self) {
        if !self.h.engine().state().multi_cursor().is_active() && self.h.editor().caret_count() == 1
        {
            return;
        }
        let text = self.h.agreed_text();
        let ctx = MultiCursorContext {
            text: &text,
            search_pattern: None,
            line_count: 0,
        };
        let _ = self
            .h
            .engine_mut()
            .execute_multi_cursor(&MultiCursorCommand::ClearSecondary, &ctx);
        self.h.editor_mut().remove_secondary_carets();
        self.count("several carets dropped");
    }

    fn walk(&mut self, redo: bool, times: u8) {
        for _ in 0..times {
            self.press(Press {
                redo,
                times: 1,
                key: None,
            });
            self.check();
        }
    }

    fn run_step(&mut self, step: &Step) {
        let name = format!("{step:?}");
        let end = name.find([' ', '(', '{']).unwrap_or(name.len());
        self.count(format!("step: {}", &name[..end]));
        self.one_caret();
        match step {
            Step::Keys(keys) => self.keys(keys),
            Step::Replace(keys) => self.session("R", keys),
            Step::Insert(open, keys) => self.session(open, keys),
            Step::Carets(keys, undos) => {
                self.key("0");
                for line in 0..self.h.editor().get_line_count() {
                    if line != self.h.caret().0 {
                        self.h.editor_mut().add_caret(line, 0);
                    }
                }
                self.keys(keys);
                self.check();
                self.walk(false, *undos);
            }
            Step::UndoTo(to) => {
                let all = self.h.engine().undo_tree().next_sequence();
                self.keys(&format!(":undo {}<CR>", u64::from(*to) % all));
            }
            Step::Godot(press) => self.press(*press),
            Step::Walk { redo, times } => self.walk(*redo, *times),
            Step::Waiting(keys, press, after) => {
                self.keys(keys);
                self.press(*press);
                self.keys(after);
                self.key("<Esc>");
                if *keys == "qa" {
                    self.key("q");
                }
            }
            Step::OneShot(press) => {
                self.keys("ia<C-o>");
                self.press(Press {
                    key: None,
                    ..*press
                });
                self.key("l");
                assert!(self.h.mode().is_insert(), "Insert goes on");
                self.keys("b<Esc>");
            }
            Step::Save { pulled } => {
                self.save();
                if *pulled {
                    self.signal();
                }
            }
            Step::Write => self.keys(":w<CR>"),
            Step::GodotEdit { ops, at, pulled } => {
                for op in 0..*ops {
                    let at = i32::from(*at) + i32::from(op);
                    let line = at % self.h.editor().get_line_count();
                    let len = self.h.line(line).chars().count() as i32;
                    self.raw(|m| {
                        if at % 3 == 0 && len > 0 {
                            let caret = (m.get_caret_line(), m.get_caret_column());
                            m.remove_text(line, 0, line, 1);
                            // As `_offset_carets_after`, which takes the caret
                            // at the end of the removed text with it.
                            if caret == (line, 1) {
                                m.set_caret_column(0);
                            }
                        } else {
                            m.insert_text("ab", line, at % (len + 1));
                        }
                    });
                }
                if *pulled {
                    self.signal();
                }
            }
            Step::SameFrame {
                undos,
                edit_first,
                undo_last,
            } => {
                if *edit_first {
                    self.raw(|m| m.insert_text("c", 0, 0));
                }
                for _ in 0..*undos {
                    self.raw(MockTextEdit::undo);
                }
                self.raw(|m| m.insert_text("d", 0, 0));
                if *undo_last {
                    self.raw(MockTextEdit::undo);
                }
                self.signal();
            }
            Step::Macro(keys, count) => {
                self.key("q");
                self.key("z");
                self.keys(keys);
                self.keys("<Esc>q");
                self.keys(&format!("{count}@z"));
            }
            Step::OtherBuffer(away) => {
                self.signal();
                let before = self.before();
                let mut saved = None;
                self.h.visit_other_buffer(|m| {
                    match away {
                        Away::Nothing | Away::Save => {}
                        Away::Undo | Away::UndoAndSave => m.undo(),
                        Away::Edit => m.insert_text("e", 0, 0),
                    }
                    if matches!(away, Away::Save | Away::UndoAndSave) {
                        m.tag_saved_version();
                        saved = Some(m.get_text());
                    }
                });
                if saved.is_some() {
                    self.saved = saved;
                    self.never_saw_saved &= self.h.editor().get_saved_version() == 0;
                    self.saved_in_group = None;
                }
                self.observe();
                let live = self.version();
                let left = Before {
                    live,
                    live_text: self.h.text(),
                    ..before
                };
                self.follow_labels(&left);
            }
        }
        if !self.h.mode().is_normal() || self.waiting() {
            self.key("<Esc>");
        }
        if self.h.mode().is_command_line() || !self.h.mode().is_normal() {
            self.key("<Esc>");
        }
        self.check();
    }

    fn trace(&self) -> Trace {
        let tree = self.h.engine().undo_tree();
        Trace {
            text: self.h.text(),
            version: self.version(),
            caret: self.h.caret(),
            mode: format!("{:?}", self.h.mode()),
            modified: self.h.modified(),
            tree: tree
                .snapshot()
                .nodes
                .iter()
                .map(|n| {
                    (
                        n.sequence,
                        n.parent
                            .and_then(|p| tree.node_info(p))
                            .map(|p| p.sequence()),
                    )
                })
                .collect(),
            at: tree.current_info().sequence(),
        }
    }
}

fn run_case(case: &Case, mode: GodotUndoMode, counts: &mut Counts) -> Vec<Trace> {
    let mut world = World::new(case, mode);
    let mut traces = Vec::new();
    for step in &case.steps {
        world.run_step(step);
        traces.push(world.trace());
    }
    for (what, n) in world.counts {
        *counts.entry(what).or_default() += n;
    }
    traces
}

fn check_case(case: &Case) -> Counts {
    let mut counts = Counts::new();
    if case.on {
        run_case(case, GodotUndoMode::On, &mut counts);
        return counts;
    }
    // Counting changes nothing a user sees, in the tree neither.
    let shadow = run_case(case, GodotUndoMode::Shadow, &mut Counts::new());
    let off = run_case(case, GodotUndoMode::Off, &mut Counts::new());
    assert_eq!(shadow, off, "shadow against off");
    counts.insert("cases in shadow".to_owned(), 1);
    counts
}

/// The case with a stored change lost before each Vim undo and redo, so the
/// tree gets ahead of the text. While that is so the live version names the
/// current node only when that is the node's own text, and at all times Godot,
/// the text cache and vim-core hold one text.
fn check_lossy_case(case: &Case) -> Counts {
    let mut world = World::new(case, GodotUndoMode::On);
    // The text of each node the tree was on while the journal was sure. A new
    // change after a lost one starts over: the nodes above it then have the
    // text their undo gives, not the one they had.
    let mut made = BTreeMap::from([world.h.current_node().1].map(|at| (at, world.h.text())));
    let feed = |world: &mut World, keys: &str| {
        for key in split_keys(keys) {
            world.h.type_keys(key);
            world.observe();
        }
    };
    for step in &case.steps {
        let was_unsure = world.h.journal().is_unsure();
        let counters = world.h.undo_counters();
        match step {
            Step::Keys(keys) if ["u", "<C-r>", "2u", "g-", "g+"].contains(keys) => {
                let node = world.h.current_node().0;
                world.h.undo_store_mut().finish_entry(&[node], |_| None);
                feed(&mut world, keys);
            }
            Step::Keys(keys) => feed(&mut world, keys),
            Step::Replace(typed) => {
                feed(&mut world, "R");
                for key in typed {
                    if let Typed::Key(key @ ("a" | "b" | "x" | "y")) = key {
                        feed(&mut world, key);
                    }
                }
                feed(&mut world, "<Esc>");
            }
            Step::Walk { redo, .. } => {
                world.h.godot_edit(if *redo {
                    MockTextEdit::redo
                } else {
                    MockTextEdit::undo
                });
                world.h.pull_signal();
            }
            _ => continue,
        }
        world.observe();
        let text = world.h.text();
        assert_eq!(world.h.agreed_text(), text, "the text cache");
        assert_eq!(world.h.engine().shadow_text(), Some(text.as_str()));
        let journal = world.h.journal();
        let unsure = journal.is_unsure();
        let at = world.h.current_node().1;
        for version in journal.versions() {
            let label = journal.label(version).expect("a label");
            assert!(label.same_text(&world.texts[&version]), "v{version}");
        }
        let named = journal.label(world.version()).map(|l| l.seq) == Some(at);
        let after = world.h.undo_counters();
        if unsure {
            let own = made.get(&at) == Some(&text);
            assert!(
                !named || own,
                "a label for node {at}, which has another text"
            );
        } else {
            assert!(named, "the live label");
            if matches!(step, Step::Keys("u" | "2u" | "<C-r>")) {
                let own = made.get(&at).is_none_or(|own| *own == text);
                assert!(own, "sure of node {at}, which has another text");
            }
            if was_unsure && after.label_hit == counters.label_hit {
                made.clear();
            }
            made.insert(at, text);
        }
        match (was_unsure, unsure) {
            (false, true) => world.count("unsure: a lost change"),
            (true, false) if after.label_hit > counters.label_hit => {
                world.count("unsure: over at a landing");
            }
            (true, false) => world.count("unsure: over at a new change"),
            (true, true) => world.count("unsure: still"),
            (false, false) => {}
        }
    }
    world.counts
}

/// The seeds each on a thread of its own. A failing case is shrunk and shown.
/// The counts in `needed` must be above zero.
fn run_seeds(
    seeds: std::ops::RangeInclusive<u64>,
    cases: u32,
    check: fn(&Case) -> Counts,
    needed: &[&str],
) {
    let runs: Vec<_> = seeds
        .map(|seed| {
            std::thread::spawn(move || {
                let counts = RefCell::new(Counts::new());
                let mut runner = TestRunner::new(Config {
                    cases,
                    failure_persistence: None,
                    rng_seed: RngSeed::Fixed(seed),
                    ..Config::default()
                });
                let result = runner.run(&case(), |case| {
                    for (what, n) in check(&case) {
                        *counts.borrow_mut().entry(what).or_default() += n;
                    }
                    Ok(())
                });
                match result {
                    Ok(()) => {}
                    Err(TestError::Fail(why, case)) => panic!("seed {seed}: {why}\n{case:?}"),
                    Err(TestError::Abort(why)) => panic!("seed {seed}: {why}"),
                }
                counts.into_inner()
            })
        })
        .collect();
    let mut all = Counts::new();
    let done: Vec<_> = runs
        .into_iter()
        .map(std::thread::JoinHandle::join)
        .collect();
    for counts in done {
        for (what, n) in counts.expect("a seed failed") {
            *all.entry(what).or_default() += n;
        }
    }
    let mut table = String::new();
    for (what, n) in &all {
        let _ = writeln!(table, "{n:>9} {what}");
    }
    println!("{table}");
    for what in needed {
        assert!(all.get(*what).is_some_and(|n| *n > 0), "no {what}");
    }
}

const CUTS: &[&str] = &["cut: first", "cut: second", "cut: partial redo"];

#[test]
fn random_steps_keep_tree_text_and_labels_equal() {
    run_seeds(1..=8, 128, check_case, CUTS);
}

#[test]
fn random_lost_changes_give_no_wrong_label() {
    let needed = [
        "unsure: a lost change",
        "unsure: over at a landing",
        "unsure: over at a new change",
    ];
    run_seeds(1..=8, 128, check_lossy_case, &needed);
}

/// The same for longer: `cargo test --release <name> -- --ignored`, with
/// `CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true`.
#[test]
#[ignore = "minutes long"]
fn random_steps_keep_tree_text_and_labels_equal_long() {
    run_seeds(1..=8, 2048, check_case, CUTS);
}
