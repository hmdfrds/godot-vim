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
use vim_core::execution::{
    ExternalEdit, ExternalEditKind, HostCursorCause, MultiCursorContext, VimHost, VimSession,
};
use vim_core::keymap::KeyEvent;
use vim_core::primitives::{Mode, NodeId, Offset, Range, UndoCursorStrategy};
use vim_core::state::MultiCursorCommand;

use super::indent::{self, Indent};
use crate::bridge::code_edit_ext::CodeEditExt;
use crate::bridge::codec::{self, LineIndex};
use crate::bridge::godot_host::GodotHost;
use crate::bridge::port::TextEditorPort;
use crate::multi_cursor::sync::import_carets;
use crate::state::buffer::BufferState;
use crate::state::sync::{AgreedView, HostNote, HostSync, NotedKey, SavedPoint, SyncRecord};
use crate::state::ShellState;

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
    /// An external edit collapses Godot's extra carets, as it collapses the
    /// engine's.
    fn remove_secondary_carets(&mut self);
    /// The view writes: where the caret and Godot's own selection end up.
    fn select(&mut self, origin: (i32, i32), caret: (i32, i32));
    fn deselect(&mut self);
    fn set_caret(&mut self, caret: (i32, i32));
    /// The left mouse button is down now, wherever its press went.
    fn left_button_held(&self) -> bool;
    /// `TextEdit::tag_saved_version`: the live version reads saved.
    fn tag_saved_version(&mut self);
    /// Godot's indent for this editor.
    fn indent(&self) -> Indent;
    /// The completion popup is open.
    fn popup_open(&self) -> bool;
    /// A completion popup opened since the last call, maybe closed again.
    fn take_popup_opened(&mut self) -> bool;
}

/// The host side of the agreement: `GodotHost`, and `MockHost` under test.
pub(crate) trait SyncHost: VimHost + Document {
    type Port: SyncPort;

    fn port(&self) -> &Self::Port;
    fn port_mut(&mut self) -> &mut Self::Port;
    fn host_sync(&mut self) -> &mut HostSync;
    /// The attached buffer's record.
    fn sync_record(&mut self) -> &mut SyncRecord;
    /// The attached buffer's state, `None` before anything was kept in it.
    fn buffer_state(&self) -> Option<&crate::state::buffer::BufferState>;
    fn has_pending_undo(&self) -> bool;
    fn clear_undo_store(&mut self);
    /// Keep the change of a node the engine made outside the effects.
    fn record_undo_node(&mut self, node: NodeId, before: &str, after: &str);
    /// An entry begins: nothing the undo store recorded before is this
    /// entry's, and no undo walk is.
    fn begin_undo_entry(&mut self);
    /// The system's time, read nowhere else: the Unix second.
    fn unix_time(&self) -> u64;
    /// Seconds since local midnight.
    fn time_of_day(&self) -> u64;
    /// The version of the text cache, which is the agreed text.
    fn agreed_version(&self) -> u32;
    fn set_agreed_version(&mut self, version: u32);
    /// Make `text` at `version` the text cache.
    fn adopt_text(&mut self, text: String, version: u32);
    /// The engine-pass settings the host reads while applying effects.
    fn configure_pass(&mut self, mode: Mode, scrolloff: i32);
    /// Caret and viewport from the editor; the text is `pull`'s.
    fn refresh_view(&mut self);
    /// What the end of the pass compares against (completion follow).
    fn snapshot_pass_start(&mut self);
    fn shell_state(&mut self) -> &mut ShellState;
    /// Put `text` into the resource that holds the tab's edits, as `:q!`
    /// does (`file::write_resource`).
    fn write_resource(&mut self, text: &str);
    /// `name_changed`, so the tab's `(*)` redraws.
    fn notify_name_changed(&mut self);
    /// The entry ends: the pass's one Godot undo step closes.
    fn end_pass_undo(&mut self);
    /// The text cache's line index.
    fn line_index(&self) -> &LineIndex;
    /// What `VimHost::cursor_offset` answers until the caret is read again.
    fn set_cursor_offset(&mut self, offset: usize);
    /// The editor's carets, with the buffer's state beside them.
    fn with_editor<R>(
        &mut self,
        f: impl FnOnce(&mut dyn TextEditorPort, &mut BufferState) -> R,
    ) -> R;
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
    /// A deferred host request is answered.
    Request,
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

/// The vim-core kind each class is recorded as. Godot's typing is typed;
/// so is Godot's undo or redo inside Insert or Replace, which stays in the
/// open undo group with no Vim undo break.
pub(crate) fn kind_for(class: EditClass, insert_like: bool) -> ExternalEditKind {
    match class {
        EditClass::Completion => ExternalEditKind::Completion,
        EditClass::GodotTyping => ExternalEditKind::Typed,
        EditClass::GodotUndo | EditClass::GodotRedo if insert_like => ExternalEditKind::Typed,
        EditClass::GodotUndo | EditClass::GodotRedo | EditClass::Reload | EditClass::Other => {
            ExternalEditKind::HostNotified
        }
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
    /// The engine followed Godot's caret by the key that moved it.
    pub(crate) caret_key: bool,
}

/// An open engine entry. The engine is reached through it; dropping it ends
/// the entry.
pub(crate) struct Entry<'a, H: SyncHost> {
    session: &'a mut VimSession<H>,
    nested: bool,
    /// The whole-text reads the entry's pull made. Only they are the cost
    /// of the Godot typing it took: a later read in the same entry belongs to
    /// what the entry runs next (a mapping's retract of its prefix is an
    /// engine edit, `GodotHost::apply_effects`), which at typing speed runs
    /// in an entry of its own.
    pull_reads: u64,
    /// What the entry's catch-up found.
    pub(crate) pulled: Pulled,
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
        if !std::thread::panicking() {
            super::typist::apply(self.session);
            read_back(self.session);
            saved_point_landing(self.session);
            end_compare(self.session);
            agree_view(self.session);
            let pending = self.session.engine().has_pending_mapping();
            let host = self.session.host_mut();
            if let Some(view) = host.host_sync().agreed_view {
                host.shell_state()
                    .trace_mut()
                    .entry_ended(view.caret, pending);
            }
        }
        self.session.host_mut().end_pass_undo();
        if !std::thread::panicking() {
            super::undo_route::end_entry(self.session);
        }
        self.session.host_mut().host_sync().entry_open = false;
        if self
            .pulled
            .edit
            .is_some_and(|e| e.class == EditClass::GodotTyping)
        {
            let reads = self.pull_reads;
            super::perf::count(|c| c.typed_reads += reads);
        }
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
            pull_reads: 0,
            pulled: Pulled::default(),
        };
    }
    begin_compare(session);
    let host = session.host_mut();
    host.host_sync().cursor_written = None;
    host.begin_undo_entry();
    let unix = host.unix_time();
    let first = host.shell_state().undo_clock_mut().wants_time_of_day();
    let of_day = first.then(|| host.time_of_day());
    let now = host.shell_state().undo_clock_mut().tick(unix, of_day);
    // Before the pull, which records nodes too.
    session.engine_mut().set_undo_timestamp(now);
    let mut entry = Entry {
        session,
        nested: false,
        pull_reads: 0,
        pulled: Pulled::default(),
    };
    let reads = super::perf::counts().text_reads;
    entry.pulled = pull(&mut entry, reason);
    entry.pull_reads = super::perf::counts().text_reads - reads;
    // A node the pull made holds the text only until the entry edits.
    super::undo_route::write_label(&mut entry);
    // After an attach the session set the typist from the capabilities.
    super::typist::apply(&mut entry);
    if let Some(edit) = entry.pulled.edit {
        if matches!(edit.class, EditClass::GodotUndo | EditClass::GodotRedo) {
            log::debug!(
                "begin_entry: {:?} {} -> {}",
                edit.class,
                edit.old_version,
                edit.new_version
            );
        }
    }
    let host = entry.host_mut();
    let version = host.port().version();
    host.host_sync().pass_version = version;
    let mode = entry.engine().mode();
    let scrolloff = codec::usize_to_i32(entry.engine().options().scrolloff());
    let host = entry.host_mut();
    host.configure_pass(mode, scrolloff);
    host.refresh_view();
    super::view::close_lost_gesture(&mut entry);
    // A key closes a pointer gesture whose release was handled but whose
    // caret step has not run yet (a tap, or a drag released in the frame of
    // the key).
    if reason == Reason::Key && super::view::caret_step(&mut entry, super::view::Route::Key) {
        let mode = entry.engine().mode();
        let host = entry.host_mut();
        host.configure_pass(mode, scrolloff);
        host.refresh_view();
    }
    entry.host_mut().snapshot_pass_start();
    entry
}

