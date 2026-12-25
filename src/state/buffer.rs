//! Per-buffer persistent state: canonical visual selection, engine-side
//! per-buffer state, and undo store.

use vim_core::execution::BufferLocalState;
use vim_core::primitives::{NodeId, Offset, OptionOverrides};

use crate::types::CharLineCol;

use super::undo_store::UndoStore;

/// Shell-owned visual selection state, set and cleared atomically during
/// effect dispatch where `final_text` is already available.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VisualSelectionState {
    pub(crate) anchor: Offset,
    pub(crate) head: Offset,
    /// Pre-computed during effect dispatch to avoid an extra `get_text()`
    /// FFI round-trip in `ui_snapshot()`.
    pub(crate) head_pos: CharLineCol,
    /// Pre-computed anchor position, used by the block visual overlay.
    pub(crate) anchor_pos: CharLineCol,
}

#[derive(Debug)]
pub(crate) struct BufferState {
    /// Shell-owned selection truth. We cannot read selection state back from
    /// Godot's `select()` API because it loses collapsed selections, corrupts
    /// line-mode selections when `SetCursor` fires, and cannot represent
    /// block-mode anchor/head spanning multiple lines.
    visual: Option<VisualSelectionState>,

    /// Engine-side per-buffer state (marks, changelist, last_visual, sticky_column,
    /// buffer_overrides, buffer_mappings, exchange). Saved by `on_buffer_leave`,
    /// restored by `on_buffer_enter`. `None` for buffers not yet visited.
    engine_state: Option<BufferLocalState>,

    undo_store: UndoStore,

    /// Godot's carets as the last pass left them, in Godot's order. Empty for
    /// one caret.
    carets: Vec<CharLineCol>,
    /// Which of `carets` is the engine's primary cursor.
    primary_caret: usize,

    /// Cursor positions (line, col, byte_offset) saved by SaveSelections effect,
    /// restored by RestoreSelections.
    saved_selections: Option<Vec<(usize, usize, usize)>>,

    /// What the filetype setup last applied to this buffer's options, so it
    /// runs once and can be undone. `None` until the first attach.
    ftplugin: Option<crate::ftplugin::runtime::Applied>,

    /// The last `res://` path detection read for this buffer. The script
    /// list hides a file its filter does not match, so a later attach may
    /// read no path; detection then falls back to this one.
    file_path: Option<String>,

    /// The agreed text, the highest version seen and the pokes `pull` reads.
    sync: super::sync::SyncRecord,

    /// This editor's own `number` and `relativenumber`, taken from the
    /// window when it was left. Empty means the default.
    line_numbers: OptionOverrides,
}

impl Default for BufferState {
    fn default() -> Self {
        Self {
            visual: None,
            engine_state: None,
            undo_store: UndoStore::new(),
            carets: Vec::new(),
            primary_caret: 0,
            saved_selections: None,
            ftplugin: None,
            file_path: None,
            sync: super::sync::SyncRecord::default(),
            line_numbers: OptionOverrides::default(),
        }
    }
}

impl BufferState {
    // ── Accessors ────────────────────────────────────────────────────

    #[must_use]
    pub(crate) fn visual(&self) -> Option<&VisualSelectionState> {
        self.visual.as_ref()
    }

    pub(crate) fn set_engine_state(&mut self, state: BufferLocalState) {
        self.engine_state = Some(state);
    }

    pub(crate) fn take_engine_state(&mut self) -> Option<BufferLocalState> {
        self.engine_state.take()
    }

    #[must_use]
    pub(crate) fn ftplugin(&self) -> Option<&crate::ftplugin::runtime::Applied> {
        self.ftplugin.as_ref()
    }

    pub(crate) fn set_ftplugin(&mut self, applied: crate::ftplugin::runtime::Applied) {
        self.ftplugin = Some(applied);
    }

    #[must_use]
    pub(crate) fn file_path(&self) -> Option<&str> {
        self.file_path.as_deref()
    }

