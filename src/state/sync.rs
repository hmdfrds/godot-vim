//! What the catch-up with Godot (`controller::sync`) keeps between entries:
//! per buffer in [`SyncRecord`], per attached editor in [`HostSync`].

/// A key godot-vim passed to Godot, noted so the edit it makes can be told
/// apart from other edits when it is pulled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HostNote {
    /// The agreed version when the key went to Godot.
    pub(crate) version: u32,
    pub(crate) insert_like: bool,
    pub(crate) popup_open: bool,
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
    /// Set when godot-vim tagged the buffer saved itself, so the save-point
    /// step can tell that save from Godot's.
    pub(crate) self_tag_poke: bool,
    pub(crate) host_note: Option<HostNote>,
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

/// Per attached editor.
#[derive(Debug, Default)]
pub(crate) struct HostSync {
    /// An entry guard is open.
    pub(crate) entry_open: bool,
    pub(crate) drift: DriftCounter,
    /// Pulls run, for tests and logs.
    pub(crate) pulls: u64,
}
