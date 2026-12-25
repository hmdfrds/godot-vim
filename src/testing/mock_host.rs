//! vim-core's engine on `MockTextEdit` through the production dispatch,
//! `UndoStore` and catch-up (`controller::sync`: every key opens a real
//! `begin_entry`). `MockHost` and `Harness` copy only the CodeEdit glue of
//! `bridge::godot_host` and `controller::process`; keep them in step.
//!
//! Not modelled: the completion popup, syntax queries (all code), and the fold
//! and indent providers (new lines get vim-core's autoindent).

use godot::prelude::InstanceId;
use vim_core::document::{Document, Providers};
use vim_core::effects::Effect;
use vim_core::execution::{
    parse_keys_from_string, ExternalEditKind, HostCapability, HostCapabilitySet, HostRequest,
    HostResult, RequestDisposition, ViewportInfo, VimEngine, VimHost, VimSession,
};
use vim_core::primitives::{AutoPairs, Mode, NodeId, Offset, Pair, Position, SelectionRange};

use crate::bridge::clipboard::MockClipboard;
use crate::bridge::codec::{self, LineIndex};
use crate::bridge::port::TextEditorPort;
use crate::controller::sync::{
    self, begin_entry, Entry, GodotSelection, Pulled, Reason, SelectionMode, SyncHost, SyncPort,
};
use crate::controller::view::{self, PointerEvent, Route};
use crate::multi_cursor::sync::{caret_count_differs, import_carets, write_carets};
use crate::state::sync::{HostSync, SyncRecord};
use crate::state::ShellState;
use crate::testing::MockTextEdit;

const EDITOR_ID: i64 = 1;

/// A local midnight, in Unix seconds.
const MIDNIGHT: u64 = 1_766_600_000;

/// Godot's own CodeEdit pairs (`code_edit.cpp`, constructor).
pub(crate) const GODOT_PAIRS: &[(&str, &str)] =
    &[("(", ")"), ("{", "}"), ("[", "]"), ("\"", "\""), ("'", "'")];

/// The Shader Editor adds a comment pair (`shader_text_editor.cpp`).
pub(crate) const SHADER_PAIRS: &[(&str, &str)] = &[
    ("(", ")"),
    ("{", "}"),
    ("[", "]"),
    ("\"", "\""),
    ("'", "'"),
    ("/*", "*/"),
];

/// `GodotHost` with a `MockTextEdit` where the `Gd<CodeEdit>` was.
struct MockHost {
    editor: MockTextEdit,
    /// The Output dump of the last `:vimdebug trace`.
    trace_dump: Option<String>,
    text_cache: String,
    line_index: LineIndex,
    /// Bumped whenever the text cache changes, for vim-core's drift gate.
    generation: u64,
    /// The editor version the text cache was read at.
    version: u32,
    sync: HostSync,
    /// What `GodotHost` would `godot_warn!` about drift.
    drift_warnings: usize,
    cursor_offset: usize,
    state: ShellState,
    clipboard: MockClipboard,
    scrolloff: i32,
    /// Every request the engine made, in order.
    requests: Vec<HostRequest>,
    /// Answer file requests `Deferred`, as `GodotHost` does.
    defer_files: bool,
    file_requests: Vec<crate::host::file::FileRequest>,
    /// `GodotHost::switched`.
    switched: bool,
    /// Tab switches run inside the key.
    inline_switches: usize,
    /// What `write_resource` put into the tab's Script, in order.
    resource_writes: Vec<String>,
    name_changes: usize,
    pass_undo: crate::effects::pass_undo::PassUndo,
    /// Panic where the next text change would be applied: the engine has
    /// answered and Godot has not been written.
    panic_before_commit: bool,
    /// The system's time; the day starts at [`MIDNIGHT`].
    unix_time: u64,
    of_day_reads: std::cell::Cell<u32>,
}

impl MockHost {
    fn new(text: &str) -> Self {
        let editor = MockTextEdit::new(text);
        let text_cache = editor.get_text();
        let line_index = LineIndex::new(&text_cache);
        let version = editor.get_version();
        Self {
            editor,
            text_cache,
            line_index,
            generation: 0,
            version,
            sync: HostSync::default(),
            drift_warnings: 0,
            cursor_offset: 0,
            state: ShellState::default(),
            clipboard: MockClipboard::new(),
            scrolloff: 0,
            requests: Vec::new(),
            defer_files: false,
            trace_dump: None,
            file_requests: Vec::new(),
            switched: false,
            inline_switches: 0,
            resource_writes: Vec::new(),
            name_changes: 0,
            pass_undo: crate::effects::pass_undo::PassUndo::default(),
            panic_before_commit: false,
            unix_time: MIDNIGHT + 9 * 3600,
            of_day_reads: std::cell::Cell::new(0),
        }
    }

    /// `GodotHost::defer_file_step`, with no unnamed script; the tab's
    /// own file is `res://main.gd`.
    fn defer_file_step(
        &mut self,
        request: Option<&HostRequest>,
        step: crate::host::file::FileStep,
    ) -> Option<RequestDisposition> {
        use crate::host::file::{disposition, Disposition, FileRequest, FileStep, StepFacts};
        let editor = Self::editor_id();
        let retarget = self.switched
            || self
                .file_requests
                .iter()
                .any(|r| r.step == FileStep::Switch)
            || crate::plugin::switch_ahead();
        let facts = StepFacts {
            modified: self.editor.get_version() != self.editor.get_saved_version(),
            unnamed_script: false,
            pending: crate::plugin::pending_for(editor)
                || self.file_requests.iter().any(|r| r.editor == editor),
            any_pending: crate::plugin::any_pending() || !self.file_requests.is_empty(),
            retarget,
        };
        match disposition(step, facts) {
            Disposition::Inline => None,
            Disposition::Refuse(error) => Some(match request {
                Some(request) => RequestDisposition::Completed(crate::host::host_failure(
                    request.id(),
                    error.to_string(),
                )),
                None => {
                    self.state.globals_mut().set_error(error.to_string());
                    RequestDisposition::Deferred
                }
            }),
            Disposition::Defer => {
                self.file_requests.push(FileRequest {
                    request: request.map(HostRequest::id),
                    step,
                    editor,
                    version: self.editor.get_version(),
                    retarget,
                    scope: crate::settings::FileAccessScope::default(),
                    switch: (step == FileStep::Switch)
                        .then(|| request.cloned().map(Box::new))
                        .flatten(),
                });
                Some(RequestDisposition::Deferred)
            }
        }
    }

    /// `GodotHost::queue_close_window`.
    fn queue_close_window(&mut self) {
        let _ = self.defer_file_step(None, crate::host::file::FileStep::Close);
    }

    fn editor_id() -> InstanceId {
        InstanceId::from_i64(EDITOR_ID)
    }

    /// `GodotHost::invalidate_cache`.
    fn invalidate_cache(&mut self) {
        let (text, version) = (self.editor.get_text(), self.editor.get_version());
        self.adopt_text(text, version);
    }

    fn has_pending_undo(&self) -> bool {
        self.state
            .buffer_ref(Self::editor_id())
            .is_some_and(|b| b.undo_store().has_pending())
    }
}

impl Document for MockHost {
    fn text(&self) -> &str {
        &self.text_cache
    }

    fn line_count(&self) -> usize {
        self.line_index.line_count()
    }

    fn offset_to_pos(&self, offset: Offset) -> Option<Position> {
        let lc = self
            .line_index
            .offset_to_line_col(&self.text_cache, offset.get())?;
        Some(Position::from_raw(
            codec::i32_to_usize(lc.line),
            codec::i32_to_usize(lc.col),
        ))
    }

    fn pos_to_offset(&self, pos: Position) -> Option<Offset> {
        let offset = self.line_index.line_col_to_offset(
            &self.text_cache,
            pos.line().get(),
            pos.col().get(),
        )?;
        Some(Offset::new(offset))
    }

    fn text_generation(&self) -> Option<u64> {
        Some(self.generation)
    }
}

