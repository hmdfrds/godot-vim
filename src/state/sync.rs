//! What the catch-up with Godot (`controller::sync`) keeps between entries:
//! per buffer in [`SyncRecord`], per attached editor in [`HostSync`].

use crate::controller::sync::SelectionMode;

/// A key godot-vim passed to Godot, noted so the edit it makes can be told
/// apart from other edits when it is pulled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HostNote {
    /// The agreed version when the key went to Godot.
    pub(crate) version: u32,
    pub(crate) insert_like: bool,
    pub(crate) popup_open: bool,
    /// Counts the keys noted on this editor, for the trace.
    pub(crate) seq: u64,
    /// The key and its class when Godot types it for Insert mode
    /// (`KeyRoute::HostTypes`); `None` for a key passed to Godot untouched.
    pub(crate) typed: Option<NotedKey>,
    /// Godot's caret when the key went to it.
    pub(crate) caret: (i32, i32),
    /// Godot's selection the key types over, as (origin, caret).
    pub(crate) selection: Option<((i32, i32), (i32, i32))>,
}

/// A key Godot types in Insert mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NotedKey {
    pub(crate) key: vim_core::keymap::KeyEvent,
    pub(crate) class: crate::controller::route::HostKeyClass,
}

/// One buffer's side of the agreement with Godot.
#[derive(Debug, Default)]
pub(crate) struct SyncRecord {
    /// The agreed text and its version while the buffer is not attached.
    /// Attached, the host's text cache is the agreed text.
    pub(crate) parked: Option<(String, u32)>,
    /// The highest version this buffer has agreed on. Godot gives every new
    /// edit a version above all earlier ones; undo and redo return to older
    /// ones (`text_edit.cpp` `_push_current_op`, `undo`, `redo`).
    pub(crate) max_version: u32,
    /// Godot's saved version at the last pull, `None` before the first.
    pub(crate) saved_version: Option<u32>,
    /// Set by the deferred `text_set` handler: the version when it ran.
    pub(crate) text_set_poke: Option<u32>,
    /// The version godot-vim tagged saved itself (`:q!`, `:e!`, `u` back to
    /// the saved text), so the next pull does not count it as a save. A save
    /// of another version since then counts. Consumed by every pull.
    pub(crate) self_tag_poke: Option<u32>,
    /// A save seen while an undo group was open: the version it saved, to
    /// mark once the group is sealed if nothing was typed since.
    pub(crate) save_unmarked: Option<u32>,
    pub(crate) host_note: Option<HostNote>,
    /// The undo node and text of the last write, `None` when no node holds it.
    pub(crate) saved_point: Option<SavedPoint>,
    /// A Vim undo command moved the tree in this entry (set by dispatch).
    pub(crate) undo_landed: bool,
    /// Which undo node holds each Godot version's text.
    pub(crate) journal: super::undo_journal::Journal,
}

/// Where the buffer equals what was last written: Vim's `UH_CHANGED`
/// (`undo.c` `u_unchanged`, `u_undoredo`). Only the last write counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SavedPoint {
    pub(crate) seqs: smallvec::SmallVec<[u64; 2]>,
    pub(crate) len: usize,
    pub(crate) hash: u64,
}

impl SavedPoint {
    pub(crate) fn new(seq: u64, text: &str) -> Self {
        Self {
            seqs: smallvec::smallvec![seq],
            len: text.len(),
            hash: text_hash(text),
        }
    }

    /// The text and the node of a version that was saved.
    pub(crate) fn of_label(label: &super::undo_journal::Label) -> Self {
        Self {
            seqs: smallvec::smallvec![label.seq],
            len: label.len,
            hash: label.hash,
        }
    }

    /// The last write's text when no node holds it.
    pub(crate) fn of_no_node(text: &str) -> Self {
        Self {
            seqs: smallvec::SmallVec::new(),
            ..Self::new(0, text)
        }
    }

    pub(crate) fn same_text(&self, text: &str) -> bool {
        self.len == text.len() && self.hash == text_hash(text)
    }
}