/// Where the last caret write of `effects` puts the caret.
pub(crate) fn cursor_target(effects: &[Effect]) -> Option<usize> {
    effects.iter().rev().find_map(|effect| match effect {
        Effect::SetCursor { offset } => Some(offset.get()),
        _ => None,
    })
}

/// The entry ends: a caret the engine wrote that Godot put elsewhere (a
/// clamp) reaches the engine as the host's own move. Once per entry, after
/// the key's last effect, so a target inside a fold the key opens at its
/// end is not read back while hidden.
fn read_back<H: SyncHost>(session: &mut VimSession<H>) {
    let Some(target) = session.host_mut().host_sync().cursor_written.take() else {
        return;
    };
    let engine = session.engine();
    let mode = engine.mode();
    if !(mode.is_normal() || mode.is_insert() || mode.is_replace())
        || engine.state().multi_cursor().is_active()
        || engine.key_hold().is_some()
    {
        return;
    }
    let host = session.host_mut();
    host.refresh_view();
    let live = host.cursor_offset();
    if live == target.min(host.text().len()) {
        return;
    }
    host.host_sync().read_backs += 1;
    log::debug!("read back: the caret is at {live}, not {target}");
    let _ = session.apply_host_cursor(Offset::new(live), HostCursorCause::Other);
}

/// Godot's caret and selection as the entry leaves them, so the deferred
/// `caret_changed` that finds them unchanged knows the move was godot-vim's.
/// The popup flags hold only while the popup does: an entry that finds it
/// closed clears them, so an edit after a popup that closed with nothing
/// accepted is not taken for typing.
fn agree_view<H: SyncHost>(session: &mut VimSession<H>) {
    let host = session.host_mut();
    let view = live_view(host.port());
    let popup = host.port().popup_open();
    if !popup {
        host.port_mut().take_popup_opened();
    }
    let sync = host.host_sync();
    sync.agreed_view = Some(view);
    sync.popup_seen = popup;
}

fn live_view<P: SyncPort>(port: &P) -> AgreedView {
    AgreedView {
        caret: port.caret(),
        selection: port.selection().map(|s| (s.origin, s.caret)),
    }
}

/// Godot's caret and selection are where the last entry left them.
pub(crate) fn view_is_agreed<H: SyncHost>(host: &mut H) -> bool {
    let view = live_view(host.port());
    host.host_sync().agreed_view == Some(view)
}

/// Answer a deferred host request only while the engine still waits for
/// it, so no id is answered twice ("unexpected host result id"). The one
/// way godot-vim completes a request: `complete_request_checked` exists
/// only on vim-core's own `SessionHost`.
///
/// The completion runs the keys the request held: `None` when it was no
/// longer pending, else what those keys left for the host.
pub(crate) fn complete_once<H: SyncHost>(
    entry: &mut Entry<'_, H>,
    result: &vim_core::execution::HostResult,
) -> Option<vim_core::execution::host_api::ProcessResult> {
    if !entry.engine().has_pending_host_request(result.id()) {
        log::debug!("complete_once: {:?} is no longer pending", result.id());
        return None;
    }
    import_carets(entry);
    Some(entry.complete_request(result))
}

/// Forget a deferred file request without answering it (a detach, exit,
/// disable or panic recovery dropped its op). Returns whether the engine
/// waited for it. When it was the last file request holding keys, the
/// keys typed behind it go too: they were typed for the op that will not
/// run, and would otherwise run on the next key, maybe in another buffer.
pub(crate) fn forget_file_request(
    engine: &mut vim_core::execution::VimEngine,
    id: vim_core::execution::HostRequestId,
) -> bool {
    use vim_core::keymap::KeyHold;
    let held = engine.key_hold() == Some(KeyHold::FileRequest);
    let waited = engine.remove_pending_host_request(id).is_some();
    if held && engine.key_hold() != Some(KeyHold::FileRequest) {
        engine.discard_held_keys();
    }
    waited
}

