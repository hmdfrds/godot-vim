//! The undo journal: which vim-core undo node holds the text of each Godot
//! text version, checked by length and hash.
//!
//! Godot gives every new operation a version above all earlier ones, and
//! its undo and redo return to older numbers (`text_edit.cpp`
//! `_push_current_op`, `undo`, `redo`), so a version names one text for the
//! life of the CodeEdit's history.

use std::collections::BTreeMap;

use vim_core::primitives::NodeId;

use super::sync::text_hash;

/// The most labels a buffer keeps. Godot keeps 1024 operations by default
/// (`gui/common/text_edit_undo_stack_max_size`).
pub(crate) const LABEL_CAP: usize = 4096;

/// One Godot version's text is this node's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Label {
    pub(crate) node: NodeId,
    /// vim-core reuses a pruned node's id, never its sequence.
    pub(crate) seq: u64,
    pub(crate) len: usize,
    pub(crate) hash: u64,
}

impl Label {
    pub(crate) fn same_text(&self, text: &str) -> bool {
        self.len == text.len() && self.hash == text_hash(text)
    }
}

/// What the classifier of Godot's undo and redo counted for one buffer.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UndoCounters {
    pub(crate) label_hit: u64,
    pub(crate) label_miss: u64,
    pub(crate) split_ok: u64,
    pub(crate) split_miss: u64,
    pub(crate) route_miss: u64,
    pub(crate) route_preattach: u64,
    pub(crate) label_wrong: u64,
    pub(crate) label_unchecked: u64,
    pub(crate) native_eligible: u64,
}

impl UndoCounters {
    /// Every counter with its name, in the order they are shown.
    pub(crate) fn named(&self) -> [(&'static str, u64); 9] {
        [
            ("label_hit", self.label_hit),
            ("label_miss", self.label_miss),
            ("split_ok", self.split_ok),
            ("split_miss", self.split_miss),
            ("route_miss", self.route_miss),
            ("route_preattach", self.route_preattach),
            ("label_wrong", self.label_wrong),
            ("label_unchecked", self.label_unchecked),
            ("native_eligible", self.native_eligible),
        ]
    }
}

#[derive(Debug)]
pub(crate) struct Journal {
    labels: BTreeMap<u32, Label>,
    /// The version of the first label written since the CodeEdit was first
    /// attached or its history was last dropped. Godot's text below it was
    /// never seen.
    floor: Option<u32>,
    /// The version the last write was for: its hash is not computed again.
    last_written: Option<u32>,
    /// A version where Godot had nothing left to undo: no version below it
    /// can be reached.
    bottom: Option<u32>,
    /// The tree and the text may disagree: an undo walk lost a step, or a
    /// panic was caught.
    unsure: bool,
    /// The kept part of a split node, by sequence, and its rest's sequence.
    kept: BTreeMap<u64, u64>,
    /// The nodes a Vim undo or redo of the open entry walked.
    walk: Option<Walk>,
    cap: usize,
    pub(crate) counters: UndoCounters,
}

/// One entry's Vim undo or redo: the nodes left, or the nodes entered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Walk {
    pub(crate) undo: bool,
    pub(crate) nodes: smallvec::SmallVec<[NodeId; 2]>,
    /// The entry walked more than once.
    pub(crate) mixed: bool,
}

impl Default for Journal {
    fn default() -> Self {
        Self {
            labels: BTreeMap::new(),
            floor: None,
            last_written: None,
            bottom: None,
            unsure: false,
            kept: BTreeMap::new(),
            walk: None,
            cap: LABEL_CAP,
            counters: UndoCounters::default(),
        }
    }
}

impl Journal {
    pub(crate) fn label(&self, version: u32) -> Option<Label> {
        self.labels.get(&version).copied()
    }