impl VimHost for MockHost {
    fn capabilities(&self) -> HostCapabilitySet {
        HostCapabilitySet::FULL
            .with(HostCapability::HostTyping)
            .with(HostCapability::KeepHiddenTarget)
    }

    fn cursor_offset(&self) -> usize {
        self.cursor_offset
    }

    fn viewport(&self) -> ViewportInfo {
        ViewportInfo::new(
            codec::i32_to_usize(self.editor.get_first_visible_line()),
            codec::i32_to_usize(self.editor.get_visible_line_count()),
            80,
        )
        .with_last_line(codec::i32_to_usize(self.editor.last_whole_line()))
    }

    fn selection(&self) -> Option<SelectionRange> {
        self.state
            .buffer_ref(Self::editor_id())
            .and_then(|b| b.visual())
            .map(|vs| SelectionRange::new(vs.anchor, vs.head))
    }

    fn providers(&self) -> Providers<'_> {
        let providers = Providers::default().with_fold(&self.editor);
        if self.editor.types_as_godot() {
            providers.with_indent(&self.editor)
        } else {
            providers
        }
    }

    fn apply_effects(&mut self, effects: &[Effect]) {
        if effects.is_empty() {
            return;
        }
        let has_text_mutation = effects.iter().any(Effect::is_text_mutation);
        if has_text_mutation && std::mem::take(&mut self.panic_before_commit) {
            panic!("injected: before the text commit");
        }
        let line_index_hint = if has_text_mutation {
            None
        } else {
            Some(self.line_index.clone())
        };
        let cursor_count = codec::i32_to_usize(self.editor.get_caret_count().max(1));
        crate::effects::dispatch(
            effects.to_vec(),
            &mut self.editor,
            crate::effects::DispatchContext {
                state: &mut self.state,
                editor_id: Self::editor_id(),
                line_index_hint,
                scrolloff: self.sync.effect_scrolloff(self.scrolloff),
                highlight_yank_duration_ms: 0,
                clipboard: &mut self.clipboard,
                cursor_count,
                pass_undo: self.sync.entry_open.then_some(&mut self.pass_undo),
            },
            &self.text_cache,
        );
        if has_text_mutation {
            // Counted as `GodotHost::apply_effects` reads it.
            crate::controller::perf::count(|c| c.text_reads += 1);
            self.text_cache = self.editor.get_text();
            self.line_index = LineIndex::new(&self.text_cache);
            self.generation += 1;
            self.version = self.editor.get_version();
        }
        self.cursor_offset = self.line_index.line_col_to_byte(
            &self.text_cache,
            self.editor.get_caret_line(),
            self.editor.get_caret_column(),
        );
        if self.sync.entry_open {
            if let Some(target) = sync::cursor_target(effects) {
                self.sync.cursor_written = Some(target);
            }
        }
    }

    /// `GodotHost::type_key`: the mock types a replayed key when it models
    /// Godot's typing (`Harness::godot_typing`).
    fn type_key(
        &mut self,
        request: &vim_core::execution::HostTypeRequest,
    ) -> vim_core::execution::HostTypeOutcome {
        use vim_core::execution::HostTypeOutcome;
        let entry_open = self.sync.entry_open;
        let Self {
            editor,
            pass_undo,
            text_cache,
            line_index,
            ..
        } = self;
        let outcome = crate::bridge::host_typing::type_key(
            editor,
            true,
            request,
            |editor| {
                if entry_open {
                    pass_undo.open(editor);
                }
            },
            &|line| line_index.line_col_to_byte(text_cache, line, 0),
        );
        if let HostTypeOutcome::Typed(edit) = &outcome {
            let (start, end) = (edit.deleted().start().get(), edit.deleted().end().get());
            let mut text = std::mem::take(&mut self.text_cache);
            text.replace_range(start..end, edit.inserted().as_str());
            assert_eq!(
                text,
                self.editor.get_text(),
                "the typed edit spliced into the cache"
            );
            let version = self.editor.get_version();
            self.adopt_text(text, version);
            self.refresh_view();
        }
        outcome
    }

    fn record_internal_undo_node(&mut self, node_id: NodeId, text_before: &str) {
        self.state.buffer(Self::editor_id()).record_undo_node(
            node_id,
            text_before,
            &self.text_cache,
        );
        if self.sync.drift.record() {
            self.drift_warnings += 1;
        }
    }

    fn handle_request(&mut self, request: &HostRequest) -> RequestDisposition {
        self.requests.push(request.clone());
        if self.defer_files {
            let step = crate::host::file::file_step(request, |path| {
                crate::host::file::names_own(path, Some("res://main.gd"), "/project/")
            });
            if let Some(step) = step {
                if let Some(disposition) = self.defer_file_step(Some(request), step) {
                    return disposition;
                }
                if step == crate::host::file::FileStep::Switch {
                    self.switched = true;
                    self.inline_switches += 1;
                    return RequestDisposition::Completed(crate::host::host_success(request.id()));
                }
            }
        }
        // `host::dispatch` hands a registry action to the plugin and succeeds.
        if let HostRequest::RunAction { name, .. } = request {
            if crate::actions::action::is_registry_name(name) {
                return RequestDisposition::Completed(crate::host::host_success(request.id()));
            }
        }
        // As `GodotHost::handle_request` answers it, with the dump kept.
        if let HostRequest::CustomExCommand { command, .. } = request {
            if let Some((result, dump)) = crate::controller::vimdebug::answer_host_command(
                &mut self.state,
                Self::editor_id(),
                request.id(),
                command,
            ) {
                self.trace_dump = dump;
                return RequestDisposition::Completed(result);
            }
        }
        // A no-op in `host::dispatch` too: the command line is read from the engine.
        if matches!(request, HostRequest::SyncCommandLine { .. }) {
            return RequestDisposition::Completed(crate::host::host_success(request.id()));
        }
        RequestDisposition::Completed(HostResult::Failure {
            id: request.id(),
            error: "not modelled by MockHost".into(),
        })
    }
}

impl SyncPort for MockTextEdit {
    fn version(&self) -> u32 {
        self.get_version()
    }

    fn saved_version(&self) -> u32 {
        self.get_saved_version()
    }

    fn has_undo(&self) -> bool {
        MockTextEdit::has_undo(self)
    }

    fn has_redo(&self) -> bool {
        MockTextEdit::has_redo(self)
    }

    /// Counted as `code_edit_ext::read_text` counts the CodeEdit's read.
    fn text(&self) -> String {
        crate::controller::perf::count(|c| c.text_reads += 1);
        self.get_text()
    }

    fn caret(&self) -> (i32, i32) {
        (self.get_caret_line(), self.get_caret_column())
    }

    /// `TextEdit::select` leaves the selection mode alone, so a selection a
    /// test makes reads as Godot's programmatic one unless the test sets it.
    fn selection(&self) -> Option<GodotSelection> {
        let (line, col, origin) = self.carets_with_selection().into_iter().next()?;
        origin.map(|origin| GodotSelection {
            origin,
            caret: (line, col),
            mode: self.selection_mode,
        })
    }

    fn remove_secondary_carets(&mut self) {
        TextEditorPort::remove_secondary_carets(self);
    }

    fn select(&mut self, origin: (i32, i32), caret: (i32, i32)) {
        TextEditorPort::select(
            self,
            crate::types::CharLineCol::new(origin.0, origin.1),
            crate::types::CharLineCol::new(caret.0, caret.1),
        );
    }

    fn deselect(&mut self) {
        TextEditorPort::deselect(self);
    }

    fn set_caret(&mut self, caret: (i32, i32)) {
        self.set_caret_line(caret.0);
        self.set_caret_column(caret.1);
    }

    fn tag_saved_version(&mut self) {
        MockTextEdit::tag_saved_version(self);
    }

    fn left_button_held(&self) -> bool {
        self.left_button_held
    }

    fn indent(&self) -> crate::controller::indent::Indent {
        self.indent
    }

    fn popup_open(&self) -> bool {
        self.popup_open
    }

    fn take_popup_opened(&mut self) -> bool {
        std::mem::take(&mut self.popup_opened)
    }
}