/// The engine leaves its buffer: keys still held there for a file request
/// nothing will answer are dropped. A request that survives the detach (a
/// save behind a tab switch, which retargets) keeps its keys.
pub(crate) fn leave_held_keys(engine: &mut vim_core::execution::VimEngine) {
    if engine.has_pending_keys()
        && engine.key_hold() != Some(vim_core::keymap::KeyHold::FileRequest)
    {
        engine.discard_held_keys();
    }
}

/// The message of a successful completion. `VimSession::complete_request`
/// drops it (`Response::message` reaches no effect), so the host shows it.
pub(crate) fn success_message(
    result: &vim_core::execution::HostResult,
) -> Option<&vim_core::VimString> {
    match result {
        vim_core::execution::HostResult::Success {
            message: Some(message),
            ..
        } => Some(message),
        _ => None,
    }
}

/// The engine takes Godot's indent, silently: Godot moved it, or a config
/// sourced between entries did.
fn begin_compare<H: SyncHost>(session: &mut VimSession<H>) {
    let live = session.host().port().indent();
    let (engine, host) = session.engine_and_host_mut();
    let followed = indent::follow(engine, host.shell_state(), live);
    if followed != indent::Followed::Same {
        log::debug!("begin_entry: indent {live:?} ({followed:?} moved)");
    }
}

/// A command of this entry changed the indent: Godot's goes back, with one
/// message on this entry's key.
fn end_compare<H: SyncHost>(session: &mut VimSession<H>) {
    let live = session.host().port().indent();
    let (engine, host) = session.engine_and_host_mut();
    let Some(names) = indent::refuse(engine, host.shell_state(), live) else {
        return;
    };
    let edited = host.port().version() != host.host_sync().pass_version;
    log::debug!("end of entry: {names:?} restored to {live:?}, edited={edited}");
    host.shell_state()
        .globals_mut()
        .set_error(indent::refusal_message(&names, edited));
}

/// `mark_save` for a save Godot made: Ctrl+S, autosave, Save All and
/// godot-vim's own `:w` move only the saved version (`text_edit.cpp`
/// `tag_saved_version`), onto the live version. Runs after the text step,
/// so a save that formatted the text marks the formatted node. A reload or
/// a tag godot-vim made itself is no save. While an undo group is open the
/// saved text is not a node yet: the mark waits for the group to be sealed
/// with the version unchanged.
fn save_point_step<H: SyncHost>(
    session: &mut Entry<'_, H>,
    point: Option<SavePoint>,
    reload: bool,
) -> Saved {
    let port = session.host().port();
    let (version, saved) = (port.version(), port.saved_version());
    let group_open = session.engine().undo_tree().has_pending_group();
    let record = session.host_mut().sync_record();
    let candidate = match point {
        Some(point) => {
            (!point.self_tagged && !reload && point.saved_version == version).then_some(version)
        }
        None => record
            .save_unmarked
            .filter(|&v| v == version && saved == version),
    };
    record.save_unmarked = candidate.filter(|_| group_open);
    match candidate {
        None => match point {
            Some(point) if !point.self_tagged && !reload && point.saved_version != version => {
                Saved::Before(point.saved_version)
            }
            _ => Saved::No,
        },
        Some(_) if group_open => Saved::InGroup,
        Some(_) => {
            log::debug!("pull: save point at version {version}");
            session.engine_mut().undo_tree_mut().mark_save();
            Saved::Marked
        }
    }
}

/// What [`save_point_step`] did with a save it saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Saved {
    No,
    /// At this version, which Godot left again before the pull.
    Before(u32),
    /// The saved text is not a node yet.
    InGroup,
    Marked,
}

/// Move the buffer's saved point after the pull: to the current node at a
/// save, a reload (no save number, as Neovim's reload) or an attach that
/// reads clean; a save inside an open group keeps its text and no node, until
/// Godot's undo makes one for it. A save Godot left before the pull (Ctrl+S,
/// Ctrl+Z) moves it to the node of the saved version, or to its text. The fence
/// sets its own. Godot reading clean alone never sets it.
fn saved_point_step<H: SyncHost>(
    session: &mut Entry<'_, H>,
    saved: Saved,
    left: Option<SavedPoint>,
    reload: bool,
    attach: bool,
) {
    let port = session.host().port();
    let clean = port.version() == port.saved_version();
    let set = match saved {
        Saved::Marked => true,
        Saved::InGroup => {
            let text = port.text();
            session.host_mut().sync_record().saved_point = Some(SavedPoint::of_no_node(&text));
            return;
        }
        Saved::Before(version) => {
            let record = session.host_mut().sync_record();
            let label = record.journal.label(version);
            record.saved_point = label.map(|label| SavedPoint::of_label(&label)).or(left);
            return;
        }
        Saved::No => (reload || attach) && clean,
    };
    if !set {
        return;
    }
    let seq = session.engine().undo_tree().current_info().sequence();
    let text = session.host().port().text();
    let record = session.host_mut().sync_record();
    match &mut record.saved_point {
        // An attach keeps the nodes it already knows hold this text.
        Some(point) if attach && saved == Saved::No && point.same_text(&text) => {
            if !point.seqs.contains(&seq) {
                point.seqs.push(seq);
            }
        }
        slot => *slot = Some(SavedPoint::new(seq, &text)),
    }
}

/// A fence leaves only the root: the saved point is the root when Godot
/// reads clean, otherwise no node holds the saved text.
fn fence_saved_point<H: SyncHost>(host: &mut H, text: &str) {
    let port = host.port();
    let clean = port.version() == port.saved_version();
    host.sync_record().saved_point = clean.then(|| SavedPoint::new(0, text));
}

