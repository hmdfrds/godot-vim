//! The catch-up with Godot before every engine entry.
//!
//! godot-vim hears of Godot's own edits (completion, Godot's undo, Find and
//! Replace, reloads, keys it passed through) from deferred signals, so a key
//! that arrives in the same frame as such an edit would run on stale text.
//! [`begin_entry`] runs [`pull`] first, and every engine entry goes through
//! it: the [`Entry`] guard it returns is what reaches the engine.
//!
//! `pull` only observes Godot and records what it finds into the engine and
//! the undo store. It never opens a Godot edit action or complex operation.

use godot::classes::text_edit::SelectionMode as GodotSelectionMode;
use godot::classes::CodeEdit;
use godot::prelude::*;
use vim_core::document::Document;
use vim_core::effects::Effect;
use vim_core::execution::{ExternalEditKind, MultiCursorContext, VimHost, VimSession};
use vim_core::primitives::{Mode, NodeId, UndoCursorStrategy};
use vim_core::state::MultiCursorCommand;

use crate::bridge::codec::{self, LineIndex};
use crate::bridge::godot_host::GodotHost;
use crate::state::sync::{HostNote, HostSync, SyncRecord};

/// Godot's `TextEdit::SelectionMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectionMode {
    None,
    Shift,
    Pointer,
    Word,
    Line,
}

/// A caret's selection as Godot holds it: origin and caret, `(line, column)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GodotSelection {
    pub(crate) origin: (i32, i32),
    pub(crate) caret: (i32, i32),
    pub(crate) mode: SelectionMode,
}

/// What `pull` reads from the live editor.
pub(crate) trait SyncPort {
    fn version(&self) -> u32;
    fn saved_version(&self) -> u32;
    fn has_undo(&self) -> bool;
    fn has_redo(&self) -> bool;
    fn text(&self) -> String;
    fn caret(&self) -> (i32, i32);
    fn selection(&self) -> Option<GodotSelection>;
    /// The one write: an external edit collapses Godot's extra carets, as it
    /// collapses the engine's.
    fn remove_secondary_carets(&mut self);
}

/// The host side of the agreement: `GodotHost`, and `MockHost` under test.
pub(crate) trait SyncHost: VimHost + Document {
    type Port: SyncPort;

    fn port(&self) -> &Self::Port;
    fn port_mut(&mut self) -> &mut Self::Port;
    fn host_sync(&mut self) -> &mut HostSync;
    /// The attached buffer's record.
    fn sync_record(&mut self) -> &mut SyncRecord;
    fn has_pending_undo(&self) -> bool;
    fn clear_undo_store(&mut self);
    /// The version of the text cache, which is the agreed text.
    fn agreed_version(&self) -> u32;
    fn set_agreed_version(&mut self, version: u32);
    /// Make `text` at `version` the text cache.
    fn adopt_text(&mut self, text: String, version: u32);
    /// The engine-pass settings the host reads while applying effects.
    fn configure_pass(&mut self, mode: Mode, auto_pairs_active: bool, scrolloff: i32);
    /// Caret and viewport from the editor; the text is `pull`'s.
    fn refresh_view(&mut self);
    /// What the end of the pass compares against (completion follow).
    fn snapshot_pass_start(&mut self);
}

/// Why an entry or a pull runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    Key,
    Timeout,
    Escape,
    Caret,
    Attach,
    Signal,
    /// The buffer was reloaded on purpose (`:e!`).
    Reload,
}

/// Who made an edit `pull` found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditClass {
    Completion,
    GodotUndo,
    GodotRedo,
    GodotTyping,
    Reload,
    Other,
}

/// The vim-core kind each class is recorded as. Godot typing is classified
/// but recorded as today, so repeat and macros do not change yet.
pub(crate) fn kind_for(class: EditClass) -> ExternalEditKind {
    match class {
        EditClass::Completion => ExternalEditKind::Completion,
        EditClass::GodotUndo
        | EditClass::GodotRedo
        | EditClass::GodotTyping
        | EditClass::Reload
        | EditClass::Other => ExternalEditKind::HostNotified,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Edited {
    pub(crate) class: EditClass,
    pub(crate) old_version: u32,
    pub(crate) new_version: u32,
    /// Godot had no history left, so the engine's was cut too.
    pub(crate) fenced: bool,
}

/// Godot's saved version moved, or godot-vim tagged it itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SavePoint {
    pub(crate) saved_version: u32,
    pub(crate) self_tagged: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pulled {
    pub(crate) edit: Option<Edited>,
    pub(crate) save_point: Option<SavePoint>,
}

/// An open engine entry. The engine is reached through it; dropping it ends
/// the entry.
pub(crate) struct Entry<'a, H: SyncHost> {
    session: &'a mut VimSession<H>,
    nested: bool,
}

impl<H: SyncHost> std::ops::Deref for Entry<'_, H> {
    type Target = VimSession<H>;
    fn deref(&self) -> &Self::Target {
        self.session
    }
}

