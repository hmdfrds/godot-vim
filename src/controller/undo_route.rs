//! Godot's undo and redo, met with Vim's undo history.
//!
//! The journal (`state::undo_journal`) names each Godot text version by the
//! undo node that holds its text. When Godot's own undo or redo arrives
//! (Ctrl+Z, Edit > Undo), [`classify`] says where it landed in the tree: on a
//! labelled node, between two of them, or nowhere known. In `on`, the default,
//! a landing on a labelled node moves the tree there, as a typed `u` would,
//! and a landing between a node and its parent cuts the node in the part
//! Godot kept and the rest; every other answer is counted and the change
//! recorded as a new node. Nothing here writes Godot's text or calls Godot's
//! undo.

use vim_core::effects::Effect;
use vim_core::execution::{ExternalEdit, ExternalEditKind, VimEngine, VimSession};
use vim_core::grammar::InputState;
use vim_core::primitives::{NodeId, Offset};
use vim_core::state::UndoTree;

use super::sync::{EditClass, SyncHost, SyncPort};
use crate::state::sync::text_hash;
use crate::state::undo_journal::{Journal, Label, Relabel, UndoCounters, Walk};
use crate::state::undo_store::{Peek, PeekStep, UndoStore, PEEK_LIMIT};

/// Whether `on` cuts a change Godot undid in part. Off, such a change is
/// recorded as a new node, as every mode but `on` does.
const CUTS: bool = true;

/// What godot-vim does with Godot's own undo and redo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GodotUndoMode {
    /// Record the change as a new undo node; classify nothing.
    Off,
    /// Classify and count, then record the change as a new undo node.
    Shadow,
    /// Move Vim's undo history with Godot's.
    On,
}

impl GodotUndoMode {
    pub(crate) fn parse(word: &str) -> Option<Self> {
        match word {
            "off" => Some(Self::Off),
            "shadow" => Some(Self::Shadow),
            "on" => Some(Self::On),
            _ => None,
        }
    }

    const fn word(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Shadow => "shadow",
            Self::On => "on",
        }
    }
}

/// The two sources of the mode: the hidden Editor Setting
/// `plugins/GodotVim/debug/godot_undo`, and `:vimdebug godotundo`, which
/// wins for the editor run once typed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct GodotUndoSwitch {
    pub(crate) stored: Option<GodotUndoMode>,
    pub(crate) session: Option<GodotUndoMode>,
}

impl GodotUndoSwitch {
    /// The mode asked for and where it comes from.
    fn asked(self) -> (GodotUndoMode, &'static str) {
        match (self.session, self.stored) {
            (Some(mode), _) => (mode, "session"),
            (None, Some(mode)) => (mode, "setting"),
            (None, None) => (GodotUndoMode::On, "default"),
        }
    }

    /// The mode in effect.
    #[must_use]
    pub(crate) fn mode(self) -> GodotUndoMode {
        self.asked().0
    }

    /// `:vimdebug godotundo` with no argument.
    fn describe(self, counters: Option<UndoCounters>) -> String {
        let (mode, source) = self.asked();
        let mut out = format!(
            "godotundo {} ({source}; setting {})",
            mode.word(),
            crate::settings::GODOT_UNDO
        );
        for (name, count) in counters.unwrap_or_default().named() {
            out.push_str(&format!(" {name}={count}"));
        }
        out
    }
}

/// `:vimdebug godotundo [off|shadow|on]`, the part after `godotundo`: the
/// message for the status bar, or the error. A change applies at the next
/// pull.
pub(crate) fn command(
    state: &mut crate::state::ShellState,
    editor: godot::prelude::InstanceId,
    arg: &str,
) -> Result<String, String> {
    let arg = arg.trim();
    if arg.is_empty() {
        let counters = state.buffer_ref(editor).map(|b| b.sync().journal.counters);
        return Ok(state.godot_undo().describe(counters));
    }
    let Some(mode) = GodotUndoMode::parse(arg) else {
        return Err(format!(
            "E474: Invalid argument: {arg} (usage: :vimdebug godotundo [off|shadow|on])"
        ));
    };
    state.godot_undo_mut().session = Some(mode);
    Ok(match mode {
        GodotUndoMode::Off => "godotundo off: Godot's undo is recorded, not classified".to_owned(),
        GodotUndoMode::Shadow => {
            "godotundo shadow: Godot's undo is classified and counted".to_owned()
        }
        GodotUndoMode::On => "godotundo on: Godot's undo moves Vim's undo history".to_owned(),
    })
}