/// `set_text` with Godot's history cleared after it (`reconcile_text_set`
/// without history): a reload, never a save. The next pull finds the saved
/// version already seen. Godot reading clean makes the current node (the
/// root after a fence) the saved point; a fence while dirty clears it, since
/// the old tree's sequences are gone.
pub(crate) fn note_reload_without_history<H: SyncHost>(session: &mut VimSession<H>, fenced: bool) {
    let seq = session.engine().undo_tree().current_info().sequence();
    let host = session.host_mut();
    let port = host.port();
    let saved = port.saved_version();
    let text = (port.version() == saved).then(|| port.text());
    let record = host.sync_record();
    record.saved_version = Some(saved);
    match text {
        Some(text) => record.saved_point = Some(SavedPoint::new(seq, &text)),
        None if fenced => record.saved_point = None,
        None => {}
    }
}

/// After a Vim undo command moved the tree: back on the last write's node
/// with its text, the resource gets the text and the buffer reads saved
/// again (`undo.c` `u_undoredo` calls `unchanged` unless `UH_CHANGED`;
/// `u_unchanged` flags every other node at a write).
fn saved_point_landing<H: SyncHost>(session: &mut VimSession<H>) {
    if !std::mem::take(&mut session.host_mut().sync_record().undo_landed) {
        return;
    }
    let tree = session.engine().undo_tree();
    if tree.has_pending_group() {
        return;
    }
    let seq = tree.current_info().sequence();
    let host = session.host_mut();
    let on_node = host
        .sync_record()
        .saved_point
        .as_ref()
        .is_some_and(|point| point.seqs.contains(&seq));
    if !on_node {
        return;
    }
    let text = host.port().text();
    let matched = host
        .sync_record()
        .saved_point
        .as_ref()
        .is_some_and(|point| point.same_text(&text));
    if !matched {
        return;
    }
    log::debug!("undo: back on the saved text at sequence {seq}");
    host.write_resource(&text);
    let port = host.port();
    if port.version() != port.saved_version() {
        host.port_mut().tag_saved_version();
        note_self_tag(host);
    }
    host.notify_name_changed();
}

/// Bring the engine, the text cache and the undo store up to the live editor.
fn pull<H: SyncHost>(session: &mut Entry<'_, H>, reason: Reason) -> Pulled {
    let host = session.host_mut();
    host.host_sync().pulls += 1;
    let agreed = host.agreed_version();
    let version = host.port().version();
    let saved = host.port().saved_version();
    let record = host.sync_record();
    let note = record.host_note.take();
    let self_tagged = record.self_tag_poke.take() == Some(saved);
    let saved_before = record.saved_version.replace(saved);
    let saved_moved = saved_before.is_some_and(|s| s != saved);
    let newest = record.max_version.max(agreed);
    // A background tab clean before and clean again with new text was
    // reloaded from disk; one that was dirty and is clean now was saved, and
    // so was one at a version seen before (Godot's undo).
    let reason = if reason == Reason::Attach
        && saved_moved
        && saved == version
        && version > newest
        && saved_before == Some(agreed)
    {
        Reason::Reload
    } else {
        reason
    };

    let save_point = (saved_moved || self_tagged).then_some(SavePoint {
        saved_version: saved,
        self_tagged,
    });
    // A save at the agreed version, which Godot left again.
    let left = (saved_moved && saved == agreed && version != agreed)
        .then(|| SavedPoint::of_no_node(session.host().text()));
    let edit = if version != agreed || saved_moved {
        text_step(session, reason, agreed, version, note)
    } else {
        None
    };
    let caret_key = edit.is_none() && noted_caret_step(session, note, agreed);
    if let Some(note) = note {
        let caret = session.host().port().caret();
        let result = match edit {
            Some(e) => super::trace::PullResult::Edit(e.class),
            None if caret == note.caret => super::trace::PullResult::Nothing,
            None => super::trace::PullResult::Caret,
        };
        session
            .host_mut()
            .shell_state()
            .trace_mut()
            .pulled(note.seq, result, caret);
    }
    // Godot's own saves keep its history, so a fence is a reload too.
    let reload =
        reason == Reason::Reload || edit.is_some_and(|e| e.class == EditClass::Reload || e.fenced);
    let saved = save_point_step(session, save_point, reload);
    saved_point_step(session, saved, left, reload, reason == Reason::Attach);
    if edit.is_some_and(|e| matches!(e.class, EditClass::GodotUndo | EditClass::GodotRedo)) {
        let port = session.host().port();
        if port.version() == port.saved_version() {
            // Godot reads clean already; its Script copy may still hold
            // the undone edit (`script_text_editor.cpp` `_validate_script`).
            let text = port.text();
            session.host_mut().write_resource(&text);
        }
    }
    Pulled {
        edit,
        save_point,
        caret_key,
    }
}

/// godot-vim tagged the attached buffer saved itself (`:q!`, `:e!`): the
/// next pull sees the saved version move and counts no save.
pub(crate) fn note_self_tag<H: SyncHost>(host: &mut H) {
    let tagged = host.port().saved_version();
    host.sync_record().self_tag_poke = Some(tagged);
}

/// The pull right after `:e!` put the disk text in with `set_text` and
/// tagged it: one Reload node, so `u` brings the discarded text back, and no
/// save. The deferred `text_set` of that `set_text` comes after this pull
/// and is dropped by the poke-version rule.
pub(crate) fn pull_reload<H: SyncHost>(session: &mut VimSession<H>) -> Pulled {
    note_self_tag(session.host_mut());
    pull_now(session, Reason::Reload)
}

/// The catch-up for a deferred signal (`text_changed`), or at attach: an
/// entry that only pulls.
pub(crate) fn pull_now<H: SyncHost>(session: &mut VimSession<H>, reason: Reason) -> Pulled {
    begin_entry(session, reason).pulled
}

/// `pull` for the deferred `text_set` signal: note the version it saw, so the
/// change it reports is classified as a reload unless it was pulled already.
pub(crate) fn pull_text_set<H: SyncHost>(session: &mut VimSession<H>) -> Pulled {
    let host = session.host_mut();
    let version = host.port().version();
    host.sync_record().text_set_poke = Some(version);
    pull_now(session, Reason::Signal)
}

