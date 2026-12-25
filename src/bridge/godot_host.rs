//! [`GodotHost`]: Godot-side host adapter implementing `Document + VimHost`.
//!
//! Owns the `Gd<CodeEdit>`, text cache, cursor state, shell state,
//! and providers. Delegates effect application to [`crate::effects::dispatch`]
//! and host request handling to [`crate::host::execute`].
//!
//! Created once per editor and stored inside `VimSession<GodotHost>`.

use godot::classes::CodeEdit;
use godot::prelude::*;
use vim_core::document::{Document, Providers};
use vim_core::effects::Effect;
use vim_core::execution::{
    HostCapability, HostCapabilitySet, HostRequest, HostResult, HostTypeOutcome, HostTypeRequest,
    RequestDisposition, ViewportInfo, VimHost,
};
use vim_core::primitives::{Mode, Offset, Position, SelectionRange, VisualType};
use vim_core::state::UndoTree;

use super::clipboard::GodotClipboard;
use super::code_edit_ext::CodeEditExt;
use super::codec::{self, LineIndex};
use super::context::{OwnedGodotFoldProvider, OwnedGodotHomeProvider, OwnedGodotIndentProvider};
use super::port_impl::CodeEditPort;
use crate::effects::completion::{Caret, Edit};
use crate::effects::dispatch::DispatchContext;
use crate::host::SecurityPolicy;
use crate::settings::{FileAccessScope, ShellExecution};
use crate::state::ShellState;

// ═══════════════════════════════════════════════════════════════════════════════
// PendingUiAction — deferred controller commands
// ═══════════════════════════════════════════════════════════════════════════════

/// Actions deferred for the controller/plugin layer to execute after
/// `VimSession::process_key()` returns.
///
/// These arise from custom Ex commands that need scene-tree or plugin-level
/// access that GodotHost does not have.
#[derive(Debug, Clone)]
pub(crate) enum PendingUiAction {
    OpenMappingDialog,
    /// `:source`, with the file as typed, `None` when bare.
    Source(Option<vim_core::VimString>),
    ShowUndoTree,
    Vimdebug(vim_core::VimString),
    /// Run a shell-side action by NAME.
    ///
    /// Name-carrying, never id-carrying. `ActionNames` wraps its own
    /// `NameRegistry`, a different instance from the engine's, so a raw id
    /// would resolve against the wrong table. The string also keeps `bridge`
    /// free of any dependency on `crate::actions`.
    RunRegistryAction {
        name: vim_core::VimString,
        count: u32,
    },
    /// `:panelmap` / `:panelmap <lhs>` — the panel-binding introspector.
    ///
    /// Carries the raw argument text, never a parsed key or a surface id, for
    /// the same reason [`PendingUiAction::RunRegistryAction`] carries a name:
    /// `bridge` must not depend on `crate::actions`. The plane lives on
    /// `GodotVimCore`, so the parse and the report both happen after the hop.
    PanelCommand(vim_core::VimString),
    PerfReport,
    PerfReset,
    PerfGate,
    /// Start Code Complete Delay for the caret on `line`; the timer is a
    /// node on `GodotVimCore`.
    ArmCompletion {
        line: i32,
    },
    /// Stop Code Complete Delay: one of Vim's popup keys took the key.
    DisarmCompletion,
    ShowTooltip {
        symbol: String,
        line: i32,
        col: i32,
        warp_pos: Option<Vector2i>,
    },
}

// ═══════════════════════════════════════════════════════════════════════════════
// GodotHost
// ═══════════════════════════════════════════════════════════════════════════════

/// Godot-side host adapter implementing [`Document`] + [`VimHost`].
///
/// Wraps a `Gd<CodeEdit>` and provides the document cache, cursor state,
/// selection, viewport, shell state, and fold/indent providers
/// that `VimSession<GodotHost>` needs.
pub(crate) struct GodotHost {
    // ── Document backing ────────────────────────────────────────────────
    editor: Gd<CodeEdit>,
    text_cache: String,
    line_index: LineIndex,
    cache_editor_id: InstanceId,
    /// The editor version the text cache was read at.
    cached_version: u32,

    // ── VimHost state ───────────────────────────────────────────────────
    cursor_offset: usize,
    viewport: ViewportInfo,

    // ── Effect dispatch state ───────────────────────────────────────────
    state: ShellState,

    // ── Providers (own Gd<CodeEdit> clones) ─────────────────────────────
    fold_provider: OwnedGodotFoldProvider,
    indent_provider: OwnedGodotIndentProvider,
    home_provider: OwnedGodotHomeProvider,

    // ── Host request handling ───────────────────────────────────────────
    security_policy: SecurityPolicy,
    clipboard: GodotClipboard,
    host_request_depth: u32,
    current_mode: Mode,

    // ── Configuration ───────────────────────────────────────────────────
    scrolloff: i32,
    highlight_yank_duration_ms: u32,
    code_complete_enabled: bool,
    /// Caret and text version when the engine pass began.
    pass_start: (Caret, u32),