/// Why Godot's undo or redo found no place in the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MissReason {
    /// The version has no label and no labelled neighbours to split between.
    NoLabel,
    /// The version's label names a node that is gone, or another text.
    StaleLabel,
    /// The label's node does not hold the live text.
    LabelWrong,
    /// The labels around the version are not a node and its parent, or their
    /// texts could not be checked.
    NoSplit,
    /// Inside one Vim change of several nodes (`:m`, `:undojoin`), where no
    /// Vim command stops.
    InsideChange,
    /// A mapping prefix waits for its next key.
    PendingMapping,
    /// The mode is neither Normal nor Operator-pending, or a `:s///c`
    /// prompt waits for its answer.
    Mode,
}

/// A change Godot undid in part: the node `node` becomes a kept part, from
/// its parent's text to the live text, and a rest from there on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Split {
    pub(crate) parent: NodeId,
    pub(crate) node: NodeId,
    pub(crate) parent_text: String,
    /// Where the rest ends: the node's text, or its own rest's when the
    /// node is a kept part already.
    pub(crate) end_text: String,
    pub(crate) relabel: Relabel,
}

/// Where Godot's undo or redo landed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// On a labelled node. `checked`: its text was walked to and compared.
    Land {
        node: NodeId,
        seq: u64,
        checked: bool,
    },
    Split(Split),
    Miss(MissReason),
    /// Below the first text godot-vim saw.
    PreAttach,
}

impl std::fmt::Display for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Land { node, seq, checked } => {
                write!(f, "land on node {node} (sequence {seq}, checked={checked})")
            }
            Self::Split(split) => write!(
                f,
                "split node {} under {} ({} to {} bytes): kept v{}, rest v{}, dropped {:?}",
                split.node,
                split.parent,
                split.parent_text.len(),
                split.end_text.len(),
                split.relabel.kept,
                split.relabel.rest,
                split.relabel.dropped
            ),
            Self::Miss(reason) => write!(f, "miss ({reason:?})"),
            Self::PreAttach => write!(f, "below the attach floor"),
        }
    }
}

/// The tree path between two nodes.
enum Path {
    Steps(Vec<PeekStep>),
    TooLong,
    /// A node on the way is gone.
    Broken,
}

fn tree_path(tree: &UndoTree, from: NodeId, to: NodeId) -> Path {
    let (Some(mut a), Some(mut b)) = (tree.node_info(from), tree.node_info(to)) else {
        return Path::Broken;
    };
    let mut up = Vec::new();
    let mut down = Vec::new();
    while a.id() != b.id() {
        if up.len() + down.len() >= PEEK_LIMIT {
            return Path::TooLong;
        }
        let climb_a = a.depth() >= b.depth();
        let node = if climb_a { a } else { b };
        let Some(parent) = node.parent().and_then(|p| tree.node_info(p)) else {
            return Path::Broken;
        };
        if climb_a {
            up.push(PeekStep::Undo(a.id()));
            a = parent;
        } else {
            down.push(PeekStep::Redo(b.id()));
            b = parent;
        }
    }
    down.reverse();
    up.extend(down);
    Path::Steps(up)
}

fn alive(tree: &UndoTree, label: &Label) -> bool {
    tree.node_info(label.node)
        .is_some_and(|n| n.sequence() == label.seq)
}