/// Note a key passed to Godot, which may edit the text before the next pull.
/// `typed` is the key when Godot types it for Insert mode.
pub(crate) fn note_host_key<H: SyncHost>(
    session: &mut VimSession<H>,
    insert_like: bool,
    popup_open: bool,
    typed: Option<NotedKey>,
) {
    if typed.is_some() {
        super::perf::count(|c| c.typed_keys += 1);
    }
    let version = session.host().agreed_version();
    let host = session.host_mut();
    let caret = host.port().caret();
    let selection = host.port().selection().map(|s| (s.origin, s.caret));
    let sync = host.host_sync();
    sync.noted_keys += 1;
    let seq = sync.noted_keys;
    host.shell_state().trace_mut().note(version, seq);
    host.sync_record().host_note = Some(HostNote {
        version,
        insert_like,
        popup_open,
        seq,
        typed,
        caret,
        selection,
    });
}

/// An IME composition ran: its commit may come with no key noted.
pub(crate) fn note_ime<H: SyncHost>(session: &mut VimSession<H>) {
    session.host_mut().host_sync().ime_seen = true;
}

/// The editor lost focus.
pub(crate) fn note_focus_lost<H: SyncHost>(session: &mut VimSession<H>) {
    session.host_mut().host_sync().focus_lost = true;
}

/// A key Godot typed left the text alone (an arrow, a closer typed over):
/// the engine follows the caret as that key moves it, and a macro being
/// recorded keeps the key, also when the caret stayed. A key that only moved
/// the popup's row is none of the engine's. Returns whether it was told.
fn noted_caret_step<H: SyncHost>(
    session: &mut Entry<'_, H>,
    note: Option<HostNote>,
    agreed: u32,
) -> bool {
    let Some((typed, n_caret, popup)) = note
        .filter(|n| n.version == agreed)
        .and_then(|n| n.typed.map(|t| (t, n.caret, n.popup_open)))
    else {
        return false;
    };
    let stayed = session.host().port().caret() == n_caret;
    if stayed && !popup && is_dedent(typed.key) && session.engine().mode().is_insert() {
        // Nothing to take off this line; the replay's line may have some.
        let at = Offset::new(session.host().cursor_offset());
        let edit = ExternalEdit::new(Range::new(at, at), "", at, ExternalEditKind::Typed);
        let _ =
            session
                .engine_mut()
                .reconcile_edit_over_selection(edit, typed.key, Range::new(at, at));
        return true;
    }
    if stayed && !counts_unmoved(typed.key, popup) {
        return false;
    }
    let mode = session.engine().mode();
    if !(mode.is_insert() || mode.is_replace()) {
        return false;
    }
    log::debug!("pull: {:?} {}, no edit", typed.class, typed.key);
    session.host_mut().host_sync().follow = true;
    if mode.is_insert() && typed.key.as_char().is_some() {
        // A character typed over a closer: a typed edit that changed no
        // text, so `.` and a macro being recorded keep the key.
        let host = session.host_mut();
        let text = host.text().to_owned();
        let from = LineIndex::new(&text).line_col_to_byte(&text, n_caret.0, n_caret.1);
        host.refresh_view();
        let to = session.host().cursor_offset();
        if from != to {
            let edit = ExternalEdit::new(
                Range::new(Offset::new(from), Offset::new(from)),
                "",
                Offset::new(to),
                ExternalEditKind::Typed,
            );
            let _ = session.engine_mut().reconcile_typed_edit(edit, typed.key);
            return true;
        }
    }
    follow_host_caret(session, HostCursorCause::Key(typed.key));
    true
}

fn is_dedent(key: KeyEvent) -> bool {
    use vim_core::keymap::{Key, Modifiers};
    key.key() == Key::Tab && key.modifiers() == Modifiers::SHIFT
}

/// Whether a key that left the caret where it was still counts as typed.
/// Shift only selects, and with the popup open the vertical keys move its
/// row (code_edit.cpp:768-820).
fn counts_unmoved(key: vim_core::keymap::KeyEvent, popup_open: bool) -> bool {
    use vim_core::keymap::{Key, Modifiers};
    !key.modifiers().contains(Modifiers::SHIFT)
        && (!popup_open || !matches!(key.key(), Key::Up | Key::Down | Key::PageUp | Key::PageDown))
}

/// The engine follows Godot's caret, and Godot's selection stays: the
/// effects' dispatch clears it, and Insert keeps it for the key that types
/// over it.
pub(crate) fn follow_host_caret<H: SyncHost>(session: &mut VimSession<H>, cause: HostCursorCause) {
    let host = session.host_mut();
    host.refresh_view();
    let at = host.cursor_offset();
    let kept = host.port().selection();
    let _ = session.apply_host_cursor(Offset::new(at), cause);
    if let Some(kept) = kept {
        let port = session.host_mut().port_mut();
        if port.caret() == kept.caret && port.selection().is_none() {
            port.select(kept.origin, kept.caret);
        }
    }
}