impl<H: SyncHost> std::ops::DerefMut for Entry<'_, H> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.session
    }
}

impl<H: SyncHost> Drop for Entry<'_, H> {
    fn drop(&mut self) {
        if self.nested {
            return;
        }
        end_compare(self.session);
        self.session.host_mut().host_sync().entry_open = false;
    }
}

/// Open an engine entry: catch up with Godot, then set the host up for the
/// pass. A nested call is a bug: it asserts in a debug build and does
/// nothing in a release one.
pub(crate) fn begin_entry<H: SyncHost>(
    session: &mut VimSession<H>,
    reason: Reason,
) -> Entry<'_, H> {
    let nested = std::mem::replace(&mut session.host_mut().host_sync().entry_open, true);
    debug_assert!(!nested, "begin_entry({reason:?}) inside an open entry");
    if nested {
        return Entry {
            session,
            nested: true,
        };
    }
    begin_compare(session);
    let pulled = pull(session, reason);
    // Godot's own undo and redo are acted on here: after `pull`, inside the
    // guard, before the engine sees the entry.
    if let Some(edit) = pulled.edit {
        if matches!(edit.class, EditClass::GodotUndo | EditClass::GodotRedo) {
            log::debug!(
                "begin_entry: {:?} {} -> {}",
                edit.class,
                edit.old_version,
                edit.new_version
            );
        }
    }
    let mode = session.engine().mode();
    let auto_pairs_active = session.engine().options().auto_pairs().is_some();
    let scrolloff = codec::usize_to_i32(session.engine().options().scrolloff());
    let host = session.host_mut();
    host.configure_pass(mode, auto_pairs_active, scrolloff);
    host.refresh_view();
    host.snapshot_pass_start();
    Entry {
        session,
        nested: false,
    }
}

/// The indent compare at the start of an entry.
fn begin_compare<H: SyncHost>(_session: &mut VimSession<H>) {}

/// The indent compare at the end of an entry.
fn end_compare<H: SyncHost>(_session: &mut VimSession<H>) {}

/// Godot's save point moved: Ctrl+S, autosave and Save All move only the
/// saved version (`text_edit.cpp` `tag_saved_version`).
fn save_point_step<H: SyncHost>(_session: &mut VimSession<H>, _point: SavePoint) {}

/// Bring the engine, the text cache and the undo store up to the live editor.
pub(crate) fn pull<H: SyncHost>(session: &mut VimSession<H>, reason: Reason) -> Pulled {
    let host = session.host_mut();
    host.host_sync().pulls += 1;
    let agreed = host.agreed_version();
    let version = host.port().version();
    let saved = host.port().saved_version();
    let record = host.sync_record();
    let self_tagged = std::mem::take(&mut record.self_tag_poke);
    let saved_moved = record.saved_version.is_some_and(|s| s != saved);
    record.saved_version = Some(saved);

    let save_point = (saved_moved || self_tagged).then_some(SavePoint {
        saved_version: saved,
        self_tagged,
    });
    if let Some(point) = save_point {
        save_point_step(session, point);
    }

    let edit = if version != agreed || saved_moved {
        text_step(session, reason, agreed, version)
    } else {
        None
    };
    Pulled { edit, save_point }
}

/// `pull` for the deferred `text_set` signal: note the version it saw, so the
/// change it reports is classified as a reload unless it was pulled already.
pub(crate) fn pull_text_set<H: SyncHost>(session: &mut VimSession<H>) -> Pulled {
    let host = session.host_mut();
    let version = host.port().version();
    host.sync_record().text_set_poke = Some(version);
    pull(session, Reason::Signal)
}

/// Note a key passed to Godot, which may edit the text before the next pull.
pub(crate) fn note_host_key<H: SyncHost>(
    session: &mut VimSession<H>,
    insert_like: bool,
    popup_open: bool,
) {
    let version = session.host().agreed_version();
    session.host_mut().sync_record().host_note = Some(HostNote {
        version,
        insert_like,
        popup_open,
    });
}

