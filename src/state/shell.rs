//! Top-level shell state container: per-buffer state keyed by Godot
//! `InstanceId`, global state, and transient UI data (substitute preview,
//! highlight yank).

use std::collections::HashMap;

use godot::prelude::InstanceId;
use vim_core::primitives::CursorStyle;

use super::buffer::BufferState;
use super::globals::GlobalState;
use crate::controller::indent::Indent;
use crate::types::{HighlightYank, MatchRange};

/// Top-level shell state. Keyed by Godot `InstanceId` rather than an abstract
/// buffer ID -- couples us to Godot's type system, but `InstanceId` is a
/// lightweight `Copy` type and avoids an extra ID-mapping indirection.
#[derive(Debug)]
pub(crate) struct ShellState {
    buffers: HashMap<InstanceId, BufferState>,
    globals: GlobalState,
    /// Transient per-dispatch-cycle data consumed by the controller to update
    /// the UI overlay. `Some(vec![])` = "clear preview"; `None` = "no change".
    substitute_preview: Option<Vec<MatchRange>>,
    /// Transient per-dispatch-cycle yank highlight, consumed by the controller.
    highlight_yank: Option<HighlightYank>,
    /// Current cursor style from the engine's `SetCursorStyle` effect.
    cursor_style: CursorStyle,
    /// Godot's indent as last written into the engine.
    synced_indent: Option<Indent>,
    typist: crate::controller::typist::TypistSwitch,
    godot_undo: crate::controller::undo_route::GodotUndoSwitch,
    undo_clock: super::undo_clock::UndoClock,
    trace: crate::controller::trace::Trace,
}

impl Default for ShellState {
    fn default() -> Self {
        Self {
            buffers: HashMap::default(),
            globals: GlobalState::default(),
            substitute_preview: None,
            highlight_yank: None,
            cursor_style: CursorStyle {
                shape: vim_core::primitives::CursorShape::Block,
                blink: false,
            },
            synced_indent: None,
            typist: crate::controller::typist::TypistSwitch::default(),
            godot_undo: crate::controller::undo_route::GodotUndoSwitch::default(),
            undo_clock: super::undo_clock::UndoClock::default(),
            trace: crate::controller::trace::Trace::default(),
        }
    }
}

impl ShellState {
    /// Who types Insert mode, for the next Insert entry.
    pub(crate) fn typist(&self) -> crate::controller::typist::TypistSwitch {
        self.typist
    }

    pub(crate) fn typist_mut(&mut self) -> &mut crate::controller::typist::TypistSwitch {
        &mut self.typist
    }

    /// What Godot's own undo and redo do, from the next pull.
    pub(crate) fn godot_undo(&self) -> crate::controller::undo_route::GodotUndoSwitch {
        self.godot_undo
    }

    pub(crate) fn godot_undo_mut(&mut self) -> &mut crate::controller::undo_route::GodotUndoSwitch {
        &mut self.godot_undo
    }

    /// The time of undo nodes, one for all buffers.
    pub(crate) fn undo_clock_mut(&mut self) -> &mut super::undo_clock::UndoClock {
        &mut self.undo_clock
    }

    /// `:vimdebug trace`'s ring, kept across tab switches.
    pub(crate) fn trace_mut(&mut self) -> &mut crate::controller::trace::Trace {
        &mut self.trace
    }

    pub(crate) fn buffer(&mut self, id: InstanceId) -> &mut BufferState {
        self.buffers.entry(id).or_default()
    }

    /// Unlike `buffer()`, does not insert a default entry for unknown IDs.
    #[must_use]
    pub(crate) fn buffer_ref(&self, id: InstanceId) -> Option<&BufferState> {
        self.buffers.get(&id)
    }

    /// Every engine state saved by a buffer leave, for a change that must
    /// reach buffers the engine is not holding right now.
    pub(crate) fn saved_engine_states_mut(
        &mut self,
    ) -> impl Iterator<Item = &mut vim_core::execution::BufferLocalState> {
        self.buffers
            .values_mut()
            .filter_map(BufferState::engine_state_mut)
    }

    /// Drop every left editor's own `number` and `relativenumber`.
    pub(crate) fn forget_line_numbers(&mut self) {
        for buffer in self.buffers.values_mut() {
            buffer.set_line_numbers(vim_core::primitives::OptionOverrides::default());
        }
    }

    /// Evict buffer entries whose `InstanceId` is no longer valid (e.g.
    /// editor tab closed). Returns removed IDs for downstream cleanup
    /// (global marks, etc.). Predicate-based so this module stays free
    /// of direct Godot API calls.
    pub(crate) fn sweep_invalid_buffers(
        &mut self,
        is_valid: impl Fn(InstanceId) -> bool,
    ) -> Vec<InstanceId> {
        let mut removed = Vec::new();
        self.buffers.retain(|&id, _| {
            if is_valid(id) {
                true
            } else {
                removed.push(id);
                false
            }
        });
        removed
    }