fn text_step<H: SyncHost>(
    session: &mut Entry<'_, H>,
    reason: Reason,
    agreed: u32,
    version: u32,
    note: Option<HostNote>,
) -> Option<Edited> {
    let host = session.host_mut();
    let live = host.port().text();
    let flags = {
        let sync = host.host_sync();
        sync.ime_seen || sync.focus_lost || sync.popup_seen
    };
    let record = host.sync_record();
    // A poke whose change was already pulled (attach, `:e!`) never
    // classifies a later change.
    let poke = record.text_set_poke.take().filter(|p| *p > agreed);
    let max = record.max_version.max(agreed);
    record.max_version = max.max(version);

    if live == host.text() {
        // An operation that changes no text, undone or redone by Godot,
        // crosses Vim nodes all the same; a new one ends Godot's redo.
        let reload = reason == Reason::Reload || poke.is_some();
        let class = if version < agreed {
            Some(EditClass::GodotUndo)
        } else if version > agreed && version <= max {
            Some(EditClass::GodotRedo)
        } else {
            None
        };
        let mode = session.engine().mode();
        match class {
            Some(class) if !reload && !(mode.is_insert() || mode.is_replace()) => {
                let port = session.host().port();
                let (selection, caret) = (port.selection(), port.caret());
                if super::undo_route::step(session, class, agreed, version, &live) {
                    super::view::after_godot_undo(session, selection, caret);
                    return Some(Edited {
                        class,
                        old_version: agreed,
                        new_version: version,
                        fenced: false,
                    });
                }
            }
            None if version > max => {
                session
                    .host_mut()
                    .sync_record()
                    .journal
                    .truncate_above(agreed);
            }
            _ => {}
        }
        session.host_mut().set_agreed_version(version);
        return None;
    }
    let host = session.host_mut();
    let flags = host.port_mut().take_popup_opened() || flags;
    let sync = host.host_sync();
    sync.ime_seen = false;
    sync.focus_lost = false;
    sync.popup_seen = false;
    let note = note.filter(|n| n.version == agreed);

    let class = if reason == Reason::Reload || poke.is_some() {
        EditClass::Reload
    } else if version < agreed {
        EditClass::GodotUndo
    } else if version > agreed && version <= max {
        EditClass::GodotRedo
    } else {
        match note {
            // A mapping prefix Godot typed with its popup open: typing.
            Some(n) if n.popup_open && n.typed.is_some() && session.engine().has_host_prefix() => {
                EditClass::GodotTyping
            }
            Some(n) if n.popup_open => EditClass::Completion,
            Some(n) if n.insert_like => EditClass::GodotTyping,
            Some(_) => EditClass::Other,
            None if flags && typing_mode(session) && at_caret(session, &live) => {
                EditClass::GodotTyping
            }
            None => EditClass::Other,
        }
    };

    if !matches!(class, EditClass::GodotUndo | EditClass::GodotRedo) {
        // Godot dropped its redo area: the labels above name no text now.
        session
            .host_mut()
            .sync_record()
            .journal
            .truncate_above(agreed);
    }
    let tree_has_nodes = session
        .engine()
        .undo_tree()
        .node_info(NodeId::ROOT)
        .is_some_and(|root| root.child_count() > 0);
    let port = session.host().port();
    let fenced = !port.has_undo() && !port.has_redo() && tree_has_nodes;
    let mode = session.engine().mode();
    let undo_arm = matches!(class, EditClass::GodotUndo | EditClass::GodotRedo)
        && !(mode.is_insert() || mode.is_replace());
    // Read before the Visual exit below, whose Esc moves Godot's caret.
    let restored = undo_arm.then(|| (port.selection(), port.caret()));
    let mut left_visual = false;
    if undo_arm && mode.is_visual_or_select() && !session.engine().has_pending_mapping() {
        // Left before the reconcile, so `'<`, `'>` and `gv` are written on
        // the text they describe and then follow the edit like other marks.
        left_visual = super::view::click_out(session);
        // The diff stops its common suffix at the caret, so a caret past the
        // edit would sweep the new marks into the change: anchor it at the
        // edit's start instead. The undo arm places the caret afterwards.
        let old = session.host().text();
        let start = old
            .bytes()
            .zip(live.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let start = (0..=start)
            .rev()
            .find(|&b| live.is_char_boundary(b))
            .unwrap_or(0);
        let at = LineIndex::new(&live).byte_to_line_col(&live, start);
        session.host_mut().port_mut().set_caret((at.line, at.col));
    }
    let visual = (!undo_arm && !fenced)
        .then(|| super::view::visual_before_edit(session))
        .flatten();
    let old = session.host().text().to_owned();
    let old_caret = matches!(class, EditClass::Other | EditClass::Reload).then(|| {
        let at = session.host().cursor_offset().min(old.len());
        let at = LineIndex::new(&old).byte_to_line_col(&old, at);
        (at.line, at.col)
    });
    let insert_like = mode.is_insert() || mode.is_replace();
    let lines = note
        .filter(|_| class == EditClass::GodotTyping)
        .and_then(|n| lines_godot_removed(&old, &live, n, session.host().port().caret()));
    let typed = note
        .and_then(|n| n.typed.map(|t| (t, n.selection)))
        .filter(|_| class == EditClass::GodotTyping);
    if class == EditClass::GodotTyping && insert_like {
        session.host_mut().host_sync().follow = true;
    }
    if insert_like
        && (typed.is_some() || lines.is_some())
        && session.engine().state().multi_cursor().is_active()
    {
        // vim-core records the key for one cursor. Godot made the edit at
        // all of its carets: they stay, and are taken over again.
        clear_extra_cursors(session);
    }
    // Godot's undo in Insert is reported as typing, and vim-core drops a
    // waiting prefix it takes back with nothing of it recorded.
    let drops_prefix = class == EditClass::GodotUndo && insert_like;
    if !matches!(class, EditClass::GodotTyping | EditClass::Other) && !drops_prefix {
        // A mapping prefix Godot typed stays as typed, so the record holds
        // it before the edit that undoes or replaces it.
        session.engine_mut().commit_host_prefix();
    }
    super::view::tell_selection_before_edit(session);
    if fenced {
        fence(session, live, version);
    } else if let Some((key, selection)) = typed {
        reconcile_typed(session, live, version, key.key, selection, lines);
    } else if undo_arm && super::undo_route::step(session, class, agreed, version, &live) {
        // The tree moved to the landing and the text is adopted.
    } else {
        let at_saved = undo_arm && saved_text_while_routing(session, &live);
        reconcile(session, live, version, kind_for(class, insert_like), lines);
        if at_saved {
            saved_forward_node(session);
        }
    }
    if let Some((selection, caret)) = restored {
        if !left_visual && session.engine().mode().is_visual_or_select() {
            super::view::click_out(session);
        }
        super::view::after_godot_undo(session, selection, caret);
    } else if let Some(visual) = visual {
        super::view::remap_visual(session, visual, &old);
    } else if let Some(before) = old_caret {
        // The entry agrees on this caret, so no caret step follows for it.
        super::view::after_godot_edit(session, before);
    }
    log::debug!("pull({reason:?}): {class:?} {agreed} -> {version} fenced={fenced}");
    Some(Edited {
        class,
        old_version: agreed,
        new_version: version,
        fenced,
    })
}

/// Godot's undo moves the tree in this run, and `live` is the saved text.
fn saved_text_while_routing<H: SyncHost>(session: &mut Entry<'_, H>, live: &str) -> bool {
    let host = session.host_mut();
    host.shell_state().godot_undo().mode() == super::undo_route::GodotUndoMode::On
        && host
            .sync_record()
            .saved_point
            .as_ref()
            .is_some_and(|point| point.same_text(live))
}

/// Godot's undo or redo came back to the saved text and found no node to
/// land on: the node recorded for it holds that text, so it reads saved.
fn saved_forward_node<H: SyncHost>(session: &mut Entry<'_, H>) {
    let tree = session.engine().undo_tree();
    if tree.has_pending_group() {
        return;
    }
    let seq = tree.current_info().sequence();
    let record = session.host_mut().sync_record();
    if let Some(point) = &mut record.saved_point {
        if !point.seqs.contains(&seq) {
            point.seqs.push(seq);
        }
        record.undo_landed = true;
    }
}

/// Insert or Replace, one caret: where an unnoted edit can be typing.
fn typing_mode<H: SyncHost>(session: &Entry<'_, H>) -> bool {
    let mode = session.engine().mode();
    (mode.is_insert() || mode.is_replace()) && !session.engine().state().multi_cursor().is_active()
}

/// The edit from the agreed text to `live` touches the agreed caret.
fn at_caret<H: SyncHost>(session: &Entry<'_, H>, live: &str) -> bool {
    let old = session.host().text();
    let caret = session.host().cursor_offset();
    let (start, old_end, _) = changed_span(old, live);
    start <= caret && caret <= old_end
}

/// The changed bytes: start, end in `old`, end in `new`.
fn changed_span(old: &str, new: &str) -> (usize, usize, usize) {
    let prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let room = old.len().min(new.len()) - prefix;
    let suffix = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    (prefix, old.len() - suffix, new.len() - suffix)
}

/// The edit Godot made for a key it typed, recorded as if the engine had
/// typed the key: `.` and a macro repeat it. Typed over a selection, the
/// edit replaces the selection, or reaches past it (Tab indenting the lines
/// it covers) and is recorded over that selection.
fn reconcile_typed<H: SyncHost>(
    session: &mut Entry<'_, H>,
    live: String,
    version: u32,
    key: KeyEvent,
    selection: Option<((i32, i32), (i32, i32))>,
    lines: Option<(usize, usize)>,
) {
    let old = session.host().text().to_owned();
    let caret_before = Offset::new(session.host().cursor_offset());
    let (line, col) = session.host().port().caret();
    let live_index = LineIndex::new(&live);
    let caret_after = live_index.line_col_to_byte(&live, line, col);
    let selected = selection.map(|(origin, caret)| {
        let index = LineIndex::new(&old);
        let a = index.line_col_to_byte(&old, origin.0, origin.1);
        let b = index.line_col_to_byte(&old, caret.0, caret.1);
        (a.min(b), a.max(b))
    });
    let replaced = selected.and_then(|(start, end)| {
        let tail = old.len() - end;
        let fits = live.len() >= start + tail
            && live.as_bytes()[..start] == old.as_bytes()[..start]
            && live.as_bytes()[live.len() - tail..] == old.as_bytes()[end..]
            && live.is_char_boundary(live.len() - tail);
        fits.then(|| (start, end, live[start..live.len() - tail].to_owned()))
    });
    let edit = |start: usize, end: usize, inserted: &str| {
        ExternalEdit::new(
            Range::new(Offset::new(start), Offset::new(end)),
            inserted,
            Offset::new(caret_after),
            ExternalEditKind::Typed,
        )
    };
    let engine = session.engine_mut();
    match (selected, replaced) {
        (Some(_), Some((start, end, inserted))) => {
            let _ = engine.reconcile_selected_edit(edit(start, end, &inserted), key);
        }
        // Tab or Shift+Tab over a selection indents the lines it covers,
        // past its ends.
        (Some((start, end)), None) => {
            let (mut from, mut old_end, mut new_end) = lines.map_or_else(
                || changed_span(&old, &live),
                |(start, end)| (start, end, start),
            );
            while !old.is_char_boundary(from) {
                from -= 1;
            }
            while !old.is_char_boundary(old_end) {
                old_end += 1;
                new_end += 1;
            }
            let selection = Range::new(Offset::new(start), Offset::new(end));
            let _ = engine.reconcile_edit_over_selection(
                edit(from, old_end, &live[from..new_end]),
                key,
                selection,
            );
        }
        (None, _) => {
            let (start, old_end, new_end) = lines.map_or_else(
                || typed_span(&old, &live, caret_after),
                |(start, end)| (start, end, start),
            );
            let edit = edit(start, old_end, &live[start..new_end]);
            let blank = |s: &str| s.bytes().all(|b| b == b' ' || b == b'\t');
            if is_dedent(key) && !blank(&old[start..old_end]) {
                // Shift+Tab after text: the span from the line's start to the
                // caret would be recorded as text. Over an empty selection
                // the key itself is.
                let at = Range::new(caret_before, caret_before);
                let _ = engine.reconcile_edit_over_selection(edit, key, at);
            } else {
                let _ = engine.reconcile_typed_edit(edit, key);
            }
        }
    }
    // The host made the edit: the effects that are left describe it again.
    session.host_mut().adopt_text(live, version);
    sync_undo_nodes_after_external_edit(session, &old);
    collapse_carets(session);
}

/// The whole lines a key made Godot remove (Cut, Delete Line), as a byte
/// range of `old`: Godot keeps the caret's column on the line that moves up,
/// so the caret does not end the edit. A selection cut as it stood is not
/// this, even over whole lines.
fn lines_godot_removed(
    old: &str,
    live: &str,
    note: HostNote,
    caret: (i32, i32),
) -> Option<(usize, usize)> {
    let index = LineIndex::new(old);
    let at = |(line, col)| index.line_col_to_byte(old, line, col);
    let mut from = at(note.caret);
    if let Some((origin, head)) = note.selection {
        let (a, b) = (at(origin), at(head));
        from = a.min(b);
        if a.abs_diff(b) == old.len().checked_sub(live.len())? {
            return None;
        }
    }
    let to = LineIndex::new(live).line_col_to_byte(live, caret.0, caret.1);
    super::reconcile::removed_lines(old, live, from, to)
}

/// The changed span, placed to end at the caret Godot left: a key types
/// before the caret, and Backspace deletes before it. Start, end in `old`,
/// end in `new`.
pub(crate) fn typed_span(old: &str, new: &str, caret_after: usize) -> (usize, usize, usize) {
    let caret_after = caret_after.min(new.len());
    let mut suffix = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(new.len() - caret_after)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - suffix) {
        suffix -= 1;
    }
    let mut prefix = old
        .bytes()
        .zip(new.bytes())
        .take(caret_after.min(old.len() - suffix).min(new.len() - suffix))
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(prefix) {
        prefix -= 1;
    }
    (prefix, old.len() - suffix, new.len() - suffix)
}