impl SyncHost for MockHost {
    type Port = MockTextEdit;

    fn port(&self) -> &MockTextEdit {
        &self.editor
    }

    fn port_mut(&mut self) -> &mut MockTextEdit {
        &mut self.editor
    }

    fn host_sync(&mut self) -> &mut HostSync {
        &mut self.sync
    }

    fn sync_record(&mut self) -> &mut SyncRecord {
        self.state.buffer(Self::editor_id()).sync_mut()
    }

    fn buffer_state(&self) -> Option<&crate::state::buffer::BufferState> {
        self.state.buffer_ref(Self::editor_id())
    }

    fn has_pending_undo(&self) -> bool {
        MockHost::has_pending_undo(self)
    }

    fn clear_undo_store(&mut self) {
        self.state
            .buffer(Self::editor_id())
            .undo_store_mut()
            .clear();
    }

    fn record_undo_node(&mut self, node: NodeId, before: &str, after: &str) {
        self.state
            .buffer(Self::editor_id())
            .record_undo_node(node, before, after);
    }

    fn begin_undo_entry(&mut self) {
        self.state.buffer(Self::editor_id()).begin_undo_entry();
    }

    fn unix_time(&self) -> u64 {
        self.unix_time
    }

    fn time_of_day(&self) -> u64 {
        self.of_day_reads.set(self.of_day_reads.get() + 1);
        (self.unix_time - MIDNIGHT) % (24 * 3600)
    }

    fn agreed_version(&self) -> u32 {
        self.version
    }

    fn set_agreed_version(&mut self, version: u32) {
        self.version = version;
    }

    fn adopt_text(&mut self, text: String, version: u32) {
        self.line_index = LineIndex::new(&text);
        self.text_cache = text;
        self.version = version;
        self.generation += 1;
    }

    fn configure_pass(&mut self, _mode: Mode, scrolloff: i32) {
        self.scrolloff = scrolloff;
    }

    fn refresh_view(&mut self) {
        self.cursor_offset = self.line_index.line_col_to_byte(
            &self.text_cache,
            self.editor.get_caret_line(),
            self.editor.get_caret_column(),
        );
    }

    fn snapshot_pass_start(&mut self) {}

    fn shell_state(&mut self) -> &mut ShellState {
        &mut self.state
    }

    /// `file::write_resource` for a script tab.
    fn write_resource(&mut self, text: &str) {
        self.resource_writes.push(text.to_owned());
    }

    fn notify_name_changed(&mut self) {
        self.name_changes += 1;
    }

    fn end_pass_undo(&mut self) {
        self.pass_undo.close(&mut self.editor);
    }

    fn line_index(&self) -> &LineIndex {
        &self.line_index
    }

    fn set_cursor_offset(&mut self, offset: usize) {
        self.cursor_offset = offset;
    }

    fn with_editor<R>(
        &mut self,
        f: impl FnOnce(&mut dyn TextEditorPort, &mut crate::state::buffer::BufferState) -> R,
    ) -> R {
        f(&mut self.editor, self.state.buffer(Self::editor_id()))
    }
}

/// One attached editor: keys go through the same steps as a key that reaches
/// the engine in `controller::process::process_cycle_impl`.
pub(crate) struct Harness {
    session: VimSession<MockHost>,
    /// Pending undo groups `finish_undo_entry` had to throw away.
    orphaned_undo_groups: usize,
    /// Where the last press put the caret: a drag selects from there.
    press_at: (i32, i32),
    /// Each engine pass is followed by the completion popup
    /// ([`Self::follow_completion`]).
    follows: bool,
}

impl Harness {
    /// A tab-indented buffer in Normal mode with the caret at (0, 0), as
    /// `VimController::new` and `attach_session` set the engine up.
    pub(crate) fn new(text: &str) -> Self {
        Self::with_engine(VimEngine::new(), text)
    }

    /// The same on `engine`, such as one a controller loaded configs into.
    pub(crate) fn with_engine(mut engine: VimEngine, text: &str) -> Self {
        crate::controller::indent::own_options(&mut engine);
        let opts = engine.options_mut();
        opts.set_undolevels(Some(crate::state::undo_store::DEFAULT_UNDOLEVELS));
        // `sync_indent_from_editor` with Godot's defaults.
        opts.set_expandtab(false);
        opts.set_shiftwidth(4);
        opts.set_tabstop(4);
        let mut session = VimSession::from_parts(engine, MockHost::new(text));
        let initial = session.host().text().to_owned();
        session.engine_mut().set_shadow_text(initial);
        Self {
            session,
            orphaned_undo_groups: 0,
            press_at: (0, 0),
            follows: false,
        }
    }

    /// The engine, with what the keys left in it.
    pub(crate) fn into_engine(self) -> VimEngine {
        self.session.into_parts().0
    }

    /// `:w`, `:q` and `:wq` answered `Deferred`, for the file-op queue.
    pub(crate) fn deferring_files(text: &str) -> Self {
        let mut harness = Self::new(text);
        harness.session.host_mut().defer_files = true;
        harness
    }

    /// From here on `:w` is answered `Deferred`, as `GodotHost` does.
    pub(crate) fn defer_files(&mut self) {
        self.session.host_mut().defer_files = true;
    }

    /// The file-op queue runs the `:w` that waits: Godot's save tags the
    /// version, then the engine gets its answer. Returns whether one waited.
    pub(crate) fn run_write(&mut self) -> bool {
        let requests = self.take_file_requests();
        for request in &requests {
            self.godot_save();
            if let Some(id) = request.request {
                self.complete_file_request(&crate::host::host_success(id));
            }
        }
        !requests.is_empty()
    }

    /// Another buffer gets the engine and this one takes it back, with
    /// `away` done to this editor meanwhile: `VimController::leave_buffer`,
    /// `restore_buffer_engine_state` and `attach_session`.
    pub(crate) fn visit_other_buffer(&mut self, away: impl FnOnce(&mut MockTextEdit)) -> Pulled {
        self.detach_like();
        self.leave_buffer();
        let caret = self.session.host().cursor_offset;
        let engine = self.session.engine_mut();
        let left = engine.on_buffer_leave(caret);
        engine.on_buffer_enter(vim_core::execution::BufferLocalState::default());
        away(&mut self.session.host_mut().editor);
        let engine = self.session.engine_mut();
        let _ = engine.on_buffer_leave(0);
        engine.on_buffer_enter(left);
        let agreed = self.agreed_text();
        self.session.engine_mut().set_shadow_text(agreed);
        self.attach_pull()
    }

    /// The id of the editor the harness stands for.
    pub(crate) fn editor_id() -> InstanceId {
        MockHost::editor_id()
    }

    pub(crate) fn take_file_requests(&mut self) -> Vec<crate::host::file::FileRequest> {
        self.session.host_mut().switched = false;
        std::mem::take(&mut self.session.host_mut().file_requests)
    }

    /// Tab switches the host ran inside the key.
    pub(crate) fn inline_switches(&self) -> usize {
        self.session.host().inline_switches
    }

    /// `VimController::cancel_file_request`.
    pub(crate) fn cancel_file_request(&mut self, id: vim_core::execution::HostRequestId) {
        let mut entry = begin_entry(&mut self.session, Reason::Request);
        import_carets(&mut entry);
        let _ = entry.cancel_request(id);
        write_carets(&mut entry);
        drop(entry);
        self.finish_entry();
    }

    /// `VimController::complete_file_request`.
    pub(crate) fn complete_file_request(&mut self, result: &HostResult) -> bool {
        let mut entry = begin_entry(&mut self.session, Reason::Request);
        let answered = sync::complete_once(&mut entry, result).is_some();
        write_carets(&mut entry);
        if let Some(message) = sync::success_message(result).filter(|_| answered) {
            entry
                .host_mut()
                .state
                .globals_mut()
                .set_message(message.clone());
        }
        drop(entry);
        self.finish_entry();
        answered
    }

    /// `VimController::remove_file_request`.
    pub(crate) fn remove_file_request(&mut self, id: vim_core::execution::HostRequestId) -> bool {
        sync::forget_file_request(self.session.engine_mut(), id)
    }