/// Where Godot's text `live` at `version` is in the tree. `agreed` is the
/// text before Godot's undo or redo, which the current node holds.
pub(crate) fn classify(
    journal: &Journal,
    tree: &UndoTree,
    store: &UndoStore,
    agreed: &str,
    live: &str,
    version: u32,
) -> Outcome {
    let current = tree.current();
    if let Some(label) = journal.label(version) {
        if !alive(tree, &label) || !label.same_text(live) {
            return Outcome::Miss(MissReason::StaleLabel);
        }
        let inside = tree.node_info(label.node).is_some_and(|n| n.goes_on());
        let land = |checked| {
            if inside {
                return Outcome::Miss(MissReason::InsideChange);
            }
            Outcome::Land {
                node: label.node,
                seq: label.seq,
                checked,
            }
        };
        if journal.is_unsure() {
            return land(false);
        }
        return match tree_path(tree, current, label.node) {
            Path::TooLong => land(false),
            Path::Broken => Outcome::Miss(MissReason::LabelWrong),
            Path::Steps(path) => match store.peek(&path, agreed) {
                Peek::Text(text) if text == live => land(true),
                Peek::Unchecked => land(false),
                Peek::Text(_) | Peek::Mismatch => Outcome::Miss(MissReason::LabelWrong),
            },
        };
    }
    if journal.floor().is_some_and(|floor| version < floor) {
        return Outcome::PreAttach;
    }
    let lo = journal.below(version).find(|(_, l)| alive(tree, l));
    let hi = journal.above(version).find(|(_, l)| alive(tree, l));
    let (Some((_, lo)), Some(hi)) = (lo, hi) else {
        return Outcome::Miss(MissReason::NoLabel);
    };
    let history = History {
        journal,
        tree,
        store,
        agreed,
        live,
    };
    let info = |node| tree.node_info(node);
    match split(&history, version, lo, hi) {
        Some(Outcome::Split(split))
            if info(split.node).is_some_and(|n| n.joined() || n.goes_on()) =>
        {
            Outcome::Miss(MissReason::InsideChange)
        }
        Some(Outcome::Land { node, .. }) if info(node).is_some_and(|n| n.goes_on()) => {
            Outcome::Miss(MissReason::InsideChange)
        }
        Some(outcome) => outcome,
        None => Outcome::Miss(MissReason::NoSplit),
    }
}

/// What the classifier reads.
struct History<'a> {
    journal: &'a Journal,
    tree: &'a UndoTree,
    store: &'a UndoStore,
    agreed: &'a str,
    live: &'a str,
}

/// The split of `hi`'s node at the live version, when `lo`'s node is its
/// parent and every text it needs walks out of the store as labelled. When
/// the live text is the text of one end, a part would change nothing: it is
/// a landing on the node that holds that text.
fn split(history: &History<'_>, version: u32, lo: Label, hi: (u32, Label)) -> Option<Outcome> {
    let History {
        journal,
        tree,
        store,
        agreed,
        live,
    } = *history;
    let land = |label: Label| Outcome::Land {
        node: label.node,
        seq: label.seq,
        checked: true,
    };
    let (hi_version, hi) = hi;
    if journal.is_unsure() || tree.node_info(hi.node)?.parent() != Some(lo.node) {
        return None;
    }
    let Path::Steps(path) = tree_path(tree, tree.current(), hi.node) else {
        return None;
    };
    let node_text = store.peek_text(&path, agreed).filter(|t| hi.same_text(t))?;
    let parent_text = store
        .peek_text(&[PeekStep::Undo(hi.node)], &node_text)
        .filter(|t| lo.same_text(t))?;
    if parent_text == live {
        return Some(land(lo));
    }
    // A kept part whose rest holds the next label above: the new rest runs
    // to that rest's text and takes its label, and the kept part's own
    // label goes.
    let rest = journal.rest_of(hi.seq).and_then(|rest_seq| {
        journal
            .above(hi_version)
            .next()
            .filter(|(_, l)| l.seq == rest_seq && alive(tree, l))
            .filter(|(_, l)| tree.node_info(l.node).and_then(|n| n.parent()) == Some(hi.node))
    });
    let (end_text, relabel) = match rest {
        Some((rest_version, rest)) => {
            let end = store
                .peek_text(&[PeekStep::Redo(rest.node)], &node_text)
                .filter(|t| rest.same_text(t))?;
            if end == live {
                return Some(land(rest));
            }
            let relabel = Relabel {
                kept: version,
                rest: rest_version,
                dropped: Some(hi_version),
            };
            (end, relabel)
        }
        None => {
            if node_text == live {
                return Some(land(hi));
            }
            let relabel = Relabel {
                kept: version,
                rest: hi_version,
                dropped: None,
            };
            (node_text, relabel)
        }
    };
    Some(Outcome::Split(Split {
        parent: lo.node,
        node: hi.node,
        parent_text,
        end_text,
        relabel,
    }))
}