    pub(crate) fn set_file_path(&mut self, path: String) {
        self.file_path = Some(path);
    }

    pub(crate) fn set_line_numbers(&mut self, values: OptionOverrides) {
        self.line_numbers = values;
    }

    pub(crate) fn take_line_numbers(&mut self) -> OptionOverrides {
        std::mem::take(&mut self.line_numbers)
    }

    /// The engine state saved when this buffer was left, if any.
    pub(crate) fn engine_state_mut(&mut self) -> Option<&mut BufferLocalState> {
        self.engine_state.as_mut()
    }

    pub(crate) fn sync_mut(&mut self) -> &mut super::sync::SyncRecord {
        &mut self.sync
    }

    pub(crate) fn undo_store(&self) -> &UndoStore {
        &self.undo_store
    }

    pub(crate) fn undo_store_mut(&mut self) -> &mut UndoStore {
        &mut self.undo_store
    }

    pub(crate) fn sync(&self) -> &super::sync::SyncRecord {
        &self.sync
    }

    /// `UndoStore::end_group`; a node whose change was replaced by one that
    /// ends in another text loses its labels.
    pub(crate) fn end_undo_group(&mut self, node_id: NodeId, text_after: &str) {
        if self.undo_store.end_group(node_id, text_after) {
            self.sync.journal.forget_overwritten(node_id, text_after);
        }
    }

    /// `UndoStore::record`, with the same rule for a replaced change.
    pub(crate) fn record_undo_node(&mut self, node_id: NodeId, before: &str, after: &str) {
        if self.undo_store.record(node_id, before, after) {
            self.sync.journal.forget_overwritten(node_id, after);
        }
    }

    /// The undo tree and the text may disagree from here on: nothing the
    /// entry recorded before counts as holding the text.
    pub(crate) fn mark_undo_unsure(&mut self) {
        self.sync.journal.mark_unsure();
        self.undo_store.forget_recorded();
    }

    /// An entry begins: what the store recorded and the undo walk noted
    /// before are not this entry's.
    pub(crate) fn begin_undo_entry(&mut self) {
        self.undo_store.forget_recorded();
        let _ = self.sync.journal.take_walk();
    }

    /// The end of an entry: the store and the journal follow the tree.
    pub(crate) fn finish_undo_entry(
        &mut self,
        pruned: &[NodeId],
        node_sequence: impl Fn(NodeId) -> Option<u64>,
    ) {
        self.undo_store.finish_entry(pruned, node_sequence);
        self.sync.journal.forget_nodes(pruned);
    }

    // ── Multi-cursor tracking ─────────────────────────────────────────

    #[must_use]
    pub(crate) fn carets(&self) -> &[CharLineCol] {
        &self.carets
    }

    #[must_use]
    pub(crate) const fn primary_caret(&self) -> usize {
        self.primary_caret
    }

    /// One caret is kept as none.
    pub(crate) fn set_carets(&mut self, carets: Vec<CharLineCol>, primary: usize) {
        self.primary_caret = primary;
        self.carets = if carets.len() > 1 { carets } else { Vec::new() };
    }

    #[must_use]
    pub(crate) fn saved_selections(&self) -> Option<&[(usize, usize, usize)]> {
        self.saved_selections.as_deref()
    }

    pub(crate) fn save_selections(&mut self, positions: Vec<(usize, usize, usize)>) {
        self.saved_selections = Some(positions);
    }

    pub(crate) fn clear_saved_selections(&mut self) {
        self.saved_selections = None;
    }

    // ── Mutation ─────────────────────────────────────────────────────

    pub(crate) fn update_visual_selection(
        &mut self,
        anchor: Offset,
        head: Offset,
        head_pos: CharLineCol,
        anchor_pos: CharLineCol,
    ) {
        self.visual = Some(VisualSelectionState {
            anchor,
            head,
            head_pos,
            anchor_pos,
        });
    }

    pub(crate) fn clear_visual_selection(&mut self) {
        self.visual = None;
    }
}