    // ── Deferred actions for controller ─────────────────────────────────
    pending_ui_actions: Vec<PendingUiAction>,
    /// File requests answered `Deferred`, for the plugin's file-op queue.
    /// Kept apart from `pending_ui_actions`, which a detach clears: every
    /// one of these must reach the queue or be cancelled.
    file_requests: Vec<crate::host::file::FileRequest>,
    /// A tab switch ran inside this pass: later file requests act on the
    /// tab attached when they run.
    switched: bool,

    // ── Vimdebug support ───────────────────────────────────────────────
    /// Whether vimdebug needs the effects summary captured this cycle.
    vimdebug_enabled: bool,

    /// The entry guard and the drift counter (`controller::sync`).
    sync: crate::state::sync::HostSync,
    /// The engine pass's one Godot undo step.
    pass_undo: crate::effects::pass_undo::PassUndo,
    /// Where the key running the engine came from, while it runs.
    key_stage: Option<super::host_typing::KeyStage>,
    /// The keys of the line operations, while a key runs the engine.
    line_keys: crate::controller::bindings::LineKeys,

    /// Visible rows and columns, kept while their inputs are unchanged:
    /// Godot's `get_visible_line_count` and the font queries cost more than
    /// the rest of an entry together.
    view_metrics: ViewMetrics,
}

/// What the rows and columns were measured with. A taller line can change
/// Godot's line height, hence the version; the horizontal scrollbar takes
/// rows (`text_edit.cpp` `_get_control_height`). Line spacing and the font
/// face are not read per key: a theme or editor settings change drops the
/// cache instead ([`GodotHost::invalidate_view_metrics`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct ViewKey {
    pub(crate) size: Vector2,
    pub(crate) font_size: i32,
    pub(crate) version: u32,
    pub(crate) h_scroll: bool,
}

/// What [`GodotHost::refresh_from_editor`] keeps between entries: the rows
/// and columns that fit, and the [`ViewKey`] they were measured with.
#[derive(Default)]
pub(crate) struct ViewMetrics {
    cached: Option<(ViewKey, usize, usize)>,
}