    /// The labels below `version`, nearest first.
    pub(crate) fn below(&self, version: u32) -> impl Iterator<Item = (u32, Label)> + '_ {
        self.labels.range(..version).rev().map(|(v, l)| (*v, *l))
    }

    /// The labels above `version`, nearest first.
    pub(crate) fn above(&self, version: u32) -> impl Iterator<Item = (u32, Label)> + '_ {
        let from = version.saturating_add(1);
        self.labels
            .range(from..)
            .filter(move |(v, _)| **v > version)
            .map(|(v, l)| (*v, *l))
    }

    /// Whether a version has this node's text.
    pub(crate) fn names(&self, node: NodeId) -> bool {
        self.labels.values().any(|l| l.node == node)
    }

    pub(crate) fn floor(&self) -> Option<u32> {
        self.floor
    }

    pub(crate) fn bottom(&self) -> Option<u32> {
        self.bottom
    }

    pub(crate) fn is_unsure(&self) -> bool {
        self.unsure
    }

    /// The rest of the kept part with this sequence.
    pub(crate) fn rest_of(&self, kept_seq: u64) -> Option<u64> {
        self.kept.get(&kept_seq).copied()
    }

    /// Whether a write for `version` would change anything: the version
    /// moved since the last write, or its label names another node.
    pub(crate) fn wants(&self, version: u32, node: NodeId, seq: u64) -> bool {
        self.last_written != Some(version)
            || self
                .labels
                .get(&version)
                .is_none_or(|l| l.node != node || l.seq != seq)
    }

    /// The hash of `version`'s text when it need not be computed: the
    /// version did not move since the last write. A change that changes no
    /// text pushes no Godot operation, so the same version then names the
    /// newer node with the hash it has.
    pub(crate) fn known_hash(&self, version: u32, len: usize) -> Option<u64> {
        (self.last_written == Some(version))
            .then(|| self.labels.get(&version))
            .flatten()
            .filter(|l| l.len == len)
            .map(|l| l.hash)
    }

    /// `version`'s text is the text `label` describes, which its node holds.
    pub(crate) fn write(&mut self, version: u32, label: Label) {
        self.labels.insert(version, label);
        self.last_written = Some(version);
        if self.floor.is_none() {
            self.floor = Some(version);
        }
        while self.labels.len() > self.cap {
            self.labels.pop_first();
        }
    }

    /// [`Self::write`] with the hash taken from `text` when it is not known.
    #[cfg(test)]
    pub(crate) fn write_text(&mut self, version: u32, node: NodeId, seq: u64, text: &str) {
        let hash = self
            .known_hash(version, text.len())
            .unwrap_or_else(|| text_hash(text));
        self.write(
            version,
            Label {
                node,
                seq,
                len: text.len(),
                hash,
            },
        );
    }

    /// Godot has nothing to undo at `version`.
    pub(crate) fn note_bottom(&mut self, version: u32) {
        self.bottom = Some(version);
    }

    /// Labels above `version` name texts Godot can no longer reach.
    pub(crate) fn truncate_above(&mut self, version: u32) {
        let Some(above) = version.checked_add(1) else {
            return;
        };
        self.labels.split_off(&above);
        if self.last_written.is_some_and(|v| v > version) {
            self.last_written = None;
        }
    }

    /// Godot's history and the undo tree were dropped: every label, the
    /// floor and the rest go. The counters and the cap stay.
    pub(crate) fn forget(&mut self) {
        let Self {
            labels,
            floor,
            last_written,
            bottom,
            unsure,
            kept,
            walk,
            cap: _,
            counters: _,
        } = self;
        *walk = None;
        labels.clear();
        *floor = None;
        *last_written = None;
        *bottom = None;
        *unsure = false;
        kept.clear();
    }

    /// The tree pruned these nodes.
    pub(crate) fn forget_nodes(&mut self, pruned: &[NodeId]) {
        if pruned.is_empty() || self.labels.is_empty() {
            return;
        }
        let mut gone = Vec::new();
        self.labels.retain(|_, label| {
            let pruned = pruned.contains(&label.node);
            if pruned {
                gone.push(label.seq);
            }
            !pruned
        });
        self.forget_kept(&gone);
    }

    /// `node`'s stored change was replaced by one that ends in `after`: a
    /// label that says the node holds another text goes.
    pub(crate) fn forget_overwritten(&mut self, node: NodeId, after: &str) {
        if !self.labels.values().any(|l| l.node == node) {
            return;
        }
        let hash = text_hash(after);
        let mut gone = Vec::new();
        self.labels.retain(|_, label| {
            let stale = label.node == node && (label.len != after.len() || label.hash != hash);
            if stale {
                gone.push(label.seq);
            }
            !stale
        });
        self.forget_kept(&gone);
    }

    fn forget_kept(&mut self, seqs: &[u64]) {
        if !self.kept.is_empty() {
            self.kept
                .retain(|kept, rest| !seqs.contains(kept) && !seqs.contains(rest));
        }
    }

    /// The label of `version` failed its check.
    pub(crate) fn drop_label(&mut self, version: u32) {
        self.labels.remove(&version);
        if self.last_written == Some(version) {
            self.last_written = None;
        }
    }

    /// A Vim undo or redo walked these nodes in the open entry.
    pub(crate) fn note_walk(&mut self, undo: bool, nodes: impl Iterator<Item = NodeId>) {
        self.walk = Some(Walk {
            undo,
            nodes: nodes.collect(),
            mixed: self.walk.is_some(),
        });
    }

    pub(crate) fn take_walk(&mut self) -> Option<Walk> {
        self.walk.take()
    }

    /// An undo walk lost a step or a panic was caught: no label is written
    /// until the tree and the text are known to agree again.
    pub(crate) fn mark_unsure(&mut self) {
        self.unsure = true;
        self.counters.label_unchecked += 1;
    }

    /// The current node was just recorded from the live text.
    pub(crate) fn clear_unsure(&mut self) {
        self.unsure = false;
    }

    #[cfg(test)]
    pub(crate) fn set_cap(&mut self, cap: usize) {
        self.cap = cap;
    }

    #[cfg(test)]
    pub(crate) fn versions(&self) -> Vec<u32> {
        self.labels.keys().copied().collect()
    }

    /// Put a split's relabelling in: the live version names the kept part,
    /// the dropped label goes and the rest takes the label it was given.
    #[cfg(test)]
    pub(crate) fn apply_relabel(
        &mut self,
        relabel: &Relabel,
        kept: (NodeId, u64),
        rest: (NodeId, u64),
        live: &str,
    ) {
        if let Some(dropped) = relabel.dropped {
            self.labels.remove(&dropped);
        }
        if let Some(label) = self.labels.get_mut(&relabel.rest) {
            label.node = rest.0;
            label.seq = rest.1;
        }
        self.labels.insert(
            relabel.kept,
            Label {
                node: kept.0,
                seq: kept.1,
                len: live.len(),
                hash: text_hash(live),
            },
        );
        self.kept.insert(kept.1, rest.1);
    }
}