fn text_step<H: SyncHost>(
    session: &mut VimSession<H>,
    reason: Reason,
    agreed: u32,
    version: u32,
) -> Option<Edited> {
    let host = session.host_mut();
    let live = host.port().text();
    let record = host.sync_record();
    let note = record.host_note.take();
    // A poke whose change was already pulled (attach, `:e!`) never
    // classifies a later change.
    let poke = record.text_set_poke.take().filter(|p| *p > agreed);
    let max = record.max_version.max(agreed);
    record.max_version = max.max(version);

    if live == host.text() {
        host.set_agreed_version(version);
        return None;
    }

    let class = if reason == Reason::Reload || poke.is_some() {
        EditClass::Reload
    } else if version < agreed {
        EditClass::GodotUndo
    } else if version > agreed && version <= max {
        EditClass::GodotRedo
    } else {
        match note.filter(|n| n.version == agreed) {
            Some(n) if n.popup_open => EditClass::Completion,
            Some(n) if n.insert_like => EditClass::GodotTyping,
            _ => EditClass::Other,
        }
    };

    let tree_has_nodes = session
        .engine()
        .undo_tree()
        .node_info(NodeId::ROOT)
        .is_some_and(|root| root.child_count() > 0);
    let port = session.host().port();
    let fenced = !port.has_undo() && !port.has_redo() && tree_has_nodes;
    if fenced {
        fence(session, live, version);
    } else {
        reconcile(session, live, version, kind_for(class));
    }
    log::debug!("pull({reason:?}): {class:?} {agreed} -> {version} fenced={fenced}");
    Some(Edited {
        class,
        old_version: agreed,
        new_version: version,
        fenced,
    })
}

/// Record the change as one external edit.
fn reconcile<H: SyncHost>(
    session: &mut VimSession<H>,
    live: String,
    version: u32,
    kind: ExternalEditKind,
) {
    let old = session.host().text().to_owned();
    let cursor_byte = if session.engine().state().multi_cursor().is_active() {
        // The diff must cover every caret's site, not stop at the primary.
        usize::MAX
    } else {
        let (line, col) = session.host().port().caret();
        LineIndex::new(&live).line_col_to_byte(&live, line, col)
    };
    super::reconcile::reconcile_external_text_change(
        session.engine_mut(),
        &old,
        &live,
        cursor_byte,
        kind,
    );
    session.host_mut().adopt_text(live, version);
    sync_undo_nodes_after_external_edit(session, &old);
    collapse_carets(session);
}

/// Godot's history is gone (its `clear_undo_history`), so the engine's
/// nodes and the undo store, which describe older text, go too.
fn fence<H: SyncHost>(session: &mut VimSession<H>, live: String, version: u32) {
    let old = session.host().text().to_owned();
    let old_cursor = session.host().cursor_offset();
    if !session.engine().mode().is_normal() {
        session.engine_mut().emergency_reset();
    }
    // Marks and the jumplist follow the diff; the old cursor gives it a
    // better anchor than Godot's reset caret.
    super::reconcile::reconcile_external_text_change(
        session.engine_mut(),
        &old,
        &live,
        old_cursor,
        ExternalEditKind::HostNotified,
    );
    let engine = session.engine_mut();
    engine.changelist_mut().clear();
    engine.undo_tree_mut().fence();
    let _ = engine.take_last_force_committed_node();
    let _ = engine.take_last_external_edit_node();
    engine.set_shadow_text(&live);
    let host = session.host_mut();
    host.clear_undo_store();
    host.adopt_text(live, version);
    collapse_carets(session);
}

/// An external edit moves only the primary caret, so extra carets go.
fn collapse_carets<H: SyncHost>(session: &mut VimSession<H>) {
    if !session.engine().state().multi_cursor().is_active() {
        return;
    }
    let text = session.host().text().to_owned();
    let ctx = MultiCursorContext {
        text: &text,
        search_pattern: None,
        line_count: 0,
    };
    let _ = session
        .engine_mut()
        .execute_multi_cursor(&MultiCursorCommand::ClearSecondary, &ctx);
    session.host_mut().port_mut().remove_secondary_carets();
}