    /// The engine's side of `VimController::detach_session`.
    pub(crate) fn leave_buffer(&mut self) {
        sync::leave_held_keys(self.session.engine_mut());
    }

    /// `VimController::force_cleanup_without_editor`'s engine reset.
    pub(crate) fn emergency_reset(&mut self) {
        self.session.engine_mut().emergency_reset();
    }

    pub(crate) fn has_pending_request(&self, id: vim_core::execution::HostRequestId) -> bool {
        self.session.engine().has_pending_host_request(id)
    }

    /// The Esc pipeline of a detach: `VimController::exit_mode_via_pipeline`.
    pub(crate) fn escape_pipeline(&mut self) {
        let mut entry = begin_entry(&mut self.session, Reason::Escape);
        for _ in 0..5 {
            if crate::controller::left_to_normal(entry.engine()) {
                break;
            }
            let _ = run_key(&mut entry, vim_core::keymap::KeyEvent::escape());
        }
        drop(entry);
        self.finish_entry();
    }

    /// Godot's auto-pairs on with these pairs: vim-core gets the
    /// single-character ones (`VimController::sync_auto_pairs`).
    pub(crate) fn with_auto_pairs(text: &str, pairs: &[(&str, &str)]) -> Self {
        let mut harness = Self::new(text);
        let engine_pairs: Vec<Pair> = pairs
            .iter()
            .filter_map(|(open, close)| {
                let mut o = open.chars();
                let mut c = close.chars();
                match (o.next(), o.next(), c.next(), c.next()) {
                    (Some(open), None, Some(close), None) => Some(Pair { open, close }),
                    _ => None,
                }
            })
            .collect();
        harness
            .session
            .engine_mut()
            .options_mut()
            .set_auto_pairs(Some(AutoPairs {
                pairs: engine_pairs.into(),
            }));
        harness
    }

    /// Godot types in Insert mode as the script editor does
    /// (`GodotTypes::gdscript`, tabs).
    pub(crate) fn godot_typing(text: &str) -> Self {
        let mut harness = Self::new(text);
        harness
            .editor_mut()
            .set_godot_types(crate::testing::mock_text_edit::GodotTypes::gdscript(
                false, 4,
            ));
        harness
    }

    /// [`Self::godot_typing`] with `config` sourced, as a user vimrc.
    pub(crate) fn godot_typing_with(config: &str, text: &str) -> Self {
        let mut engine = VimEngine::new();
        let _ = crate::config::source_text(&mut engine, config);
        let mut harness = Self::with_engine(engine, text);
        harness
            .editor_mut()
            .set_godot_types(crate::testing::mock_text_edit::GodotTypes::gdscript(
                false, 4,
            ));
        harness
    }

    /// The buffer is left as `detach` leaves it: the prefix Godot typed is
    /// kept, the mapping timeout runs, then the mode exits.
    pub(crate) fn detach_like(&mut self) {
        let mut entry = begin_entry(&mut self.session, Reason::Timeout);
        entry.engine_mut().commit_host_prefix();
        drop(entry);
        self.finish_entry();
        self.timeout();
        self.escape_pipeline();
    }

    /// Keys routed as `process_cycle` routes them: a key the engine leaves
    /// to Godot in Insert mode is noted and Godot types it, and the deferred
    /// `caret_changed` that follows runs before the next key.
    pub(crate) fn type_keys(&mut self, keys: &str) {
        self.type_keys_with(keys, true);
    }

    /// [`Self::type_keys`] with every key in one frame: no `caret_changed`
    /// runs between them, so each key's pull takes the key before it.
    pub(crate) fn type_keys_fast(&mut self, keys: &str) {
        self.type_keys_with(keys, false);
    }

    fn type_keys_with(&mut self, keys: &str, deferred: bool) {
        for key in parse_keys_from_string(keys) {
            let session = &mut self.session;
            session.host_mut().state.globals_mut().clear_message();
            let mut entry = begin_entry(session, Reason::Key);
            let (engine_key, typed) = host_types(&mut entry, key);
            let Some(typed) = typed else {
                let before = pass_start(&entry);
                let result = run_key(&mut entry, engine_key);
                if self.follows {
                    follow_pass(&mut entry, &before, key.as_char(), result.typed);
                }
                drop(entry);
                self.finish_entry();
                continue;
            };
            let mode = entry.engine().mode();
            let popup = entry.host().port().popup_open();
            sync::note_host_key(
                &mut entry,
                mode.is_insert() || mode.is_replace(),
                popup,
                Some(typed),
            );
            drop(entry);
            self.finish_entry();
            godot_handles(self.editor_mut(), key);
            if deferred && !sync::view_is_agreed(self.session.host_mut()) {
                self.caret_step(Route::Caret);
            }
        }
    }

    /// The editor lost focus: `VimController::note_focus_lost`.
    pub(crate) fn focus_lost(&mut self) {
        sync::note_focus_lost(&mut self.session);
    }

    /// Read-backs that found Godot's caret elsewhere.
    pub(crate) fn read_backs(&self) -> u64 {
        self.session.host().sync.read_backs
    }

    /// One entry that writes the caret to each of `targets` (line, column),
    /// then runs `end` with the entry still open, as a key's last effect.
    pub(crate) fn caret_writes(
        &mut self,
        targets: &[(i32, i32)],
        end: impl FnOnce(&mut MockTextEdit),
    ) -> u64 {
        let mut entry = begin_entry(&mut self.session, Reason::Key);
        for &(line, col) in targets {
            let text = entry.host().text().to_owned();
            let offset = LineIndex::new(&text).line_col_to_byte(&text, line, col);
            entry.host_mut().apply_effects(&[Effect::SetCursor {
                offset: Offset::new(offset),
            }]);
        }
        let mid_key = entry.host().sync.read_backs;
        end(&mut entry.host_mut().editor);
        drop(entry);
        self.finish_entry();
        mid_key
    }

    /// Feed keys in Vim notation, one engine pass per key. Fails on an
    /// empty complex operation, which would chain Godot's undo.
    pub(crate) fn feed(&mut self, keys: &str) {
        for key in parse_keys_from_string(keys) {
            let session = &mut self.session;
            session.host_mut().state.globals_mut().clear_message();
            let mut entry = begin_entry(session, Reason::Key);
            let _ = run_key(&mut entry, key);
            drop(entry);
            self.finish_entry();
        }
    }

    /// [`Self::feed`], each key armed with the panel layer's editor keys
    /// as `VimController::process_cycle` does.
    pub(crate) fn feed_with_editor_keys(
        &mut self,
        keys: &str,
        mappings: &mut crate::controller::EditorKeyMappings,
    ) {
        for key in parse_keys_from_string(keys) {
            let quiet = mappings.arm(self.session.engine_mut(), key);
            let session = &mut self.session;
            session.host_mut().state.globals_mut().clear_message();
            session
                .host_mut()
                .state
                .globals_mut()
                .set_quiet_action(quiet);
            let mut entry = begin_entry(session, Reason::Key);
            let _ = run_key(&mut entry, key);
            drop(entry);
            self.finish_entry();
            mappings.disarm(self.session.engine_mut());
            self.session
                .host_mut()
                .state
                .globals_mut()
                .set_quiet_action(None);
        }
    }

    /// A popup key while a mapping prefix may be pending, as
    /// `process_cycle_impl` takes it: a key that does not continue the
    /// prefix flushes it first, inside the same entry.
    pub(crate) fn popup_key(&mut self, keys: &str) {
        let [key] = parse_keys_from_string(keys)[..] else {
            panic!("one key: {keys}");
        };
        let mut entry = begin_entry(&mut self.session, Reason::Key);
        if entry.engine().has_pending_mapping()
            && !crate::controller::completion::continues_pending_mapping(entry.engine(), key)
        {
            if entry.engine().has_host_prefix() {
                entry.engine_mut().commit_host_prefix();
            } else {
                import_carets(&mut entry);
                let result = entry.process_timeout();
                write_carets(&mut entry);
                run_window_actions(&mut entry, &result);
            }
        }
        let _ = run_key(&mut entry, key);
        drop(entry);
        self.finish_entry();
    }