fn count(counters: &mut UndoCounters, outcome: &Outcome) {
    match outcome {
        Outcome::Land { checked, .. } => {
            counters.label_hit += 1;
            if !checked {
                counters.label_unchecked += 1;
            }
        }
        Outcome::Split(_) => counters.split_ok += 1,
        Outcome::PreAttach => counters.route_preattach += 1,
        Outcome::Miss(reason) => {
            counters.route_miss += 1;
            match reason {
                MissReason::StaleLabel => counters.label_miss += 1,
                MissReason::LabelWrong => counters.label_wrong += 1,
                MissReason::NoSplit => counters.split_miss += 1,
                MissReason::NoLabel
                | MissReason::InsideChange
                | MissReason::PendingMapping
                | MissReason::Mode => {}
            }
        }
    }
}

/// Godot's undo or redo was pulled while no Vim undo group is open: say
/// where it landed. Returns `true` only when the tree was moved to the
/// landing and `live` adopted as the agreed text, which happens in `on` for a
/// landing on a labelled node or between a node and its parent. Otherwise the
/// tree is where it was and the caller records the change as a new node.
pub(crate) fn step<H: SyncHost>(
    session: &mut VimSession<H>,
    class: EditClass,
    agreed: u32,
    version: u32,
    live: &str,
) -> bool {
    let acts = match session.host_mut().shell_state().godot_undo().mode() {
        GodotUndoMode::Off => return false,
        GodotUndoMode::Shadow => false,
        GodotUndoMode::On => true,
    };
    let engine = session.engine();
    let tree = engine.undo_tree();
    // An open group takes the change in: the session it belongs to goes on.
    if tree.has_pending_group() {
        return false;
    }
    let mode = engine.mode();
    let host = session.host();
    let outcome = if engine.has_pending_mapping() {
        Outcome::Miss(MissReason::PendingMapping)
    } else if !(mode.is_normal() || mode.is_operator_pending())
        || engine.state().substitute_confirm().is_some()
    {
        Outcome::Miss(MissReason::Mode)
    } else if let Some(buffer) = host.buffer_state() {
        classify(
            &buffer.sync().journal,
            tree,
            buffer.undo_store(),
            host.text(),
            live,
            version,
        )
    } else {
        Outcome::Miss(MissReason::NoLabel)
    };
    log::debug!("godot undo: {class:?} {agreed} -> {version} in {mode:?}: {outcome}");
    let journal = &mut session.host_mut().sync_record().journal;
    count(&mut journal.counters, &outcome);
    if outcome == Outcome::Miss(MissReason::LabelWrong) {
        journal.drop_label(version);
    }
    match outcome {
        Outcome::Land { node, seq, .. } if acts => land(session, node, seq, live, version),
        Outcome::Split(split) if acts && CUTS => {
            let done = cut(session, &split, live, version);
            if !done {
                let counters = &mut session.host_mut().sync_record().journal.counters;
                counters.split_ok -= 1;
                counters.split_miss += 1;
                counters.route_miss += 1;
            }
            done
        }
        _ => false,
    }
}