/// Record the change as one external edit.
fn reconcile<H: SyncHost>(
    session: &mut VimSession<H>,
    live: String,
    version: u32,
    kind: ExternalEditKind,
    lines: Option<(usize, usize)>,
) {
    let old = session.host().text().to_owned();
    let (line, col) = session.host().port().caret();
    let caret = LineIndex::new(&live).line_col_to_byte(&live, line, col);
    let several = session.engine().state().multi_cursor().is_active();
    let engine = session.engine_mut();
    if let Some((start, end)) = lines {
        let edit = ExternalEdit::new(
            Range::new(Offset::new(start), Offset::new(end)),
            "",
            Offset::new(caret),
            kind,
        );
        let _ = engine.apply_external_edit_with_recording(edit, &old[start..end]);
    } else if several {
        super::reconcile::reconcile_at_all_carets(engine, &old, &live, caret, kind);
    } else {
        super::reconcile::reconcile_external_text_change(engine, &old, &live, caret, kind);
    }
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
    fence_saved_point(host, &live);
    host.clear_undo_store();
    super::undo_route::forget(host);
    host.adopt_text(live, version);
    collapse_carets(session);
}

/// An external edit moves only the primary caret, so extra carets go.
pub(super) fn collapse_carets<H: SyncHost>(session: &mut VimSession<H>) {
    if !session.engine().state().multi_cursor().is_active() {
        return;
    }
    clear_extra_cursors(session);
    session.host_mut().port_mut().remove_secondary_carets();
}