    /// Keys after a path took Godot's text into the cache without
    /// reconciling it, so vim-core's drift gate finds the change.
    pub(crate) fn feed_after_silent_refresh(&mut self, keys: &str) {
        self.session.host_mut().invalidate_cache();
        for key in parse_keys_from_string(keys) {
            let _ = self.session.process_key(key);
            self.finish_entry();
        }
    }

    /// `VimController::pull_on_attach`, on the buffer as it was left.
    pub(crate) fn attach_pull(&mut self) -> Pulled {
        let pulled = sync::pull_now(&mut self.session, Reason::Attach);
        self.finish_undo_entry();
        pulled
    }

    /// `VimController::note_host_key`.
    pub(crate) fn note_host_key(&mut self, insert_like: bool, popup_open: bool) {
        sync::note_host_key(&mut self.session, insert_like, popup_open, None);
    }

    /// From here on `finish_engine_pass`'s completion follow runs too, with
    /// the popup open.
    pub(crate) fn follow_completion(&mut self) {
        self.follows = true;
        self.editor_mut().popup_open = true;
    }

    /// The mapping timer fired: `VimController::resolve_mapping_timeout`,
    /// which leaves the status line as the last key left it.
    pub(crate) fn timeout(&mut self) {
        let mut entry = begin_entry(&mut self.session, Reason::Timeout);
        let before = pass_start(&entry);
        import_carets(&mut entry);
        let result = entry.process_timeout();
        write_carets(&mut entry);
        if self.follows {
            follow_pass(&mut entry, &before, None, result.typed);
        }
        run_window_actions(&mut entry, &result);
        drop(entry);
        self.finish_entry();
    }

    /// Godot's indent for this editor changed (Editor Settings, or Edit >
    /// Indentation): the CodeEdit's getters return `indent` from now on.
    pub(crate) fn set_godot_indent(&mut self, indent: crate::controller::indent::Indent) {
        self.session.host_mut().editor.indent = indent;
    }

    /// A config sourced between entries, as `:source` and a Mapping Dialog
    /// save run it (`VimController::load_config`, no entry open).
    pub(crate) fn source_between_entries(&mut self, text: &str) {
        let _ = crate::config::source_text(self.session.engine_mut(), text);
    }

    /// The engine's effective indent.
    pub(crate) fn engine_indent(&self) -> crate::controller::indent::Indent {
        crate::controller::indent::Indent::of_engine(self.session.engine())
    }

    /// An entry opened while another is open.
    pub(crate) fn nested_entry(&mut self) {
        let mut outer = begin_entry(&mut self.session, Reason::Key);
        let _inner = begin_entry(&mut outer, Reason::Timeout);
    }

    fn finish_entry(&mut self) {
        self.finish_undo_entry();
        assert_eq!(
            self.editor().empty_complex_pairs(),
            0,
            "empty complex operation"
        );
    }

    /// `GodotHost::finish_undo_entry`, counted instead of logged.
    fn finish_undo_entry(&mut self) {
        let (engine, host) = self.session.engine_and_host_mut();
        let undolevels = engine.options().undolevels();
        let tree = engine.undo_tree_mut();
        let store = host.state.buffer(MockHost::editor_id()).undo_store_mut();
        if !tree.has_pending_group() && store.has_pending() {
            store.take_pending_text();
            self.orphaned_undo_groups += 1;
        }
        store.set_undolevels(undolevels);
        let pruned = tree.take_pruned_ids();
        host.state
            .buffer(MockHost::editor_id())
            .finish_undo_entry(&pruned, |id| tree.node_info(id).map(|n| n.sequence()));
    }

    /// A left-button event as `GodotVimCore::handle_pointer` takes it,
    /// before Godot handles it. `mode` is Godot's selection mode then.
    pub(crate) fn pointer(&mut self, event: PointerEvent, mode: SelectionMode) {
        match event {
            PointerEvent::Press => self.editor_mut().left_button_held = true,
            PointerEvent::Release => self.editor_mut().left_button_held = false,
            PointerEvent::Motion => {}
        }
        let in_visual = self.session.engine().mode().is_visual_or_select();
        let gesture = &mut self.session.host_mut().sync.gesture;
        if view::record_pointer(gesture, event, mode, in_visual) {
            let mut entry = begin_entry(&mut self.session, Reason::Caret);
            view::click_out(&mut entry);
            write_carets(&mut entry);
            drop(entry);
            self.finish_entry();
        }
    }

    /// Attached while the left button is down (`VimController::seed_pointer`),
    /// as a click on a script tab or the script list does.
    pub(crate) fn attach_with_button_down(&mut self) {
        self.editor_mut().left_button_held = true;
        self.session.host_mut().sync.gesture = crate::state::sync::PointerGesture::pressed();
    }

    /// The left button comes up over another control: the editor never
    /// sees the release.
    pub(crate) fn release_elsewhere(&mut self) {
        self.editor_mut().left_button_held = false;
    }

    pub(crate) fn gesture(&self) -> crate::state::sync::PointerGesture {
        self.session.host().sync.gesture
    }

    /// `VimController::caret_step`.
    pub(crate) fn caret_step(&mut self, route: Route) {
        let mut entry = begin_entry(&mut self.session, Reason::Caret);
        let changed = view::caret_step(&mut entry, route);
        import_carets(&mut entry);
        if changed {
            write_carets(&mut entry);
        }
        drop(entry);
        self.finish_entry();
    }

    /// A left press at (line, column): the gesture sees it first, then
    /// TextEdit drops the selection and moves the caret, then the deferred
    /// `caret_changed` runs if anything moved.
    pub(crate) fn press(&mut self, line: i32, col: i32) {
        self.pointer(PointerEvent::Press, SelectionMode::None);
        let before = (self.caret(), self.editor().has_selection());
        let editor = &mut self.session.host_mut().editor;
        TextEditorPort::remove_secondary_carets(editor);
        TextEditorPort::deselect(editor);
        editor.set_caret_line(line);
        editor.set_caret_column(col);
        self.press_at = self.caret();
        if (self.caret(), self.editor().has_selection()) != before {
            self.caret_step(Route::Caret);
        }
    }

    /// A left click at (line, column).
    pub(crate) fn click(&mut self, line: i32, col: i32) {
        self.press(line, col);
        self.release(SelectionMode::Pointer);
    }

    /// An Alt+click (`text_edit.cpp` `gui_input`): it removes the caret it is
    /// on, or on whose selection it is, unless that is the only one; anywhere
    /// else it adds one.
    pub(crate) fn alt_click(&mut self, line: i32, col: i32) {
        self.pointer(PointerEvent::Press, SelectionMode::None);
        let editor = &mut self.session.host_mut().editor;
        let carets = editor.carets_with_selection();
        let on = carets.iter().position(|&(l, c, origin)| {
            let (caret, origin) = ((l, c), origin.unwrap_or((l, c)));
            (caret.min(origin)..=caret.max(origin)).contains(&(line, col))
        });
        match on {
            Some(caret) if carets.len() > 1 => editor.remove_caret(codec::usize_to_i32(caret)),
            Some(_) => {}
            None => {
                editor.add_caret(line, col);
            }
        }
        self.caret_changed();
        self.release(SelectionMode::None);
    }

    /// Godot's own add-caret command: the main caret stays.
    pub(crate) fn godot_add_caret(&mut self, line: i32, col: i32) {
        self.session.host_mut().editor.add_caret(line, col);
        self.caret_changed();
    }

    /// `GodotVimCore::on_caret_changed_impl`.
    fn caret_changed(&mut self) {
        if !sync::view_is_agreed(self.session.host_mut()) {
            self.caret_step(Route::Caret);
        } else if caret_count_differs(&mut self.session) {
            let mut entry = begin_entry(&mut self.session, Reason::Caret);
            import_carets(&mut entry);
            drop(entry);
            self.finish_entry();
        }
    }