/// A pending operator, count or register belongs to the text before the
/// undo. The one-shot Normal of Insert CTRL-O is not parser state.
fn drop_parser_state<H: SyncHost>(session: &mut VimSession<H>) {
    let idle = InputState::Ready {
        count: None,
        register: None,
    };
    if *session.engine().parser().state() != idle {
        session.engine_mut().reset_parser();
    }
}

/// Act on a landing: the tree goes to `node`, and `live` at `version`
/// becomes the agreed text. Godot is not written. `false` with nothing
/// changed when the node cannot be reached.
pub(crate) fn land<H: SyncHost>(
    session: &mut VimSession<H>,
    node: NodeId,
    seq: u64,
    live: &str,
    version: u32,
) -> bool {
    // All that can fail, before the first change: `goto_sequence` finds a
    // live node by its sequence and stops at the end of its change.
    let reachable = session
        .engine()
        .undo_tree()
        .node_info(node)
        .is_some_and(|n| n.sequence() == seq && !n.goes_on());
    if !reachable {
        return false;
    }
    drop_parser_state(session);
    if !move_tree_to(session, node, seq) {
        return false;
    }
    session.engine_mut().set_shadow_text(live);
    let host = session.host_mut();
    host.adopt_text(live.to_owned(), version);
    let record = host.sync_record();
    // The label's text is the live text, and the tree is on its node.
    record.journal.clear_unsure();
    record.undo_landed = true;
    super::sync::collapse_carets(session);
    true
}

/// Move the undo tree to the node with sequence `seq` with what a typed `u`
/// or `:undo N` leaves in the engine, and no text written: the host's text
/// is there already. `false` when the tree did not end on `node`; it is then
/// back where it was, or the buffer is marked unsure.
pub(crate) fn move_tree_to<H: SyncHost>(
    session: &mut VimSession<H>,
    node: NodeId,
    seq: u64,
) -> bool {
    let (engine, host) = session.engine_and_host_mut();
    let origin = engine.undo_tree().current_info().sequence();
    let Some((undo, redo, _)) = engine.undo_tree_mut().goto_sequence(seq) else {
        return false;
    };
    if undo + redo > 0 {
        // The undo effect alone leaves out the caret before it and the jump
        // (undo.c `u_undoredo()`, `setpcmark()`).
        let text = host.text();
        let caret = host.cursor_offset().min(text.len());
        engine.sync_primary_cursor(caret);
        let buffer = engine.state().current_buffer_id();
        let line_of = |at: Offset| {
            let end = at.get().min(text.len());
            text.as_bytes()[..end]
                .iter()
                .filter(|b| **b == b'\n')
                .count()
        };
        engine
            .jump_list_mut()
            .push_checked(Offset::new(caret), buffer, line_of);
        engine.marks_mut().set_previous_position(Offset::new(caret));
        walk(engine, undo, redo);
    }
    if engine.undo_tree().current() == node {
        return true;
    }
    debug_assert!(false, "the tree is not on node {node} after the move");
    let back = engine.undo_tree_mut().goto_sequence(origin);
    if let Some((undo, redo, _)) = back {
        walk(engine, undo, redo);
    }
    if engine.undo_tree().current_info().sequence() != origin {
        host.sync_record().journal.mark_unsure();
    }
    false
}

/// The order `:undo N` gives its effects (vim-core `navigate_to`): the
/// undos, then the redos. Counts are changes, which can be several nodes.
fn walk(engine: &mut VimEngine, undo: u32, redo: u32) {
    if undo > 0 {
        engine.apply_effect(&Effect::Undo {
            count: undo,
            steps: Vec::new(),
        });
    }
    if redo > 0 {
        engine.apply_effect(&Effect::Redo {
            count: redo,
            steps: Vec::new(),
        });
    }
}

/// A step of [`cut`] that can be made to fail in a test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CutStep {
    Move,
    Kept,
    Rest,
    Return,
    /// The rest fails, and the tree does not go back either.
    Back,
}