pub(crate) fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Undo nodes vim-core recorded for an edit nobody reconciled first: its
/// drift gate found the host text moved under it.
#[derive(Debug, Default)]
pub(crate) struct DriftCounter {
    /// Set while godot-vim records its own reconcile node, which is no drift.
    pub(crate) reconciling: bool,
    pub(crate) drift_nodes: u64,
}

impl DriftCounter {
    /// Count one `record_internal_undo_node`. `true` the first time the count
    /// leaves zero, when the host warns once.
    pub(crate) fn record(&mut self) -> bool {
        if self.reconciling {
            return false;
        }
        self.drift_nodes += 1;
        self.drift_nodes == 1
    }
}

/// Where a left-button gesture is. Open from the press until the first
/// caret step after the release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum GestureState {
    #[default]
    Idle,
    Pressed,
    Dragging,
    Released,
}

/// One left-button gesture on the attached editor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PointerGesture {
    pub(crate) state: GestureState,
    /// The last selection mode Godot reported at a motion or the release
    /// (never at the press, which reads the previous gesture's on 4.5).
    pub(crate) mode: Option<SelectionMode>,
    /// This gesture already took Normal into Visual.
    pub(crate) entered_visual: bool,
    /// The last selection Godot made for this gesture, as (origin, caret),
    /// and what godot-vim drew for it: reading back its own drawing would
    /// move a backward anchor, whose drawing ends a character later.
    pub(crate) seen: Option<((i32, i32), (i32, i32))>,
    pub(crate) drawn: Option<((i32, i32), (i32, i32))>,
}

impl PointerGesture {
    pub(crate) fn pressed() -> Self {
        Self {
            state: GestureState::Pressed,
            ..Self::default()
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.state != GestureState::Idle
    }

    /// The button is down.
    pub(crate) fn is_held(&self) -> bool {
        matches!(self.state, GestureState::Pressed | GestureState::Dragging)
    }

    pub(crate) fn record(&mut self, mode: SelectionMode) {
        if mode != SelectionMode::None {
            self.mode = Some(mode);
        }
    }
}

/// Per attached editor.
#[derive(Debug, Default)]
pub(crate) struct HostSync {
    /// An entry guard is open.
    pub(crate) entry_open: bool,
    pub(crate) drift: DriftCounter,
    /// Pulls run, for tests and logs.
    pub(crate) pulls: u64,
    pub(crate) gesture: PointerGesture,
    /// Godot's version when the open entry's pull ended.
    pub(crate) pass_version: u32,
    /// The pointer or Godot moved Visual's selection, not a key: the view
    /// follows without `'scrolloff'`, as Vim's does while the mouse drags
    /// (`move.c` `cursor_correct`, `mouse_dragging`).
    pub(crate) pointer_view: bool,
    /// Keys noted so far, for [`HostNote::seq`].
    pub(crate) noted_keys: u64,
    /// Godot's caret and selection as the last entry left them: a
    /// `caret_changed` that finds them so is godot-vim's own move.
    pub(crate) agreed_view: Option<AgreedView>,
    /// Since the last edit a pull took: an IME composition ran, the editor
    /// lost focus, the popup was open. An unnoted edit at the caret after
    /// one of them is typing.
    pub(crate) ime_seen: bool,
    pub(crate) focus_lost: bool,
    pub(crate) popup_seen: bool,
    /// Where the engine last put the caret in the open entry, read back
    /// when the entry ends.
    pub(crate) cursor_written: Option<usize>,
    /// Read-backs that found Godot's caret elsewhere, for tests and logs.
    pub(crate) read_backs: u64,
    /// A pull took an edit or a move Godot typed in Insert or Replace: the
    /// view follows the caret once.
    pub(crate) follow: bool,
}

impl HostSync {
    /// The `'scrolloff'` effects keep now: none while `pointer_view`.
    pub(crate) fn effect_scrolloff(&self, scrolloff: i32) -> i32 {
        if self.pointer_view {
            0
        } else {
            scrolloff
        }
    }
}

/// Godot's caret and selection (origin, caret), as read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AgreedView {
    pub(crate) caret: (i32, i32),
    pub(crate) selection: Option<((i32, i32), (i32, i32))>,
}