/// Leave the engine its primary cursor.
fn clear_extra_cursors<H: SyncHost>(session: &mut VimSession<H>) {
    let text = session.host().text().to_owned();
    let ctx = MultiCursorContext {
        text: &text,
        search_pattern: None,
        line_count: 0,
    };
    let _ = session
        .engine_mut()
        .execute_multi_cursor(&MultiCursorCommand::ClearSecondary, &ctx);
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
        crate::bridge::code_edit_ext::read_text(self).to_string()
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

    fn select(&mut self, origin: (i32, i32), caret: (i32, i32)) {
        let editor: &mut CodeEdit = self;
        editor.select(origin.0, origin.1, caret.0, caret.1);
    }

    fn deselect(&mut self) {
        let editor: &mut CodeEdit = self;
        editor.deselect();
    }

    fn set_caret(&mut self, caret: (i32, i32)) {
        let editor: &mut CodeEdit = self;
        editor.set_caret_line(caret.0);
        editor.set_caret_column(caret.1);
    }

    fn tag_saved_version(&mut self) {
        let editor: &mut CodeEdit = self;
        editor.tag_saved_version();
    }

    fn left_button_held(&self) -> bool {
        godot::classes::Input::singleton().is_mouse_button_pressed(godot::global::MouseButton::LEFT)
    }

    fn indent(&self) -> Indent {
        Indent {
            expandtab: self.is_indent_using_spaces(),
            shiftwidth: self.safe_indent_size(),
            tabstop: self.safe_tab_size(),
        }
    }

    fn popup_open(&self) -> bool {
        self.get_code_completion_selected_index() >= 0
    }

    fn take_popup_opened(&mut self) -> bool {
        crate::plugin::take_let_through()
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

    fn buffer_state(&self) -> Option<&crate::state::buffer::BufferState> {
        self.state().buffer_ref(self.editor_id())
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

    fn record_undo_node(&mut self, node: NodeId, before: &str, after: &str) {
        let editor_id = self.editor_id();
        self.state_mut()
            .buffer(editor_id)
            .record_undo_node(node, before, after);
    }

    fn begin_undo_entry(&mut self) {
        let editor_id = self.editor_id();
        self.state_mut().buffer(editor_id).begin_undo_entry();
    }

    fn unix_time(&self) -> u64 {
        // Saturates: a clock before 1970 reads 0.
        godot::classes::Time::singleton().get_unix_time_from_system() as u64
    }

    fn time_of_day(&self) -> u64 {
        let clock = godot::classes::Time::singleton().get_time_dict_from_system();
        let part = |name: &str| {
            let value = clock.get(name).and_then(|v| v.try_to::<i64>().ok());
            value.and_then(|v| u64::try_from(v).ok()).unwrap_or(0)
        };
        part("hour") * 3600 + part("minute") * 60 + part("second")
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

    fn configure_pass(&mut self, mode: Mode, scrolloff: i32) {
        self.set_scrolloff(scrolloff);
        self.set_current_mode(mode);
    }

    fn refresh_view(&mut self) {
        self.refresh_from_editor();
    }

    fn snapshot_pass_start(&mut self) {
        self.take_pass_start();
    }

    fn shell_state(&mut self) -> &mut ShellState {
        self.state_mut()
    }

    fn write_resource(&mut self, text: &str) {
        let mut editor = crate::host::editor_host::GodotEditorHost(self.editor_mut());
        crate::host::file::write_resource(&mut editor, text);
    }

    fn notify_name_changed(&mut self) {
        use crate::host::editor_host::EditorHost;
        crate::host::editor_host::GodotEditorHost(self.editor_mut()).notify_name_changed();
    }

    fn end_pass_undo(&mut self) {
        self.close_pass_undo();
    }

    fn line_index(&self) -> &LineIndex {
        GodotHost::line_index(self)
    }

    fn set_cursor_offset(&mut self, offset: usize) {
        GodotHost::set_cursor_offset(self, offset);
    }

    fn with_editor<R>(
        &mut self,
        f: impl FnOnce(&mut dyn TextEditorPort, &mut BufferState) -> R,
    ) -> R {
        let editor_id = self.editor_id();
        let (editor, state, pending_ui_actions) = self.editor_and_state_mut();
        f(
            &mut crate::bridge::port_impl::CodeEditPort(editor, pending_ui_actions),
            state.buffer(editor_id),
        )
    }
}