#[cfg(test)]
thread_local! {
    static FAILING: std::cell::Cell<Option<CutStep>> = const { std::cell::Cell::new(None) };
}

/// The next cuts on this thread fail at `step`.
#[cfg(test)]
pub(crate) fn fail_cut_at(step: Option<CutStep>) {
    FAILING.with(|failing| failing.set(step));
}

#[cfg(test)]
fn fails(step: CutStep) -> bool {
    let failing = FAILING.with(std::cell::Cell::get);
    failing == Some(step) || (step == CutStep::Rest && failing == Some(CutStep::Back))
}

#[cfg(not(test))]
const fn fails(_: CutStep) -> bool {
    false
}

/// Act on a split: the tree goes to the parent, the part Godot kept and the
/// rest are recorded under it as two nodes, and the tree ends on the kept
/// part with `live` at `version` as the agreed text. The node that was cut
/// stays beside them as a branch. Godot is not written. `false` when it
/// cannot be done: the tree is then back where it was, with the agreed text.
pub(crate) fn cut<H: SyncHost>(
    session: &mut VimSession<H>,
    split: &Split,
    live: &str,
    version: u32,
) -> bool {
    // An edit of Godot's own, as the new node of a miss is.
    const KIND: ExternalEditKind = ExternalEditKind::HostNotified;
    // All that can fail, before the first change. A group or a merge that
    // is open would take the two edits in, and a parent whose change goes
    // on (the node is then joined to it, or a branch off it) is no place
    // the tree stops at.
    let tree = session.engine().undo_tree();
    let (Some(parent), Some(node)) = (tree.node_info(split.parent), tree.node_info(split.node))
    else {
        return false;
    };
    let fits = node.parent() == Some(split.parent)
        && !node.goes_on()
        && !parent.goes_on()
        && !tree.has_pending_group()
        && !tree.is_merging();
    let parent_seq = parent.sequence();
    let origin = tree.current_info().sequence();
    let kept = super::reconcile::whole_edit(&split.parent_text, live, KIND);
    let rest = super::reconcile::whole_edit(live, &split.end_text, KIND);
    let (true, Some(kept), Some(rest)) = (fits, kept, rest) else {
        return false;
    };
    drop_parser_state(session);
    if fails(CutStep::Move) || !move_tree_to(session, split.parent, parent_seq) {
        return false;
    }
    let Some((kept, rest)) = make_parts(session, split, live, kept, rest) else {
        put_back(session, origin);
        return false;
    };
    session.engine_mut().set_shadow_text(live);
    let host = session.host_mut();
    host.adopt_text(live.to_owned(), version);
    let record = host.sync_record();
    // The rest holds the text of the node its label comes from, so it is
    // saved when that node is.
    let source = record.journal.label(split.relabel.rest).map(|l| l.seq);
    record
        .journal
        .apply_relabel(&split.relabel, kept, rest, live);
    if let Some(point) = &mut record.saved_point {
        let saved = source.is_some_and(|seq| point.seqs.contains(&seq));
        if saved && !point.seqs.contains(&rest.1) {
            point.seqs.push(rest.1);
        }
        // So is the kept part when it holds the saved text itself.
        if point.same_text(live) && !point.seqs.contains(&kept.1) {
            point.seqs.push(kept.1);
            record.undo_landed = true;
        }
    }
    super::sync::collapse_carets(session);
    true
}

/// With the tree on the split's parent: record the kept part and the rest
/// below it and come back to the kept part. Each is given with its sequence.
/// `None` when a step did not make its node; what was made stays in the tree
/// and the store, off the path to the node that was to be cut.
fn make_parts<H: SyncHost>(
    session: &mut VimSession<H>,
    split: &Split,
    live: &str,
    kept: ExternalEdit,
    rest: ExternalEdit,
) -> Option<((NodeId, u64), (NodeId, u64))> {
    let (engine, host) = session.engine_and_host_mut();
    engine.set_shadow_text(&split.parent_text);
    // Its undo leaves the cursors and the mode as the undo of the node does.
    let kept = made(engine, CutStep::Kept, |engine| {
        let _ = engine.apply_external_edit_for(kept, split.node);
    })?;
    host.record_undo_node(kept.0, &split.parent_text, live);
    let rest = made(engine, CutStep::Rest, |engine| {
        let _ = engine.apply_external_edit(rest);
    })?;
    host.record_undo_node(rest.0, live, &split.end_text);
    if !fails(CutStep::Return) {
        walk(engine, 1, 0);
    }
    (engine.undo_tree().current() == kept.0).then_some((kept, rest))
}