    /// The Visual area the host tells vim-core, as `(anchor, head)` bytes.
    pub(crate) fn kept_area(&self) -> Option<(usize, usize)> {
        let area = VimHost::selection(self.session.host())?;
        Some((area.anchor().get(), area.head().get()))
    }

    /// Motion with the button held to (line, column): TextEdit selects from
    /// the press point, which `select` drops when the two meet.
    pub(crate) fn drag(&mut self, line: i32, col: i32, mode: SelectionMode) {
        self.pointer(PointerEvent::Motion, mode);
        let origin = self.press_at;
        SyncPort::select(&mut self.session.host_mut().editor, origin, (line, col));
        self.caret_step(Route::Caret);
    }

    /// The same as Godot 4.5 extends it: from the selection's current
    /// origin, which may be one godot-vim drew.
    pub(crate) fn drag_from_origin(&mut self, line: i32, col: i32, mode: SelectionMode) {
        self.pointer(PointerEvent::Motion, mode);
        let origin = self.selection().map_or(self.press_at, |(origin, _)| origin);
        SyncPort::select(&mut self.session.host_mut().editor, origin, (line, col));
        self.caret_step(Route::Caret);
    }

    /// The release, then the caret step deferred from it.
    pub(crate) fn release(&mut self, mode: SelectionMode) {
        self.pointer(PointerEvent::Release, mode);
        self.caret_step(Route::Release);
    }

    /// A click on a line number (`code_edit.cpp@4.7:3350-3357`): the press
    /// selects the line in LINE mode, its `caret_changed` runs before the
    /// release, and the release reads the mode only while a selection is
    /// left, as `GodotVimCore::handle_pointer` does.
    pub(crate) fn number_click(&mut self, line: i32) {
        self.pointer(PointerEvent::Press, SelectionMode::None);
        let before = (self.caret(), self.editor().has_selection());
        let editor = &mut self.session.host_mut().editor;
        TextEditorPort::remove_secondary_carets(editor);
        editor.selection_mode = SelectionMode::Line;
        let end = if line == editor.get_line_count() - 1 {
            (line, i32::MAX)
        } else {
            (line + 1, 0)
        };
        SyncPort::select(editor, (line, 0), end);
        if (self.caret(), self.editor().has_selection()) != before {
            self.caret_step(Route::Caret);
        }
        let mode = SyncPort::selection(self.editor()).map_or(SelectionMode::None, |s| s.mode);
        self.release(mode);
    }

    /// Godot's own selection (Find bar, Select All), then `caret_changed`.
    pub(crate) fn godot_select(&mut self, origin: (i32, i32), caret: (i32, i32)) {
        SyncPort::select(&mut self.session.host_mut().editor, origin, caret);
        self.caret_step(Route::Caret);
    }

    /// Godot's selection as origin and caret, if any.
    pub(crate) fn selection(&self) -> Option<((i32, i32), (i32, i32))> {
        SyncPort::selection(self.editor()).map(|s| (s.origin, s.caret))
    }

    pub(crate) fn jumplist_len(&self) -> usize {
        self.session.engine().state().jump_list().len()
    }

    pub(crate) fn register(&self, name: char) -> Option<String> {
        let name = vim_core::primitives::RegisterName::new(name)?;
        let content = self.session.engine().state().registers().get(name)?;
        Some(content.text().to_owned())
    }

    pub(crate) fn register_motion(&self, name: char) -> Option<vim_core::primitives::MotionType> {
        let name = vim_core::primitives::RegisterName::new(name)?;
        let content = self.session.engine().state().registers().get(name)?;
        Some(content.motion_type())
    }

    pub(crate) fn pending_requests(&self) -> usize {
        self.session.pending_request_count()
    }

    /// Move Godot's caret, as a click does, without telling the engine.
    pub(crate) fn place_caret(&mut self, line: i32, col: i32) {
        let editor = &mut self.session.host_mut().editor;
        editor.set_caret_line(line);
        editor.set_caret_column(col);
    }

    /// An edit Godot makes on its own (a completion it accepts itself, a
    /// paste, a refactor) that nothing reports before the next key.
    pub(crate) fn godot_edit(&mut self, edit: impl FnOnce(&mut MockTextEdit)) {
        edit(&mut self.session.host_mut().editor);
    }

    /// The same edit, then the deferred `text_changed` signal:
    /// `GodotVimCore::on_text_changed` and `VimController::pull_signal`.
    pub(crate) fn godot_edit_notified(&mut self, edit: impl FnOnce(&mut MockTextEdit)) {
        self.godot_edit(edit);
        self.pull_signal();
    }

    /// The deferred `text_changed` signal on its own.
    pub(crate) fn pull_signal(&mut self) -> Pulled {
        sync::pull_now(&mut self.session, Reason::Signal)
    }

    /// The deferred `text_set` signal, Godot's history kept:
    /// `VimController::reconcile_text_set`.
    pub(crate) fn text_set_signal(&mut self) -> Pulled {
        sync::pull_text_set(&mut self.session)
    }

    /// `Ctrl+S`: Godot tags the saved version and changes no text.
    pub(crate) fn godot_save(&mut self) {
        self.session.host_mut().editor.tag_saved_version();
    }

    /// godot-vim tags the buffer saved itself (`:q!` in a text tab), as
    /// `GodotHost::handle_request` notes it.
    pub(crate) fn self_tag(&mut self) {
        self.session.host_mut().editor.tag_saved_version();
        sync::note_self_tag(self.session.host_mut());
    }

    /// `:e!` from the file-op queue: `file::reload` puts `disk` in with
    /// `set_text` (one undoable operation, caret to (0, 0)) and tags it,
    /// then `VimController::pull_reload`.
    pub(crate) fn reload(&mut self, disk: &str) -> Pulled {
        let editor = &mut self.session.host_mut().editor;
        let last = editor.get_line_count() - 1;
        let end = editor.get_line(last).chars().count() as i32;
        editor.begin_complex_operation();
        editor.remove_text(0, 0, last, end);
        editor.insert_text(disk, 0, 0);
        editor.end_complex_operation();
        editor.set_caret_line(0);
        editor.set_caret_column(0);
        editor.tag_saved_version();
        let pulled = sync::pull_reload(&mut self.session);
        self.finish_undo_entry();
        pulled
    }

    /// `:earlier {count}f` would walk this many undo steps back to a save.
    pub(crate) fn steps_to_save(&self, count: usize) -> Option<u32> {
        self.session
            .engine()
            .undo_tree()
            .earlier_by_saves(count)
            .map(|(steps, _)| steps)
    }

    /// Ctrl+Z or Edit > Undo: Godot's own `undo()`, then `text_changed`.
    pub(crate) fn godot_undo(&mut self) {
        self.godot_edit_notified(MockTextEdit::undo);
    }

    /// Ctrl+Shift+Z or Edit > Redo: Godot's own `redo()`, then `text_changed`.
    pub(crate) fn godot_redo(&mut self) {
        self.godot_edit_notified(MockTextEdit::redo);
    }

    fn buffer_state(&self) -> &crate::state::buffer::BufferState {
        self.session
            .host()
            .state
            .buffer_ref(MockHost::editor_id())
            .expect("the buffer's state")
    }

    /// The buffer's undo journal.
    pub(crate) fn journal(&self) -> &crate::state::undo_journal::Journal {
        &self.buffer_state().sync().journal
    }

    pub(crate) fn journal_mut(&mut self) -> &mut crate::state::undo_journal::Journal {
        &mut self
            .session
            .host_mut()
            .state
            .buffer(MockHost::editor_id())
            .sync_mut()
            .journal
    }

    pub(crate) fn undo_counters(&self) -> crate::state::undo_journal::UndoCounters {
        self.journal().counters
    }

    /// How often the time of day was read.
    pub(crate) fn time_of_day_reads(&self) -> u32 {
        self.session.host().of_day_reads.get()
    }

    /// The system's time, in seconds since midnight.
    pub(crate) fn set_time(&mut self, of_day: u64) {
        self.session.host_mut().unix_time = MIDNIGHT + of_day;
    }