/// Record the undo nodes the engine made while reconciling an external edit
/// (a force-committed Insert group, the external-edit node). Runs after
/// every reconcile, with the text cache already holding the new text.
pub(crate) fn sync_undo_nodes_after_external_edit<H: SyncHost>(
    session: &mut VimSession<H>,
    pre_edit_text: &str,
) {
    let fc_node = session.engine_mut().take_last_force_committed_node();
    let ext_node = session.engine_mut().take_last_external_edit_node();
    if let Some(fc_id) = fc_node {
        if session.host().has_pending_undo() {
            session.host_mut().apply_effects(&[Effect::EndUndoGroup {
                node_id: Some(fc_id),
            }]);
        }
    }
    if let Some(ext_id) = ext_node {
        let host = session.host_mut();
        host.host_sync().drift.reconciling = true;
        host.record_internal_undo_node(ext_id, pre_edit_text);
        host.host_sync().drift.reconciling = false;
    }
    if fc_node.is_some() && session.engine().mode().is_insert() {
        session.host_mut().apply_effects(&[Effect::BeginUndoGroup {
            cursor_strategy: UndoCursorStrategy::FirstEdit,
        }]);
    }

    #[cfg(debug_assertions)]
    if let Some(shadow_text) = session.engine().shadow_text() {
        debug_assert_eq!(
            shadow_text,
            session.host().text(),
            "shadow document out of sync after undo node sync"
        );
    }
}

impl SyncPort for Gd<CodeEdit> {
    fn version(&self) -> u32 {
        let editor: &CodeEdit = self;
        editor.get_version()
    }

    fn saved_version(&self) -> u32 {
        let editor: &CodeEdit = self;
        editor.get_saved_version()
    }

    fn has_undo(&self) -> bool {
        let editor: &CodeEdit = self;
        editor.has_undo()
    }

    fn has_redo(&self) -> bool {
        let editor: &CodeEdit = self;
        editor.has_redo()
    }

    fn text(&self) -> String {
        self.get_text().to_string()
    }

    fn caret(&self) -> (i32, i32) {
        (self.get_caret_line(), self.get_caret_column())
    }

    fn selection(&self) -> Option<GodotSelection> {
        if !self.has_selection() {
            return None;
        }
        let mode = match self.get_selection_mode() {
            GodotSelectionMode::SHIFT => SelectionMode::Shift,
            GodotSelectionMode::POINTER => SelectionMode::Pointer,
            GodotSelectionMode::WORD => SelectionMode::Word,
            GodotSelectionMode::LINE => SelectionMode::Line,
            _ => SelectionMode::None,
        };
        Some(GodotSelection {
            origin: (
                self.get_selection_origin_line(),
                self.get_selection_origin_column(),
            ),
            caret: (self.get_caret_line(), self.get_caret_column()),
            mode,
        })
    }

    fn remove_secondary_carets(&mut self) {
        let editor: &mut CodeEdit = self;
        editor.remove_secondary_carets();
    }
}

impl SyncHost for GodotHost {
    type Port = Gd<CodeEdit>;

    fn port(&self) -> &Self::Port {
        self.editor()
    }

    fn port_mut(&mut self) -> &mut Self::Port {
        self.editor_mut()
    }

    fn host_sync(&mut self) -> &mut HostSync {
        self.host_sync_mut()
    }

    fn sync_record(&mut self) -> &mut SyncRecord {
        let editor_id = self.editor_id();
        self.state_mut().buffer(editor_id).sync_mut()
    }

    fn has_pending_undo(&self) -> bool {
        self.state()
            .buffer_ref(self.editor_id())
            .is_some_and(|b| b.undo_store().has_pending())
    }

    fn clear_undo_store(&mut self) {
        let editor_id = self.editor_id();
        self.state_mut().buffer(editor_id).undo_store_mut().clear();
    }

    fn agreed_version(&self) -> u32 {
        self.cached_version()
    }

    fn set_agreed_version(&mut self, version: u32) {
        self.set_cached_version(version);
    }

    fn adopt_text(&mut self, text: String, version: u32) {
        self.adopt_text_cache(text, version);
    }

    fn configure_pass(&mut self, mode: Mode, auto_pairs_active: bool, scrolloff: i32) {
        self.set_auto_brace_eligible(mode.is_insert());
        self.set_engine_auto_pairs_active(auto_pairs_active);
        self.set_scrolloff(scrolloff);
        self.set_current_mode(mode);
    }

    fn refresh_view(&mut self) {
        self.refresh_from_editor();
    }

    fn snapshot_pass_start(&mut self) {
        self.take_pass_start();
    }
}