/// The node `edit` made, under the current node.
fn made(
    engine: &mut VimEngine,
    step: CutStep,
    edit: impl FnOnce(&mut VimEngine),
) -> Option<(NodeId, u64)> {
    if fails(step) {
        return None;
    }
    edit(engine);
    let _ = engine.take_last_force_committed_node();
    let node = engine.take_last_external_edit_node()?;
    let info = engine.undo_tree().node_info(node)?;
    Some((node, info.sequence()))
}

/// A cut that failed: the tree goes back to the node with sequence `origin`
/// and the engine's text to the agreed one. A tree that cannot go back is
/// marked unsure.
fn put_back<H: SyncHost>(session: &mut VimSession<H>, origin: u64) {
    let (engine, host) = session.engine_and_host_mut();
    if engine.undo_tree().current_info().sequence() != origin && !fails(CutStep::Back) {
        if let Some((undo, redo, _)) = engine.undo_tree_mut().goto_sequence(origin) {
            walk(engine, undo, redo);
        }
    }
    if engine.undo_tree().current_info().sequence() != origin {
        host.sync_record().journal.mark_unsure();
    }
    engine.set_shadow_text(host.text());
}

/// The live version names the current node, when that node holds the text:
/// the text cache is Godot's text, the tree and the text are not known to
/// disagree, and no undo group is open with text in it.
pub(crate) fn write_label<H: SyncHost>(session: &mut VimSession<H>) {
    let tree = session.engine().undo_tree();
    let pending = tree.has_pending_group();
    let node = tree.current();
    let host = session.host_mut();
    let version = host.port().version();
    if host.agreed_version() != version {
        return;
    }
    let store = host.buffer_state().map(|b| b.undo_store());
    // An undo break inside Insert ends one node and opens the next group in
    // one response: the open group is still empty, so the node holds the text.
    if pending && store.and_then(UndoStore::pending_text) != Some(host.text()) {
        return;
    }
    if host.sync_record().journal.is_unsure() {
        let recorded = host
            .buffer_state()
            .is_some_and(|b| b.undo_store().recorded_holds(node, host.text()));
        if !recorded {
            return;
        }
        host.sync_record().journal.clear_unsure();
    }
    let seq = session.engine().undo_tree().current_info().sequence();
    let host = session.host_mut();
    if !host.sync_record().journal.wants(version, node, seq) {
        return;
    }
    let len = host.text().len();
    let hash = host
        .sync_record()
        .journal
        .known_hash(version, len)
        .unwrap_or_else(|| text_hash(host.text()));
    let bottom = !host.port().has_undo();
    let journal = &mut host.sync_record().journal;
    journal.write(
        version,
        Label {
            node,
            seq,
            len,
            hash,
        },
    );
    if bottom {
        journal.note_bottom(version);
    }
}

/// The entry ends: labels above the version it started its own writes from
/// name texts Godot dropped, a Vim undo it ran is counted when Godot's own
/// stack held the same step, and the live version gets its label.
pub(crate) fn end_entry<H: SyncHost>(session: &mut VimSession<H>) {
    let host = session.host_mut();
    let pass = host.host_sync().pass_version;
    // Before the labels above go: a Vim redo is compared with them.
    if let Some(walk) = host.sync_record().journal.take_walk() {
        let counts = host.shell_state().godot_undo().mode() != GodotUndoMode::Off;
        if counts && native_eligible(session, &walk, pass) {
            session
                .host_mut()
                .sync_record()
                .journal
                .counters
                .native_eligible += 1;
        }
    }
    let host = session.host_mut();
    if host.port().version() > pass {
        host.sync_record().journal.truncate_above(pass);
    }
    write_label(session);
}