    /// The text of the last agreement, which the current node holds.
    pub(crate) fn agreed_text(&self) -> String {
        self.session.host().text_cache.clone()
    }

    /// The version of the last agreement.
    pub(crate) fn agreed_version(&self) -> u32 {
        self.session.host().version
    }

    /// The label of Godot's live version.
    pub(crate) fn live_label(&self) -> Option<crate::state::undo_journal::Label> {
        self.journal().label(self.editor().get_version())
    }

    pub(crate) fn undo_store(&self) -> &crate::state::undo_store::UndoStore {
        self.buffer_state().undo_store()
    }

    pub(crate) fn undo_store_mut(&mut self) -> &mut crate::state::undo_store::UndoStore {
        self.session
            .host_mut()
            .state
            .buffer(MockHost::editor_id())
            .undo_store_mut()
    }

    /// The undo tree's current node and its sequence.
    pub(crate) fn current_node(&self) -> (NodeId, u64) {
        let info = self.session.engine().undo_tree().current_info();
        (info.id(), info.sequence())
    }

    /// `undo_route::step` as the pull calls it for a Godot undo that is
    /// live now, without the pull.
    pub(crate) fn classify_godot_undo(&mut self) -> bool {
        let live = self.session.host().editor.get_text();
        let version = self.session.host().editor.get_version();
        let agreed = self.session.host().version;
        crate::controller::undo_route::step(
            &mut self.session,
            sync::EditClass::GodotUndo,
            agreed,
            version,
            &live,
        )
    }

    /// What `undo_route::classify` says of a Godot undo that is live now.
    pub(crate) fn live_outcome(&self) -> crate::controller::undo_route::Outcome {
        let host = self.session.host();
        crate::controller::undo_route::classify(
            self.journal(),
            self.session.engine().undo_tree(),
            self.undo_store(),
            &host.text_cache,
            &host.editor.get_text(),
            host.editor.get_version(),
        )
    }

    /// `undo_route::cut` on its own, for Godot's live text and version.
    pub(crate) fn cut(&mut self, split: &crate::controller::undo_route::Split) -> bool {
        let live = self.session.host().editor.get_text();
        let version = self.session.host().editor.get_version();
        crate::controller::undo_route::cut(&mut self.session, split, &live, version)
    }

    /// The sequences of the nodes that hold the saved text.
    pub(crate) fn saved_seqs(&self) -> Vec<u64> {
        let point = self.buffer_state().sync().saved_point.as_ref();
        point.map(|p| p.seqs.to_vec()).unwrap_or_default()
    }

    /// `undo_route::land` on its own, for Godot's live text and version.
    pub(crate) fn land_on(&mut self, node: NodeId, seq: u64) -> bool {
        let live = self.session.host().editor.get_text();
        let version = self.session.host().editor.get_version();
        crate::controller::undo_route::land(&mut self.session, node, seq, &live, version)
    }

    /// `undo_route::move_tree_to` on its own.
    pub(crate) fn move_tree_to(&mut self, node: NodeId, seq: u64) -> bool {
        crate::controller::undo_route::move_tree_to(&mut self.session, node, seq)
    }

    /// The next text change panics after the engine answered and before
    /// Godot is written.
    pub(crate) fn panic_before_commit(&mut self) {
        self.session.host_mut().panic_before_commit = true;
    }

    /// `VimController::recover_from_panic` and the cache refresh after it.
    pub(crate) fn recover_from_panic(&mut self) {
        let buffer = self.session.host_mut().state.buffer(MockHost::editor_id());
        buffer.mark_undo_unsure();
        let pending = buffer.undo_store_mut().take_pending_text();
        self.session.engine_mut().emergency_reset();
        if let Some(text) = pending {
            let editor = &mut self.session.host_mut().editor;
            let last = editor.get_line_count() - 1;
            let end = editor.get_line(last).chars().count() as i32;
            editor.begin_complex_operation();
            editor.remove_text(0, 0, last, end);
            editor.insert_text(&text, 0, 0);
            editor.end_complex_operation();
        }
        let editor = &mut self.session.host_mut().editor;
        TextEditorPort::deselect(editor);
        TextEditorPort::remove_secondary_carets(editor);
        self.session.host_mut().invalidate_cache();
    }

    /// A completion accepted through the overlay (Enter or Tab with the popup
    /// open): `controller::completion::confirm_and_reconcile_completion`, with
    /// `confirm` doing what `CodeEdit::confirm_code_completion` does.
    pub(crate) fn accept_completion(&mut self, confirm: impl FnOnce(&mut MockTextEdit)) {
        let before_text = self.session.host().editor.get_text();
        let single_caret = self.session.host().editor.get_caret_count() == 1;
        let caret_before = self.live_caret_byte(&before_text);
        confirm(&mut self.session.host_mut().editor);
        self.session.host_mut().invalidate_cache();
        let after_text = self.session.host().editor.get_text();
        let after_byte = self.live_caret_byte(&after_text);
        if single_caret {
            crate::controller::reconcile::reconcile_completion(
                self.session.engine_mut(),
                &before_text,
                &after_text,
                caret_before,
                after_byte,
            );
        } else {
            crate::controller::reconcile::reconcile_external_text_change(
                self.session.engine_mut(),
                &before_text,
                &after_text,
                after_byte,
                ExternalEditKind::Completion,
            );
        }
        sync::sync_undo_nodes_after_external_edit(&mut self.session, &before_text);
    }

    fn live_caret_byte(&self, text: &str) -> usize {
        let editor = &self.session.host().editor;
        LineIndex::new(text).line_col_to_byte(
            text,
            editor.get_caret_line(),
            editor.get_caret_column(),
        )
    }

    pub(crate) fn text(&self) -> String {
        self.session.host().editor.get_text()
    }

    pub(crate) fn line(&self, line: i32) -> String {
        self.session.host().editor.get_line(line)
    }

    /// Godot's caret (line, column).
    pub(crate) fn caret(&self) -> (i32, i32) {
        let editor = &self.session.host().editor;
        (editor.get_caret_line(), editor.get_caret_column())
    }

    /// The cursor vim-core reads for the next key (`VimHost::cursor_offset`),
    /// as (line, column).
    pub(crate) fn engine_cursor(&self) -> (i32, i32) {
        let host = self.session.host();
        let pos = host
            .line_index
            .byte_to_line_col(&host.text_cache, VimHost::cursor_offset(host));
        (pos.line, pos.col)
    }

    pub(crate) fn mode(&self) -> Mode {
        self.session.engine().mode()
    }

    pub(crate) fn set_scrolloff(&mut self, lines: usize) {
        self.session.engine_mut().options_mut().set_scrolloff(lines);
    }

    pub(crate) fn editor(&self) -> &MockTextEdit {
        &self.session.host().editor
    }

    pub(crate) fn editor_mut(&mut self) -> &mut MockTextEdit {
        &mut self.session.host_mut().editor
    }

    pub(crate) fn orphaned_undo_groups(&self) -> usize {
        self.orphaned_undo_groups
    }

    pub(crate) fn pulls(&self) -> u64 {
        self.session.host().sync.pulls
    }

    pub(crate) fn drift_nodes(&self) -> u64 {
        self.session.host().sync.drift.drift_nodes
    }

    pub(crate) fn drift_warnings(&self) -> usize {
        self.session.host().drift_warnings
    }

    pub(crate) fn engine(&self) -> &VimEngine {
        self.session.engine()
    }

    /// What the last `:vimdebug trace` printed to Output.
    pub(crate) fn trace_dump(&self) -> Option<&str> {
        self.session.host().trace_dump.as_deref()
    }

    pub(crate) fn shell_state_mut(&mut self) -> &mut crate::state::ShellState {
        &mut self.session.host_mut().state
    }

    pub(crate) fn engine_mut(&mut self) -> &mut VimEngine {
        self.session.engine_mut()
    }

    /// What the status bar shows.
    pub(crate) fn status(&self) -> &crate::types::StatusMessage {
        self.session.host().state.globals().message_status()
    }