    #[must_use]
    pub(crate) fn globals(&self) -> &GlobalState {
        &self.globals
    }

    pub(crate) fn globals_mut(&mut self) -> &mut GlobalState {
        &mut self.globals
    }

    pub(crate) fn synced_indent(&self) -> Option<Indent> {
        self.synced_indent
    }

    pub(crate) fn set_synced_indent(&mut self, indent: Option<Indent>) {
        self.synced_indent = indent;
    }

    // ── Substitute preview ─────────────────────────────────────────────

    pub(crate) fn set_substitute_preview(&mut self, positions: Vec<MatchRange>) {
        self.substitute_preview = Some(positions);
    }

    /// `Some(vec![])` signals "clear existing highlights" to the controller.
    pub(crate) fn clear_substitute_preview(&mut self) {
        self.substitute_preview = Some(Vec::new());
    }

    pub(crate) fn take_substitute_preview(&mut self) -> Option<Vec<MatchRange>> {
        self.substitute_preview.take()
    }

    // ── Highlight yank ─────────────────────────────────────────────────

    pub(crate) fn set_highlight_yank(&mut self, yank: HighlightYank) {
        self.highlight_yank = Some(yank);
    }

    pub(crate) fn take_highlight_yank(&mut self) -> Option<HighlightYank> {
        self.highlight_yank.take()
    }

    // ── Cursor style ──────────────────────────────────────────────────

    #[must_use]
    pub(crate) fn cursor_style(&self) -> CursorStyle {
        self.cursor_style
    }

    pub(crate) fn set_cursor_style(&mut self, style: CursorStyle) {
        self.cursor_style = style;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_id(n: i64) -> InstanceId {
        InstanceId::from_i64(n)
    }

    #[test]
    fn buffer_creates_on_first_access() {
        let mut state = ShellState::default();
        let id = test_id(1);
        let buf = state.buffer(id);
        assert!(buf.visual().is_none());
    }

    #[test]
    fn buffer_returns_same_instance() {
        let mut state = ShellState::default();
        let id = test_id(1);
        assert!(state.buffer(id).visual().is_none());
        assert!(state.buffer(id).visual().is_none());
    }

    #[test]
    fn globals_accessors() {
        let mut state = ShellState::default();
        state.globals_mut().set_message("hello");
        assert_eq!(state.globals().message_status().text(), Some("hello"));
    }

    #[test]
    fn default_is_empty() {
        let state = ShellState::default();
        assert!(state.globals().message_status().text().is_none());
    }

    #[test]
    fn sweep_all_valid_removes_nothing() {
        let mut state = ShellState::default();
        let _b1 = state.buffer(test_id(1));
        let _b2 = state.buffer(test_id(2));
        let removed = state.sweep_invalid_buffers(|_| true);
        assert!(removed.is_empty());
        assert!(state.buffer_ref(test_id(1)).is_some());
        assert!(state.buffer_ref(test_id(2)).is_some());
    }

    #[test]
    fn sweep_all_invalid_removes_everything() {
        let mut state = ShellState::default();
        state.buffer(test_id(1));
        state.buffer(test_id(2));
        state.buffer(test_id(3));
        let mut removed = state.sweep_invalid_buffers(|_| false);
        removed.sort_by_key(|id| id.to_i64());
        assert_eq!(removed.len(), 3);
        assert!(state.buffer_ref(test_id(1)).is_none());
        assert!(state.buffer_ref(test_id(2)).is_none());
        assert!(state.buffer_ref(test_id(3)).is_none());
    }

    #[test]
    fn sweep_mixed_removes_only_invalid() {
        let mut state = ShellState::default();
        let _b1 = state.buffer(test_id(1));
        let _b2 = state.buffer(test_id(2));
        let _b3 = state.buffer(test_id(3));
        // Only id=2 is "invalid"
        let removed = state.sweep_invalid_buffers(|id| id != test_id(2));
        assert_eq!(removed, vec![test_id(2)]);
        assert!(state.buffer_ref(test_id(1)).is_some());
        assert!(state.buffer_ref(test_id(2)).is_none());
        assert!(state.buffer_ref(test_id(3)).is_some());
    }

    #[test]
    fn sweep_empty_map_is_noop() {
        let mut state = ShellState::default();
        let removed = state.sweep_invalid_buffers(|_| false);
        assert!(removed.is_empty());
    }
}