/// How a split changes the labels. The kept part and the rest are the two
/// nodes the split makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Relabel {
    /// The live version: it names the kept part.
    pub(crate) kept: u32,
    /// The version whose label moves to the rest.
    pub(crate) rest: u32,
    /// A label that is dropped, not moved: the split node was a kept part
    /// itself, and its version becomes a partial redo.
    pub(crate) dropped: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nid(raw: u32) -> NodeId {
        NodeId::new(raw)
    }

    #[test]
    fn the_first_label_is_the_floor() {
        let mut journal = Journal::default();
        assert_eq!(journal.floor(), None);
        journal.write_text(7, nid(0), 0, "a");
        journal.write_text(9, nid(1), 1, "b");
        journal.write_text(3, nid(2), 2, "c");
        assert_eq!(journal.floor(), Some(7));
    }

    #[test]
    fn the_cap_drops_the_lowest_labels_first() {
        let mut journal = Journal::default();
        journal.set_cap(3);
        for v in 0..5 {
            journal.write_text(v, nid(v), u64::from(v), "t");
        }
        assert_eq!(journal.versions(), [2, 3, 4]);
        assert_eq!(journal.floor(), Some(0));
    }

    #[test]
    fn a_node_that_shares_the_version_takes_the_label_with_its_hash() {
        let mut journal = Journal::default();
        journal.write_text(1, nid(1), 1, "abc");
        let first = journal.label(1).expect("label");
        assert!(!journal.wants(1, nid(1), 1));
        assert!(journal.wants(1, nid(2), 2));
        // Another text would give another hash: the old one is kept.
        journal.write_text(1, nid(2), 2, "xyz");
        let second = journal.label(1).expect("label");
        assert_eq!((second.node, second.seq), (nid(2), 2));
        assert_eq!(second.hash, first.hash);
    }

    #[test]
    fn a_version_reached_again_is_hashed_again() {
        let mut journal = Journal::default();
        journal.write_text(1, nid(1), 1, "abc");
        journal.write_text(2, nid(2), 2, "abd");
        journal.write_text(1, nid(3), 3, "abc");
        assert!(journal.label(1).expect("label").same_text("abc"));
    }

    #[test]
    fn truncate_above_keeps_the_version_itself() {
        let mut journal = Journal::default();
        for v in [1, 2, 3] {
            journal.write_text(v, nid(v), u64::from(v), "t");
        }
        journal.truncate_above(2);
        assert_eq!(journal.versions(), [1, 2]);
        assert!(journal.wants(3, nid(3), 3));
    }

    #[test]
    fn forget_drops_labels_floor_and_unsure_and_keeps_the_counters() {
        let mut journal = Journal::default();
        journal.write_text(1, nid(1), 1, "abc");
        journal.note_bottom(1);
        journal.mark_unsure();
        journal.forget();
        assert!(journal.versions().is_empty());
        assert_eq!(journal.floor(), None);
        assert_eq!(journal.bottom(), None);
        assert!(!journal.is_unsure());
        assert_eq!(journal.counters.label_unchecked, 1);
    }

    #[test]
    fn an_overwritten_node_loses_only_labels_of_another_text() {
        let mut journal = Journal::default();
        journal.write_text(1, nid(1), 1, "abc");
        journal.write_text(2, nid(2), 2, "abd");
        journal.forget_overwritten(nid(1), "abc");
        assert_eq!(journal.versions(), [1, 2]);
        journal.forget_overwritten(nid(1), "abx");
        assert_eq!(journal.versions(), [2]);
    }

    #[test]
    fn below_and_above_skip_the_version_itself() {
        let mut journal = Journal::default();
        for v in [0, 4, 6] {
            journal.write_text(v, nid(v), u64::from(v), "t");
        }
        let versions = |labels: Vec<(u32, Label)>| -> Vec<u32> {
            labels.into_iter().map(|(v, _)| v).collect()
        };
        assert_eq!(versions(journal.below(6).collect()), [4, 0]);
        assert_eq!(versions(journal.above(0).collect()), [4, 6]);
        assert!(journal.below(0).next().is_none());
        assert!(journal.above(6).next().is_none());
        assert!(journal.above(u32::MAX).next().is_none());
    }
}