impl ViewMetrics {
    /// The cached rows and columns while `key` holds, else `measure()`.
    pub(crate) fn get(
        &mut self,
        key: ViewKey,
        measure: impl FnOnce() -> (usize, usize),
    ) -> (usize, usize) {
        match self.cached {
            Some((k, rows, columns)) if k == key => (rows, columns),
            _ => {
                let (rows, columns) = measure();
                self.cached = Some((key, rows, columns));
                (rows, columns)
            }
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.cached = None;
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Document implementation
// ═══════════════════════════════════════════════════════════════════════════════

impl Document for GodotHost {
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
        Some(self.editor.get_version() as u64)
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// VimHost implementation
// ═══════════════════════════════════════════════════════════════════════════════

impl VimHost for GodotHost {
    fn capabilities(&self) -> HostCapabilitySet {
        HostCapabilitySet::FULL
            .with(HostCapability::HostTyping)
            .with(HostCapability::KeepHiddenTarget)
    }

    fn cursor_offset(&self) -> usize {
        self.cursor_offset
    }

    fn viewport(&self) -> ViewportInfo {
        self.viewport
    }

    /// The trait's `None`. vim-core asks only in `VimSession::build_context`,
    /// once per engine pass, so `:perf` counts the passes here.
    fn buffer_id(&self) -> Option<vim_core::primitives::BufferId> {
        crate::controller::perf::count(|c| c.passes += 1);
        None
    }

    fn selection(&self) -> Option<SelectionRange> {
        let editor_id = self.editor.instance_id();
        self.state
            .buffer_ref(editor_id)
            .and_then(|b| b.visual())
            .map(|vs| SelectionRange::new(vs.anchor, vs.head))
    }

    fn providers(&self) -> Providers<'_> {
        Providers::default()
            .with_fold(&self.fold_provider)
            .with_indent(&self.indent_provider)
            .with_home(&self.home_provider)
    }

    fn apply_effects(&mut self, effects: &[Effect]) {
        if effects.is_empty() {
            return;
        }

        // Track the last mode change so handle_request sees the current mode.
        // VimSession delivers effects BEFORE calling handle_request, so updating
        // current_mode here ensures it reflects the post-effects state.
        for effect in effects {
            if let Effect::SetMode { mode, .. } = effect {
                self.current_mode = *mode;
            }
        }

        let effects_vec: Vec<Effect> = effects.to_vec();

        let has_text_mutation = effects.iter().any(|e| e.is_text_mutation());
        let line_index_hint = if has_text_mutation {
            None
        } else {
            Some(self.line_index.clone())
        };

        let editor_id = self.editor.instance_id();
        let scrolloff = self.sync.effect_scrolloff(self.scrolloff);
        let highlight_yank_duration_ms = self.highlight_yank_duration_ms;

        let cursor_count = self.editor.get_caret_count().max(1) as usize;

        // Destructure to satisfy the borrow checker: we need &mut self.editor
        // for CodeEditPort AND &mut self.state for DispatchContext
        // simultaneously. This works because Rust allows borrowing disjoint
        // fields of a struct.
        let Self {
            editor,
            state,
            clipboard,
            text_cache,
            line_index,
            cached_version,
            cursor_offset,
            pending_ui_actions,
            sync,
            pass_undo,
            ..
        } = self;

        let mut port = crate::bridge::port_impl::CodeEditPort(editor, pending_ui_actions);

        let _compound_actions = crate::effects::dispatch::dispatch(
            effects_vec,
            &mut port,
            DispatchContext {
                state,
                editor_id,
                line_index_hint,
                scrolloff,
                highlight_yank_duration_ms,
                clipboard,
                cursor_count,
                pass_undo: sync.entry_open.then_some(pass_undo),
            },
            text_cache,
        );

        // Compound actions (WindowNav) are now handled by
        // VimSession (Phase 3.0) at the HostRequest level. Any remaining
        // compound actions are logged by dispatch() itself.

        // Refresh text cache and cursor if text was mutated.
        if has_text_mutation {
            *text_cache = crate::bridge::code_edit_ext::read_text(editor).to_string();
            *line_index = LineIndex::new(text_cache);
            *cached_version = editor.get_version();
        }

        // Update cursor offset from editor.
        *cursor_offset = line_index.line_col_to_byte(
            text_cache,
            editor.get_caret_line(),
            editor.get_caret_column(),
        );
        if sync.entry_open {
            if let Some(target) = crate::controller::sync::cursor_target(effects) {
                sync.cursor_written = Some(target);
            }
        }
    }

    /// Godot types the replayed key, inside the pass's undo step.
    fn type_key(&mut self, request: &HostTypeRequest) -> HostTypeOutcome {
        debug_assert!(
            !matches!(self.current_mode, Mode::Replace | Mode::VirtualReplace),
            "vim-core asks no host typing in Replace"
        );
        let ready = self.key_stage == Some(super::host_typing::KeyStage::GuiInput);
        let entry_open = self.sync.entry_open;
        if self.cached_version != self.editor.get_version() {
            self.invalidate_cache();
        }
        let Self {
            editor,
            pending_ui_actions,
            pass_undo,
            text_cache,
            line_index,
            line_keys,
            ..
        } = self;
        let outcome = super::host_typing::type_key(
            &mut super::host_typing::CodeEditTyping(editor, line_keys),
            ready,
            request,
            |typing| {
                if entry_open {
                    pass_undo.open(&mut CodeEditPort(typing.0, pending_ui_actions));
                }
            },
            &|line| line_index.line_col_to_byte(text_cache, line, 0),
        );
        match &outcome {
            HostTypeOutcome::Typed(edit) => {
                // The cache takes the edit: no whole-text read per typed key.
                let (start, end) = (edit.deleted().start().get(), edit.deleted().end().get());
                let mut text = std::mem::take(&mut self.text_cache);
                text.replace_range(start..end, edit.inserted().as_str());
                let version = self.editor.get_version();
                self.adopt_text_cache(text, version);
                self.refresh_from_editor();
            }
            HostTypeOutcome::Rejected => {
                self.invalidate_cache();
                self.refresh_from_editor();
            }
            _ => {}
        }
        outcome
    }

    fn record_internal_undo_node(
        &mut self,
        node_id: vim_core::primitives::NodeId,
        text_before: &str,
    ) {
        let editor_id = self.editor.instance_id();
        self.state
            .buffer(editor_id)
            .record_undo_node(node_id, text_before, &self.text_cache);
        if self.sync.drift.record() {
            godot_warn!(
                "godot-vim: the engine found text it had not seen (a Godot edit it was \
                 not told about, or a macro replaying an accepted completion) and gave that \
                 change an undo step of its own, so undo may take one step more than \
                 expected. :perf counts these."
            );
        }
    }

    fn handle_request(&mut self, request: &HostRequest) -> RequestDisposition {
        let step = crate::host::file::file_step(request, |path| {
            let root = godot::classes::ProjectSettings::singleton()
                .globalize_path("res://")
                .to_string();
            let own = crate::host::editor_host::own_file_path(&self.editor);
            crate::host::file::names_own(path, own.as_deref(), &root)
        });
        if let Some(step) = step {
            if let Some(disposition) = self.defer_file_step(Some(request), step) {
                return disposition;
            }
            if step == crate::host::file::FileStep::Switch {
                self.switched = true;
            }
        }
        let saved_before = self.editor.get_saved_version();
        self.host_request_depth += 1;
        let result = self.handle_request_inner(request);
        self.host_request_depth -= 1;
        // Inside the key only `:q!` tags the buffer (every save is queued):
        // a discard, never a save point.
        if self.editor.is_instance_valid() && self.editor.get_saved_version() != saved_before {
            crate::controller::sync::note_self_tag(self);
        }
        RequestDisposition::Completed(result)
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Private helpers
// ═══════════════════════════════════════════════════════════════════════════════

/// Host request recursion depth limit. Typical depth is 1-2;
/// `:source` chains can reach 3. Five allows headroom without risk.
const MAX_HOST_REQUEST_DEPTH: u32 = 5;

/// Split a trimmed ex-command into "is this `:panelmap`" and "its arguments".
///
/// `Some("")` is the bare command — the full listing — and `Some(rest)` is
/// `:panelmap <lhs>`. `None` means the command is not ours and must fall
/// through to the ordinary host dispatch, which is what still produces E492
/// for `:panelmapfoo`. That distinction is the entire reason this is a
/// function: a `starts_with("panelmap")` here would silently claim every
/// command with that prefix, and the failure would be a missing E492 on a
/// typo rather than anything a test in this file was watching for.
///
/// The argument is returned verbatim, including any extra inner whitespace —
/// `panel_command` trims it, and doing it twice would be two places to keep
/// agreeing about what an empty argument is.
fn parse_panel_command(cmd: &str) -> Option<&str> {
    if cmd == "panelmap" {
        return Some("");
    }
    cmd.strip_prefix("panelmap ")
}

impl GodotHost {
    /// Queue a file request for the plugin's file-op queue, or answer the
    /// errors decidable now. `None`: run it inside the key (a tab switch
    /// or a discard with nothing queued). `request` is `None` for `:close`, which
    /// vim-core answered itself.
    fn defer_file_step(
        &mut self,
        request: Option<&HostRequest>,
        step: crate::host::file::FileStep,
    ) -> Option<RequestDisposition> {
        use crate::host::file::{disposition, Disposition, FileRequest, FileStep, StepFacts};
        let editor = self.editor.instance_id();
        let retarget = self.switched
            || self
                .file_requests
                .iter()
                .any(|r| r.step == FileStep::Switch)
            || crate::plugin::switch_ahead();
        let facts = StepFacts {
            modified: self.editor.get_version() != self.editor.get_saved_version(),
            unnamed_script: matches!(
                step,
                FileStep::Save | FileStep::Update | FileStep::SaveThenClose
            ) && crate::host::editor_host::is_unnamed_script(&self.editor),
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
                log::debug!(
                    "file request {:?} queued: {step:?}",
                    request.map(HostRequest::id)
                );
                self.file_requests.push(FileRequest {
                    request: request.map(HostRequest::id),
                    step,
                    editor,
                    version: self.editor.get_version(),
                    retarget,
                    scope: self.security_policy.file_access_scope,
                    switch: (step == FileStep::Switch)
                        .then(|| request.cloned().map(Box::new))
                        .flatten(),
                });
                Some(RequestDisposition::Deferred)
            }
        }
    }

    /// `:close`, `<C-w>c` and `<C-w>q`: vim-core answers `CloseWindow`
    /// itself, so the Close is queued with no request and E37 goes to the
    /// status bar.
    pub(crate) fn queue_close_window(&mut self) {
        let _ = self.defer_file_step(None, crate::host::file::FileStep::Close);
    }

    fn handle_request_inner(&mut self, request: &HostRequest) -> HostResult {
        if self.host_request_depth > MAX_HOST_REQUEST_DEPTH {
            return HostResult::Failure {
                id: request.id(),
                error: vim_core::VimString::from("host request depth limit exceeded"),
            };
        }

        // Intercept controller-level commands that need scene-tree or
        // plugin-level access. These are deferred for the controller
        // to execute after VimSession::process_key() returns.
        if let HostRequest::CustomExCommand { meta: _, command } = request {
            let cmd = command.as_str().trim();
            let editor_id = self.editor.instance_id();
            if let Some((result, dump)) = crate::controller::vimdebug::answer_host_command(
                &mut self.state,
                editor_id,
                request.id(),
                cmd,
            ) {
                if let Some(dump) = dump {
                    godot_print!("{dump}");
                }
                return result;
            }
            match cmd {
                "mappings" => {
                    self.pending_ui_actions
                        .push(PendingUiAction::OpenMappingDialog);
                    return HostResult::Success {
                        id: request.id(),
                        message: None,
                    };
                }
                "undotree" => {
                    self.pending_ui_actions.push(PendingUiAction::ShowUndoTree);
                    return HostResult::Success {
                        id: request.id(),
                        message: None,
                    };
                }
                "perf" => {
                    self.pending_ui_actions.push(PendingUiAction::PerfReport);
                    return HostResult::Success {
                        id: request.id(),
                        message: None,
                    };
                }
                "perf gate" => {
                    self.pending_ui_actions.push(PendingUiAction::PerfGate);
                    return HostResult::Success {
                        id: request.id(),
                        message: None,
                    };
                }
                "perf reset" => {
                    self.pending_ui_actions.push(PendingUiAction::PerfReset);
                    return HostResult::Success {
                        id: request.id(),
                        message: None,
                    };
                }
                // Matched before the generic fallthrough so `:panelmap` can
                // never be shadowed by a custom-command chain. The split
                // itself lives in `parse_panel_command`, which is where the
                // `:panelmapfoo` case is pinned by a test.
                cmd_str if parse_panel_command(cmd_str).is_some() => {
                    let args = parse_panel_command(cmd_str).unwrap_or_default();
                    self.pending_ui_actions.push(PendingUiAction::PanelCommand(
                        vim_core::VimString::from(args),
                    ));
                    return HostResult::Success {
                        id: request.id(),
                        message: None,
                    };
                }
                cmd_str if cmd_str.starts_with("vimdebug") => {
                    self.pending_ui_actions.push(PendingUiAction::Vimdebug(
                        vim_core::VimString::from(cmd_str),
                    ));
                    return HostResult::Success {
                        id: request.id(),
                        message: None,
                    };
                }
                _ => {} // Fall through to host dispatch
            }
        }

        let mode_str = mode_to_vim_string(self.current_mode);
        crate::host::execute(
            request,
            &mut self.editor,
            &self.security_policy,
            mode_str,
            &self.clipboard,
            &mut self.pending_ui_actions,
        )
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Construction and public API
// ═══════════════════════════════════════════════════════════════════════════════

impl GodotHost {
    /// Create a new `GodotHost` wrapping the given `Gd<CodeEdit>`.
    #[must_use]
    pub(crate) fn new(editor: Gd<CodeEdit>) -> Self {
        let text = crate::bridge::code_edit_ext::read_text(&editor).to_string();
        let line_index = LineIndex::new(&text);
        let cursor_offset =
            line_index.line_col_to_byte(&text, editor.get_caret_line(), editor.get_caret_column());
        let editor_id = editor.instance_id();
        let version = editor.get_version();
        let pass_start = (Caret::of(&text, cursor_offset), editor.get_version());
        Self {
            fold_provider: OwnedGodotFoldProvider::new(editor.clone()),
            indent_provider: OwnedGodotIndentProvider::new(editor.clone()),
            home_provider: OwnedGodotHomeProvider::new(editor.clone()),
            editor,
            text_cache: text,
            line_index,
            cache_editor_id: editor_id,
            cached_version: version,
            cursor_offset,
            viewport: ViewportInfo::new(0, 0, 0),
            state: ShellState::default(),
            security_policy: SecurityPolicy {
                shell_execution: ShellExecution::Disabled,
                file_access_scope: FileAccessScope::ProjectOnly,
            },
            clipboard: GodotClipboard,
            host_request_depth: 0,
            current_mode: Mode::Normal,
            scrolloff: 0,
            highlight_yank_duration_ms: 150,
            code_complete_enabled: true,
            pass_start,
            pending_ui_actions: Vec::new(),
            file_requests: Vec::new(),
            switched: false,
            vimdebug_enabled: false,
            sync: crate::state::sync::HostSync::default(),
            pass_undo: crate::effects::pass_undo::PassUndo::default(),
            key_stage: None,
            line_keys: crate::controller::bindings::LineKeys::default(),
            view_metrics: ViewMetrics::default(),
        }
    }

    // ── Sync from editor ────────────────────────────────────────────────

    /// Caret and viewport from the live CodeEdit. The text cache is
    /// `controller::sync::pull`'s: an entry pulls first, so it is current.
    pub(crate) fn refresh_from_editor(&mut self) {
        self.cursor_offset = self.line_index.line_col_to_byte(
            &self.text_cache,
            self.editor.get_caret_line(),
            self.editor.get_caret_column(),
        );
        let key = ViewKey {
            size: self.editor.get_size(),
            font_size: self.editor.get_theme_font_size("font_size"),
            version: self.cached_version,
            h_scroll: self
                .editor
                .get_h_scroll_bar()
                .is_some_and(|h| h.is_visible_in_tree()),
        };
        let editor = &self.editor;
        let (rows, columns) = self.view_metrics.get(key, || {
            (
                editor.safe_visible_line_count(),
                approximate_viewport_width(editor, key.size.x, key.font_size),
            )
        });
        self.viewport = ViewportInfo::new(
            codec::i32_to_usize(self.editor.get_first_visible_line()),
            rows,
            columns,
        )
        .with_last_line(codec::i32_to_usize(last_whole_line(&self.editor)));
    }

    /// Forget the measured rows and columns, for a change the cache key does
    /// not see: line spacing, the font face, word wrap.
    pub(crate) fn invalidate_view_metrics(&mut self) {
        self.view_metrics.invalidate();
    }

    /// The start of the pass [`Self::follow_completion`] compares against.
    /// After a pull the cached version is the live one.
    pub(crate) fn take_pass_start(&mut self) {
        self.pass_start = (
            Caret::of(&self.text_cache, self.cursor_offset),
            self.cached_version,
        );
    }

    pub(crate) fn cached_version(&self) -> u32 {
        self.cached_version
    }

    pub(crate) fn set_cached_version(&mut self, version: u32) {
        self.cached_version = version;
    }

    pub(crate) fn adopt_text_cache(&mut self, text: String, version: u32) {
        self.line_index = LineIndex::new(&text);
        self.text_cache = text;
        self.cached_version = version;
    }

    /// Keep the agreed text in the buffer while the tab is not attached.
    pub(crate) fn park_agreed_text(&mut self) {
        let editor_id = self.cache_editor_id;
        let parked = (self.text_cache.clone(), self.cached_version);
        self.state.buffer(editor_id).sync_mut().parked = Some(parked);
    }

    /// Take the agreed text parked at the last detach as the text cache, so
    /// the next pull records what Godot changed meanwhile.
    pub(crate) fn restore_parked_text(&mut self) {
        let editor_id = self.cache_editor_id;
        if let Some((text, version)) = self.state.buffer(editor_id).sync_mut().parked.take() {
            self.adopt_text_cache(text, version);
        }
    }

    pub(crate) fn host_sync_mut(&mut self) -> &mut crate::state::sync::HostSync {
        &mut self.sync
    }

    pub(crate) fn drift_nodes(&self) -> u64 {
        self.sync.drift.drift_nodes
    }

    /// Re-derive Godot's completion popup from what this engine pass did.
    /// Runs once the engine's carets are in the editor, so caret 0 is final.
    /// `key` is the character key of the pass, if it was one; `typed` says
    /// the user typed the last key it ran.
    pub(crate) fn follow_completion(&mut self, insert_like: bool, key: Option<char>, typed: bool) {
        let after_offset = self.line_index.line_col_to_byte(
            &self.text_cache,
            self.editor.get_caret_line(),
            self.editor.get_caret_column(),
        );
        let after = Caret::of(&self.text_cache, after_offset);
        let (before, version) = &self.pass_start;
        let edit = Edit::classify(self.editor.get_version() != *version, before, &after, key);
        if !typed && edit != Edit::None {
            crate::plugin::forget_typed();
        }
        crate::effects::completion::follow_engine_edit(
            &mut CodeEditPort(&mut self.editor, &mut self.pending_ui_actions),
            edit,
            &after,
            insert_like,
            typed,
            self.code_complete_enabled,
        );
    }

    /// Force a full text cache rebuild from the editor.
    pub(crate) fn invalidate_cache(&mut self) {
        self.text_cache = crate::bridge::code_edit_ext::read_text(&self.editor).to_string();
        self.line_index = LineIndex::new(&self.text_cache);
        self.cached_version = self.editor.get_version();
    }

    // ── Configuration setters ───────────────────────────────────────────

    /// Where the key about to run the engine came from, `None` once it ran,
    /// and the keys of the line operations.
    pub(crate) fn set_key_stage(
        &mut self,
        stage: Option<super::host_typing::KeyStage>,
        line_keys: crate::controller::bindings::LineKeys,
    ) {
        self.key_stage = stage;
        self.line_keys = line_keys;
    }

    /// Godot's pairs, for the closer Enter moves below a split pair.
    pub(crate) fn set_close_keys(&mut self, close_keys: Vec<(String, String)>) {
        self.indent_provider.set_close_keys(close_keys);
    }

    pub(crate) fn set_code_complete_enabled(&mut self, enabled: bool) {
        self.code_complete_enabled = enabled;
    }

    pub(crate) fn set_scrolloff(&mut self, scrolloff: i32) {
        self.scrolloff = scrolloff;
    }

    pub(crate) fn set_highlight_yank_duration_ms(&mut self, ms: u32) {
        self.highlight_yank_duration_ms = ms;
    }

    pub(crate) fn set_security_policy(&mut self, policy: SecurityPolicy) {
        self.security_policy = policy;
    }

    /// Update the cached mode so `handle_request` can pass it to host dispatch.
    pub(crate) fn set_current_mode(&mut self, mode: Mode) {
        self.current_mode = mode;
    }

    // ── Deferred UI actions ─────────────────────────────────────────────

    /// The file requests answered `Deferred` since the last take.
    pub(crate) fn take_file_requests(&mut self) -> Vec<crate::host::file::FileRequest> {
        self.switched = false;
        std::mem::take(&mut self.file_requests)
    }

    /// Drain all pending UI actions accumulated during the last process cycle.
    pub(crate) fn take_pending_ui_actions(&mut self) -> Vec<PendingUiAction> {
        std::mem::take(&mut self.pending_ui_actions)
    }

    // ── Undo safety ─────────────────────────────────────────────────────

    /// End of an engine entry: close the pass's Godot undo step.
    pub(crate) fn close_pass_undo(&mut self) {
        if self.pass_undo.is_open() && self.editor.is_instance_valid() {
            let mut port = CodeEditPort(&mut self.editor, &mut self.pending_ui_actions);
            self.pass_undo.close(&mut port);
        }
        self.pass_undo = crate::effects::pass_undo::PassUndo::default();
    }

    /// End of one engine entry. `engine_pending` is vim-core's
    /// `has_pending_group()`: the host keeps its start text exactly while the
    /// engine has a group open, in any mode (Insert `<C-o>` runs in Normal).
    /// Then the store follows the tree: pruned nodes leave, keeps are checked.
    pub(crate) fn finish_undo_entry(
        &mut self,
        engine_pending: bool,
        tree: &mut UndoTree,
        undolevels: Option<usize>,
    ) {
        let editor_id = self.editor.instance_id();
        let store = self.state.buffer(editor_id).undo_store_mut();
        if !engine_pending && store.has_pending() {
            log::warn!(
                "finish_undo_entry: orphaned undo group, editor=#{}, discarding pending text",
                editor_id.to_i64(),
            );
            store.take_pending_text();
            self.state
                .globals_mut()
                .set_error("Internal: orphaned undo group recovered -- undo may be inconsistent");
        }
        let store = self.state.buffer(editor_id).undo_store_mut();
        store.set_undolevels(undolevels);
        let pruned = tree.take_pruned_ids();
        self.state
            .buffer(editor_id)
            .finish_undo_entry(&pruned, |id| tree.node_info(id).map(|n| n.sequence()));
    }

    // ── Vimdebug support ───────────────────────────────────────────────

    pub(crate) fn set_vimdebug_enabled(&mut self, enabled: bool) {
        self.vimdebug_enabled = enabled;
    }

    // ── Field accessors ─────────────────────────────────────────────────

    pub(crate) fn state(&self) -> &ShellState {
        &self.state
    }

    pub(crate) fn state_mut(&mut self) -> &mut ShellState {
        &mut self.state
    }

    /// Split borrow: simultaneous mutable access to state and pending UI
    /// actions, needed when a `CodeEditPort` is constructed from a separate
    /// `&mut Gd<CodeEdit>` (e.g. in step-mode effect application).
    pub(crate) fn state_and_pending_ui_actions_mut(
        &mut self,
    ) -> (&mut ShellState, &mut Vec<PendingUiAction>) {
        (&mut self.state, &mut self.pending_ui_actions)
    }

    pub(crate) fn take_state(&mut self) -> ShellState {
        std::mem::take(&mut self.state)
    }

    pub(crate) fn set_state(&mut self, state: ShellState) {
        self.state = state;
    }

    pub(crate) fn highlight_yank_duration_ms(&self) -> u32 {
        self.highlight_yank_duration_ms
    }

    // ── Multi-cursor sync accessors ────────────────────────────────────

    /// Access the cached text for multi-cursor position computation.
    pub(crate) fn text_cache(&self) -> &str {
        &self.text_cache
    }

    /// Access the line index for byte→line/col conversion.
    pub(crate) fn line_index(&self) -> &LineIndex {
        &self.line_index
    }

    /// Mutable access to the editor.
    pub(crate) fn editor_mut(&mut self) -> &mut Gd<CodeEdit> {
        &mut self.editor
    }

    /// Immutable access to the editor (for multi-cursor import).
    pub(crate) fn editor(&self) -> &Gd<CodeEdit> {
        &self.editor
    }

    /// The attached editor's InstanceId, safe to read even after the editor is freed
    /// (returns the construction-captured id; never dereferences the live `Gd`).
    pub(crate) fn editor_id(&self) -> InstanceId {
        self.cache_editor_id
    }

    /// Split borrow: simultaneous mutable access to editor, state, and
    /// pending UI actions.
    ///
    /// Required by multi-cursor sync which needs `CodeEditPort` (from editor)
    /// and `BufferState` (from shell state) simultaneously, and by any path
    /// that constructs a `CodeEditPort` (which carries `&mut Vec<PendingUiAction>`).
    pub(crate) fn editor_and_state_mut(
        &mut self,
    ) -> (
        &mut Gd<CodeEdit>,
        &mut ShellState,
        &mut Vec<PendingUiAction>,
    ) {
        (
            &mut self.editor,
            &mut self.state,
            &mut self.pending_ui_actions,
        )
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Free functions
// ═══════════════════════════════════════════════════════════════════════════════

/// Estimate viewport width in columns from pixel dimensions and font metrics.
///
/// CodeEdit exposes no column-count API, so we divide pixel width by the
/// space-character advance. Exact for monospace fonts (the code editor case);
/// only approximate if a proportional font is somehow configured. Falls back
/// to 80 columns when font metrics are unavailable or degenerate.
fn approximate_viewport_width(editor: &Gd<CodeEdit>, pixel_width: f32, font_size: i32) -> usize {
    const DEFAULT_VIEWPORT_WIDTH: usize = 80;

    if pixel_width <= 0.0 {
        return DEFAULT_VIEWPORT_WIDTH;
    }

    let Some(font) = editor.get_theme_font("font") else {
        return DEFAULT_VIEWPORT_WIDTH;
    };
    let char_width = font.get_char_size(' ' as u32, font_size).x;
    if char_width <= 0.0 {
        return DEFAULT_VIEWPORT_WIDTH;
    }

    let ratio = pixel_width / char_width;
    if !ratio.is_finite() {
        return DEFAULT_VIEWPORT_WIDTH;
    }
    let columns = (ratio as usize).min(10000);
    if columns == 0 {
        DEFAULT_VIEWPORT_WIDTH
    } else {
        columns
    }
}

/// The last line whose every row is on screen, as Vim's `w_botline - 1`:
/// Godot's last full line may show only its first wrap rows.
fn last_whole_line(editor: &Gd<CodeEdit>) -> i32 {
    let first = editor.get_first_visible_line();
    let last = editor.get_last_full_visible_line();
    if last > first
        && editor.get_last_full_visible_line_wrap_index() < editor.get_line_wrap_count(last)
    {
        editor.move_up_visible(last)
    } else {
        last
    }
}

/// Map engine `Mode` to the single-char string that Vim's `mode()` function
/// returns. Used by `handle_request_inner` when delegating to host dispatch.
fn mode_to_vim_string(mode: Mode) -> &'static str {
    match mode {
        Mode::Normal => "n",
        Mode::Insert => "i",
        Mode::Visual(VisualType::Char) => "v",
        Mode::Visual(VisualType::Line) => "V",
        Mode::Visual(VisualType::Block) => "\x16",
        Mode::Select(VisualType::Char) => "s",
        Mode::Select(VisualType::Line) => "S",
        Mode::Select(VisualType::Block) => "\x13",
        Mode::Replace => "R",
        Mode::VirtualReplace => "Rv",
        Mode::CommandLine => "c",
        Mode::OperatorPending(_) => "no",
        _ => {
            log::warn!(
                "mode_to_vim_string: unknown Mode variant {} — defaulting to Normal",
                mode
            );
            "n"
        }
    }
}

#[cfg(test)]
const HANDLED_MODES: &[vim_core::primitives::ModeKind] = &[
    vim_core::primitives::ModeKind::Normal,
    vim_core::primitives::ModeKind::Insert,
    vim_core::primitives::ModeKind::Visual,
    vim_core::primitives::ModeKind::Select,
    vim_core::primitives::ModeKind::Replace,
    vim_core::primitives::ModeKind::VirtualReplace,
    vim_core::primitives::ModeKind::CommandLine,
    vim_core::primitives::ModeKind::OperatorPending,
];

#[cfg(test)]
mod mode_coverage_tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn mode_dispatch_covers_all_variants() {
        let handled: HashSet<_> = HANDLED_MODES.iter().copied().collect();
        let all: HashSet<_> = vim_core::primitives::ModeKind::ALL
            .iter()
            .copied()
            .collect();
        let missing: Vec<_> = all.difference(&handled).collect();
        assert!(
            missing.is_empty(),
            "Unhandled ModeKind variants: {:?}",
            missing
        );
    }

    #[test]
    fn handled_modes_has_no_duplicates() {
        let mut seen = HashSet::new();
        for kind in HANDLED_MODES {
            assert!(seen.insert(kind), "Duplicate in HANDLED_MODES: {:?}", kind);
        }
    }
}

#[cfg(test)]
mod panel_command_tests {
    use super::parse_panel_command;

    #[test]
    fn the_bare_command_asks_for_the_full_listing() {
        assert_eq!(parse_panel_command("panelmap"), Some(""));
    }

    #[test]
    fn an_argument_reaches_the_explainer_verbatim() {
        assert_eq!(parse_panel_command("panelmap j"), Some("j"));
        assert_eq!(parse_panel_command("panelmap <C-h>"), Some("<C-h>"));
        // Inner whitespace is preserved rather than normalized here; the one
        // trim lives in `panel_command`.
        assert_eq!(parse_panel_command("panelmap  j"), Some(" j"));
    }

    #[test]
    fn a_longer_word_beginning_with_panelmap_is_not_claimed() {
        // The E492 guard. `starts_with("panelmap")` would swallow all of
        // these, and the user would get silence instead of "not an editor
        // command" — which reads as the plugin being broken, not as a typo.
        for cmd in [
            "panelmapfoo",
            "panelmaps",
            "panelmapping",
            "panelmap!",
            "panelmap=x",
        ] {
            assert_eq!(parse_panel_command(cmd), None, "{cmd} must reach E492");
        }
    }

    #[test]
    fn an_unrelated_command_is_not_claimed() {
        for cmd in ["", "map", "mappings", "source", "panel", "unmap panelmap"] {
            assert_eq!(parse_panel_command(cmd), None, "{cmd}");
        }
    }
}

#[cfg(test)]
mod view_metrics_tests {
    use super::{ViewKey, ViewMetrics};
    use godot::builtin::Vector2;

    fn key() -> ViewKey {
        ViewKey {
            size: Vector2::new(800.0, 600.0),
            font_size: 14,
            version: 3,
            h_scroll: false,
        }
    }

    #[test]
    fn an_unchanged_key_keeps_the_rows_and_columns() {
        let mut m = ViewMetrics::default();
        assert_eq!(m.get(key(), || (30, 100)), (30, 100));
        assert_eq!(m.get(key(), || panic!("measured again")), (30, 100));
    }

    #[test]
    fn a_line_spacing_change_measures_again_under_the_same_key() {
        let mut m = ViewMetrics::default();
        assert_eq!(m.get(key(), || (30, 100)), (30, 100));
        // A theme change: size, font size and text are unchanged.
        m.invalidate();
        assert_eq!(m.get(key(), || (20, 100)), (20, 100));
    }

    #[test]
    fn the_horizontal_scrollbar_appearing_measures_again() {
        let mut m = ViewMetrics::default();
        assert_eq!(m.get(key(), || (30, 100)), (30, 100));
        let shown = ViewKey {
            h_scroll: true,
            ..key()
        };
        assert_eq!(m.get(shown, || (29, 100)), (29, 100));
    }
}