    /// Every request the engine made of the host, in order.
    pub(crate) fn requests(&self) -> &[HostRequest] {
        &self.session.host().requests
    }

    /// What the tab's Script was given since the start, in order.
    pub(crate) fn resource_writes(&self) -> &[String] {
        &self.session.host().resource_writes
    }

    pub(crate) fn name_changes(&self) -> usize {
        self.session.host().name_changes
    }

    /// The deferred `text_set` after Godot's history went with the text
    /// (`set_text`, `clear_undo_history`, `tag_saved_version` in one frame,
    /// as `set_edited_resource` does): `VimController::reconcile_text_set`
    /// without history.
    pub(crate) fn text_set_without_history(&mut self) {
        let live = self.session.host().editor.get_text();
        if live != self.session.host().text_cache {
            let old = self.session.host().text_cache.clone();
            let old_cursor = self.session.host().cursor_offset;
            let engine = self.session.engine_mut();
            if !engine.mode().is_normal() {
                engine.emergency_reset();
            }
            crate::controller::reconcile::reconcile_external_text_change(
                engine,
                &old,
                &live,
                old_cursor,
                ExternalEditKind::HostNotified,
            );
            engine.changelist_mut().clear();
            engine.undo_tree_mut().fence();
            let _ = engine.take_last_force_committed_node();
            let _ = engine.take_last_external_edit_node();
            engine.set_shadow_text(&live);
            sync::note_reload_without_history(&mut self.session, true);
            self.session
                .host_mut()
                .state
                .buffer(MockHost::editor_id())
                .undo_store_mut()
                .clear();
            crate::controller::undo_route::forget(self.session.host_mut());
            self.session.host_mut().invalidate_cache();
        } else {
            sync::note_reload_without_history(&mut self.session, false);
        }
    }

    /// Godot shows the tab unsaved, as `:q` reads it for E37.
    pub(crate) fn modified(&self) -> bool {
        let editor = &self.session.host().editor;
        editor.get_version() != editor.get_saved_version()
    }
}

/// The key the engine gets, and the noted key when `process_cycle_impl`
/// routes it to Godot to type, with its mapping prefix resolved and noted
/// as there. Shift+Enter is Godot's new line, as from 4.7.
fn host_types(
    entry: &mut Entry<'_, MockHost>,
    key: vim_core::keymap::KeyEvent,
) -> (
    vim_core::keymap::KeyEvent,
    Option<crate::state::sync::NotedKey>,
) {
    use crate::controller::route::{self, Decision, KeyRoute};
    let godot = route::GodotFacts {
        text_action: route::is_shift_enter(key),
        ..route::GodotFacts::default()
    };
    let claim = route::resolve_host_prefix(entry.engine_mut(), key);
    let host = entry.host();
    let mut facts = route::RouteFacts::read(
        entry.engine(),
        key,
        &std::collections::HashSet::new(),
        godot,
        true,
        Some((host.text(), host.cursor_offset())),
        false,
    );
    facts.extra_carets = host.editor.get_caret_count() > 1;
    if let Some(claim) = claim {
        facts.claim = claim;
    }
    let Decision::Route(decided) = route::route_key(&facts) else {
        return (key, None);
    };
    let route = route::note_prefix(entry.engine_mut(), &facts, decided);
    let caret = entry.host().port().caret();
    entry
        .host_mut()
        .shell_state()
        .trace_mut()
        .push(crate::controller::trace::record(&facts, route, caret));
    let typed = match route {
        KeyRoute::HostTypes(class) => Some(crate::state::sync::NotedKey {
            key: facts.key,
            class,
        }),
        KeyRoute::Godot | KeyRoute::Swallow => {
            entry.engine_mut().commit_host_prefix();
            None
        }
        KeyRoute::Engine => None,
    };
    (route::engine_key(&facts), typed)
}

/// What Godot does with a key it is given in Insert mode: the mock's model
/// of its typing, and its caret moves (Shift extends a selection).
fn godot_handles(editor: &mut MockTextEdit, key: vim_core::keymap::KeyEvent) {
    use crate::bridge::godot_rules::NewLine;
    use vim_core::keymap::{Key, Modifiers};
    let shift = key.modifiers().contains(Modifiers::SHIFT);
    match key.key() {
        Key::Enter => editor.godot_new_line(NewLine::Split),
        Key::Home => editor.godot_home(),
        Key::Delete => editor.godot_delete(),
        Key::Backspace => editor.godot_backspace(),
        Key::Tab if shift => editor.godot_unindent_lines(),
        Key::Tab => editor.godot_do_indent(),
        Key::Left | Key::Right | Key::Up | Key::Down | Key::End => {
            let from = (editor.get_caret_line(), editor.get_caret_column());
            let origin = SyncPort::selection(editor).map_or(from, |s| s.origin);
            let len = |line: i32| codec::usize_to_i32(editor.get_line(line).chars().count());
            let last = editor.get_line_count() - 1;
            // An arrow drops a selection at its end (`_move_caret_left()`).
            let ends = SyncPort::selection(editor)
                .filter(|_| !shift)
                .map(|s| (s.origin.min(s.caret), s.origin.max(s.caret)));
            let to = match key.key() {
                Key::Left if ends.is_some() => ends.map_or(from, |e| e.0),
                Key::Right if ends.is_some() => ends.map_or(from, |e| e.1),
                Key::Left if from.1 > 0 => (from.0, from.1 - 1),
                Key::Left if from.0 > 0 => (from.0 - 1, len(from.0 - 1)),
                Key::Right if from.1 < len(from.0) => (from.0, from.1 + 1),
                Key::Right if from.0 < last => (from.0 + 1, 0),
                Key::Up if from.0 > 0 => (from.0 - 1, from.1.min(len(from.0 - 1))),
                Key::Down if from.0 < last => (from.0 + 1, from.1.min(len(from.0 + 1))),
                Key::End => (from.0, len(from.0)),
                _ => from,
            };
            if shift {
                SyncPort::select(editor, origin, to);
            } else {
                SyncPort::deselect(editor);
                SyncPort::set_caret(editor, to);
            }
        }
        _ => {
            if let Some(c) = key.as_char() {
                editor.godot_type_char(c);
            }
        }
    }
}

/// `process_cycle_impl`'s engine call, `:close` included.
fn run_key(
    entry: &mut Entry<'_, MockHost>,
    key: vim_core::keymap::KeyEvent,
) -> vim_core::execution::host_api::ProcessResult {
    import_carets(entry);
    let result = entry.process_key(key);
    write_carets(entry);
    run_window_actions(entry, &result);
    result
}

/// `process::run_deferred_actions`, for the Close it queues.
fn run_window_actions(
    entry: &mut Entry<'_, MockHost>,
    result: &vim_core::execution::host_api::ProcessResult,
) {
    use vim_core::execution::host_api::{DeferredAction, WindowNavAction};
    for action in &result.deferred_actions {
        if matches!(action, DeferredAction::WindowNav(WindowNavAction::Close))
            && entry.host().defer_files
        {
            entry.host_mut().queue_close_window();
        }
    }
}

/// The caret and the version a pass starts from, `GodotHost::pass_start`.
fn pass_start(entry: &Entry<'_, MockHost>) -> (crate::effects::completion::Caret, u32) {
    let host = entry.host();
    (
        crate::effects::completion::Caret::of(&host.text_cache, host.cursor_offset),
        host.version,
    )
}

/// `GodotHost::follow_completion` for the mock.
fn follow_pass(
    entry: &mut Entry<'_, MockHost>,
    (before, version): &(crate::effects::completion::Caret, u32),
    key: Option<char>,
    typed: bool,
) {
    use crate::effects::completion::{follow_engine_edit, Caret, Edit};
    let mode = entry.engine().mode();
    let host = entry.host_mut();
    let after = Caret::of(&host.text_cache, host.cursor_offset);
    let edit = Edit::classify(host.version != *version, before, &after, key);
    let insert_like = mode.is_insert() || mode.is_replace();
    follow_engine_edit(&mut host.editor, edit, &after, insert_like, typed, true);
}