/// Whether Godot's own undo or redo from `version` would have walked the
/// same nodes as the Vim command did: the labels from there name exactly
/// the nodes left (or entered), and end on the node the tree is on now, at
/// a version Godot's stack still reaches. A node inside a change may have no
/// label: Godot then has one step for the change.
fn native_eligible<H: SyncHost>(session: &VimSession<H>, walk: &Walk, version: u32) -> bool {
    if walk.mixed || walk.nodes.is_empty() {
        return false;
    }
    let tree = session.engine().undo_tree();
    let current = tree.current_info();
    let Some(journal) = session.host().buffer_state().map(|b| &b.sync().journal) else {
        return false;
    };
    if journal.is_unsure() {
        return false;
    }
    let unlabelled =
        |node: &NodeId| tree.node_info(*node).is_some_and(|n| n.goes_on()) && !journal.names(*node);
    let target = if walk.undo {
        if journal.label(version).map(|l| l.node) != walk.nodes.first().copied() {
            return false;
        }
        let mut below = journal.below(version);
        let passed = walk.nodes[1..]
            .iter()
            .filter(|node| !unlabelled(node))
            .all(|node| below.next().is_some_and(|(_, l)| l.node == *node));
        if !passed {
            return false;
        }
        below.next()
    } else {
        let mut above = journal.above(version);
        let mut last = None;
        for node in walk.nodes.iter().filter(|node| !unlabelled(node)) {
            last = above.next().filter(|(_, l)| l.node == *node);
            if last.is_none() {
                return false;
            }
        }
        last
    };
    target.is_some_and(|(target, label)| {
        label.node == current.id()
            && label.seq == current.sequence()
            && journal.bottom().is_none_or(|bottom| target >= bottom)
    })
}

/// Godot's history and the undo tree were dropped: the journal goes too.
pub(crate) fn forget<H: SyncHost>(host: &mut H) {
    host.sync_record().journal.forget();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_mode_wins_over_the_stored_one() {
        let mut switch = GodotUndoSwitch::default();
        assert_eq!(switch.mode(), GodotUndoMode::On);
        switch.stored = Some(GodotUndoMode::Off);
        assert_eq!(switch.mode(), GodotUndoMode::Off);
        switch.session = Some(GodotUndoMode::Shadow);
        assert_eq!(switch.mode(), GodotUndoMode::Shadow);
    }

    #[test]
    fn stored_on_acts() {
        let switch = GodotUndoSwitch {
            stored: Some(GodotUndoMode::On),
            session: None,
        };
        assert_eq!(switch.mode(), GodotUndoMode::On);
        assert_eq!(
            switch.describe(None),
            "godotundo on (setting; setting \
             plugins/GodotVim/debug/godot_undo) label_hit=0 label_miss=0 split_ok=0 \
             split_miss=0 route_miss=0 route_preattach=0 label_wrong=0 label_unchecked=0 \
             native_eligible=0"
        );
    }

    #[test]
    fn every_miss_counts_route_miss_and_its_own_counter() {
        let mut counters = UndoCounters::default();
        for reason in [
            MissReason::NoLabel,
            MissReason::StaleLabel,
            MissReason::LabelWrong,
            MissReason::NoSplit,
            MissReason::InsideChange,
            MissReason::PendingMapping,
            MissReason::Mode,
        ] {
            count(&mut counters, &Outcome::Miss(reason));
        }
        count(&mut counters, &Outcome::PreAttach);
        let expected = UndoCounters {
            route_miss: 7,
            label_miss: 1,
            label_wrong: 1,
            split_miss: 1,
            route_preattach: 1,
            ..UndoCounters::default()
        };
        assert_eq!(counters, expected);
    }
}
