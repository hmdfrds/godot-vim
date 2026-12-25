//! Per-editor controller: mediates between Godot's event-driven input model
//! and vim-core's synchronous command model.
//!
//! Manages a [`VimSession<GodotHost>`] (when attached to an editor) or a bare
//! [`VimEngine`] (when detached). Each keystroke flows through
//! `VimSession::process_key()` with pre/post hooks for completion, passthrough,
//! vimdebug, IME, and perf. The controller never touches the Godot scene tree
//! directly -- UI actions that require tree access are deferred via
//! [`crate::bridge::godot_host::PendingUiAction`] for the plugin layer to execute.
//!
//! Sub-modules:
//! - [`process`] -- keystroke pipeline (`process_cycle`, `resolve_mapping_timeout`)
//! - [`completion`] -- CodeEdit autocomplete popup interception
//! - [`route`] -- one route per key: engine, Godot or swallowed
//! - [`bindings`] -- what Godot binds a key to
//! - [`perf`] -- per-keystroke latency tracking (`:perf`)
//! - [`vimdebug`] -- effect inspector (`:vimdebug watch/step`)

pub(crate) mod bindings;
pub(crate) mod completion;
pub(crate) mod indent;
pub(crate) mod perf;
mod pipeline_outcome;
mod process;
pub(crate) use process::left_to_normal;
pub(crate) mod reconcile;
pub(crate) mod route;
pub(crate) mod sync;
pub(crate) mod trace;
pub(crate) mod typist;
pub(crate) mod undo_route;
pub(crate) mod view;
pub(crate) mod vimdebug;

pub(crate) use pipeline_outcome::PipelineOutcome;

use std::collections::HashSet;

use godot::classes::CodeEdit;
use godot::prelude::*;
use vim_core::document::Document;
use vim_core::execution::{ConfigText, VimEngine, VimHost, VimSession};
use vim_core::keymap::KeyEvent;
use vim_core::primitives::Direction;
use vim_core::VimString;

use crate::bridge::godot_host::{GodotHost, PendingUiAction};
use crate::config::policy::{LoadPolicy, Tier};
use crate::host::SecurityPolicy;
use crate::multi_cursor::sync::{caret_count_differs, import_carets, report_primary};
use crate::settings::{FileAccessScope, ShellExecution};
use crate::state::ShellState;

const PERF_RING_CAPACITY: usize = 1000;

/// Window-local in Vim and kept per editor here; other window options stay
/// shared by every editor.
const LINE_NUMBER_OPTIONS: [vim_core::primitives::OptionId; 2] = [
    vim_core::primitives::OptionId::Number,
    vim_core::primitives::OptionId::RelativeNumber,
];

/// Per-keystroke budget; exceeding this logs a warning with phase breakdown.
const PERF_BUDGET_US: perf::Microseconds = perf::Microseconds(2000);

/// The panel layer's script editor keys, run as Normal-mode mappings owned
/// by [`EDITOR_KEYS_OWNER`].
///
/// A key's mapping exists only while that key, typed, is processed at a
/// place where Vim reads a Normal-mode mapping ([`Self::arm`]). A key
/// replayed by a mapping, a macro or `:normal` may meet an operator the
/// host never sees, so arming per typed key keeps those Vim's own keys.
/// The engine itself reads no Normal table after an operator or
/// mid-command (`g`, `"`, `<C-w>`), so the gate in [`Self::arm`] only
/// spares registering a mapping that could not apply.
#[derive(Debug, Default)]
pub(crate) struct EditorKeyMappings {
    keys: Vec<crate::actions::bind::EditorKey>,
    armed: bool,
}

impl EditorKeyMappings {
    /// Replace the last set with `keys`. Returns the keys no Normal-mode
    /// mapping starts with now, which are the ones that act.
    pub(crate) fn install(
        &mut self,
        engine: &mut VimEngine,
        keys: &[crate::actions::bind::EditorKey],
    ) -> Vec<crate::actions::bind::EditorKey> {
        self.disarm(engine);
        self.keys = keys.to_vec();
        self.keys
            .iter()
            .filter(|key| free_in_normal(engine, key.lhs))
            .cloned()
            .collect()
    }

    /// Before the typed `key` is processed: register its mapping if the
    /// engine is at a mapping point and no Normal-mode mapping starts with
    /// it, the user's own winning as it did over a panel key. Returns the
    /// action the mapping runs.
    pub(crate) fn arm(&mut self, engine: &mut VimEngine, key: KeyEvent) -> Option<&'static str> {
        self.disarm(engine);
        let latin = key
            .latin_key()
            .map(|latin| KeyEvent::new(latin, key.modifiers()));
        let found = self
            .keys
            .iter()
            .find(|k| k.lhs == key || Some(k.lhs) == latin)?
            .clone();
        if !at_mapping_point(engine) || !free_in_normal(engine, found.lhs) {
            return None;
        }
        use vim_core::execution::HostMapping;
        use vim_core::keymap::MappingMode;
        let mapping = HostMapping {
            modes: std::iter::once(MappingMode::Normal).collect(),
            lhs: VimString::from(found.lhs.to_vim_notation().as_ref()),
            rhs: VimString::from(format!("<Action>({})", found.action).as_str()),
            recursive: false,
            silent: true,
            description: None,
        };
        engine.register_host_mappings(EDITOR_KEYS_OWNER, &[mapping]);
        self.armed = true;
        Some(found.action)
    }

    /// After the key: drop the mapping again.
    pub(crate) fn disarm(&mut self, engine: &mut VimEngine) {
        if std::mem::take(&mut self.armed) {
            engine.unregister_host_mappings(EDITOR_KEYS_OWNER);
        }
    }
}

/// Drops the panel layer's mapping if the key's pass panics, so no
/// later entry (a mapping timeout, a file request) meets it armed.
pub(crate) struct DisarmOnUnwind<'e, T> {
    inner: &'e mut T,
    engine: fn(&mut T) -> &mut VimEngine,
}

impl<'e, T> DisarmOnUnwind<'e, T> {
    pub(crate) fn new(inner: &'e mut T, engine: fn(&mut T) -> &mut VimEngine) -> Self {
        Self { inner, engine }
    }
}

impl<T> std::ops::Deref for DisarmOnUnwind<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.inner
    }
}

impl<T> std::ops::DerefMut for DisarmOnUnwind<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.inner
    }
}

impl<T> Drop for DisarmOnUnwind<'_, T> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            (self.engine)(self.inner).unregister_host_mappings(EDITOR_KEYS_OWNER);
        }
    }
}

fn free_in_normal(engine: &VimEngine, key: KeyEvent) -> bool {
    use vim_core::keymap::{MappingMode, TrieLookup};
    matches!(
        engine.keymap().lookup(MappingMode::Normal, &[key]),
        TrieLookup::NoMatch
    )
}

/// Whether the engine is in Normal mode and the next key starts a command,
/// behind at most a register and a count: where Vim reads a Normal-mode
/// mapping (`getchar.c` `get_real_state()`, `normal.c` `++no_mapping`).
fn at_mapping_point(engine: &VimEngine) -> bool {
    if engine.mode() != vim_core::primitives::Mode::Normal || engine.pending_operator().is_some() {
        return false;
    }
    let shown = engine.pending_command_display();
    let mut rest = shown.as_str();
    if let Some(after) = rest.strip_prefix('"') {
        let mut chars = after.chars();
        if chars.next().is_none() {
            return false;
        }
        rest = chars.as_str();
    }
    rest.chars().all(|c| c.is_ascii_digit())
}

/// The owner of the mappings [`EditorKeyMappings`] registers.
pub(crate) const EDITOR_KEYS_OWNER: &str = "panelmap";

/// Editor-idiom multi-cursor bindings, loaded before every vimrc.
const SEEDED_DEFAULTS: &str = "nmap <C-S-Down> :addcursor below<CR>\n\
     vmap <C-S-Down> :addcursor below<CR>\n\
     nmap <C-S-Up> :addcursor above<CR>\n\
     vmap <C-S-Up> :addcursor above<CR>\n\
     nmap <C-S-l> :selectall<CR>\n\
     vmap <C-S-l> :selectall<CR>\n\
     nmap <leader>mn :addnext<CR>\n\
     nmap <leader>mN :addprev<CR>\n\
     nmap <leader>ma :selectall<CR>\n\
     nmap <leader>ms :cursorsplit<CR>\n\
     nmap <leader>mx :cursorremove<CR>\n\
     nmap <leader>mp :cursorprimary next<CR>\n\
     nmap <leader>mf :cursorfilter<Space>\n\
     nmap <leader>mF :cursorfilter!<Space>";

/// Lines a load prints at most: Godot's Output took tens of seconds for the
/// 20,000 refusals of a hostile 1 MB project vimrc.
pub(crate) const MAX_REPORT_LINES: usize = 100;

/// What loading a config showed: the first errors, refusals and warnings
/// where they were raised, and how many of each.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct LoadReport {
    /// `{file}:{line}: {message}`, as Vim names the place of an error; the
    /// first [`MAX_REPORT_LINES`].
    pub(crate) lines: Vec<String>,
    /// Errors other than Sandbox refusals.
    pub(crate) errors: u32,
    /// Commands the Sandbox refused.
    pub(crate) refused: u32,
    /// Lines that ran but did not take effect, such as an indent option
    /// Godot sets.
    pub(crate) warnings: u32,
    /// Lines that took effect in part, named but not counted in the status.
    pub(crate) notes: u32,
}

impl LoadReport {
    fn error(
        &mut self,
        error: &vim_core::errors::VimError,
        source: Option<&vim_core::effects::SourceContext>,
    ) {
        let message = error.to_string();
        if message.starts_with("E48:") {
            self.refused += 1;
        } else {
            self.errors += 1;
        }
        if self.lines.len() < MAX_REPORT_LINES {
            self.lines.push(match source {
                Some(place) => format!("{}:{}: {message}", place.file, place.line),
                None => message,
            });
        }
    }

    /// A line that ran without effect, already `{file}:{line}: {message}`.
    pub(crate) fn warn(&mut self, line: String) {
        self.warnings += 1;
        if self.lines.len() < MAX_REPORT_LINES {
            self.lines.push(line);
        }
    }

    /// A line that took effect in part, already `{file}:{line}: {message}`.
    pub(crate) fn note(&mut self, line: String) {
        self.notes += 1;
        if self.lines.len() < MAX_REPORT_LINES {
            self.lines.push(line);
        }
    }

    fn add(&mut self, other: Self) {
        let room = MAX_REPORT_LINES - self.lines.len();
        self.lines.extend(other.lines.into_iter().take(room));
        self.errors += other.errors;
        self.refused += other.refused;
        self.warnings += other.warnings;
        self.notes += other.notes;
    }

    /// The lines to print, then how many more there were.
    pub(crate) fn output(&self) -> impl Iterator<Item = String> + '_ {
        let shown = (self.errors + self.refused + self.warnings + self.notes) as usize;
        let more = shown.saturating_sub(self.lines.len());
        let summary = (more > 0).then(|| {
            format!(
                "{more} more not shown; the status bar counts every error, refused command \
                 and ignored option"
            )
        });
        self.lines.iter().cloned().chain(summary)
    }
}

/// Transient per-cycle / per-keystroke state that must be reset on every
/// cleanup path (dead editor, panic recovery, tab switch).
///
/// Grouping these fields into a single struct with a [`reset()`](Self::reset)
/// method ensures that all cleanup call-sites stay in sync — adding a new
/// transient field automatically gets cleaned up everywhere.
pub(crate) struct TransientShellState {
    /// Cross-drain runaway guard: catches `:norm` calling back into `drain_pending`.
    operations_this_cycle: u32,
    /// Deferred for the plugin layer (scene tree owner) after `process_cycle`.
    pending_ui_actions: Vec<PendingUiAction>,
    /// Effect inspector state (`:vimdebug watch/step`).
    vimdebug: vimdebug::VimdebugState,
    /// Pass-2 effects deferred by vimdebug step-mode.
    pending_step_effects: Option<Vec<vim_core::effects::Effect>>,
}

impl TransientShellState {
    fn new() -> Self {
        Self {
            operations_this_cycle: 0,
            pending_ui_actions: Vec::new(),
            vimdebug: vimdebug::VimdebugState::default(),
            pending_step_effects: None,
        }
    }

    /// Reset all transient fields to their clean defaults.
    ///
    /// Called by every cleanup path (dead editor, panic recovery, tab switch)
    /// to guarantee no stale state leaks across boundaries.
    fn reset(&mut self) {
        let Self {
            operations_this_cycle,
            pending_ui_actions,
            vimdebug,
            pending_step_effects,
        } = self;
        *operations_this_cycle = 0;
        pending_ui_actions.clear();
        vimdebug.set_mode(vimdebug::VimdebugMode::Off);
        *pending_step_effects = None;
    }
}

#[allow(clippy::large_enum_variant)]
pub(crate) enum ControllerPhase {
    Attached {
        session: VimSession<GodotHost>,
    },
    Detached {
        engine: VimEngine,
        state: ShellState,
    },
}

pub(crate) struct ControllerContext {
    pub(crate) transient: TransientShellState,
    pub(crate) passthrough_keys: HashSet<KeyEvent>,
    pub(crate) security_policy: SecurityPolicy,
    pub(crate) perf: perf::PerfTracker,
    /// 0 = disabled.
    pub(crate) highlight_yank_duration_ms: u32,
    /// Whether Godot's native code completion should auto-trigger on typing.
    /// Mirrors `text_editor/completion/code_complete_enabled` from EditorSettings.
    pub(crate) code_complete_enabled: bool,
    /// The snapshot last pushed into the engine's options, so the next push
    /// writes only what changed. `None` makes the next push write everything.
    pub(crate) last_applied: Option<crate::settings::SettingsSnapshot>,
    /// Set while [`VimController::attach_session`] or
    /// [`VimController::detach_session`] has its placeholder engine in
    /// `phase`, and cleared when the swap completes. Still set afterwards
    /// only if a panic interrupted the swap, leaving a fresh engine that never
    /// received the settings or the vimrc.
    pub(crate) swap_in_flight: bool,
    /// Vim's `:filetype` switches, written by the `filetype_plugin` Editor
    /// Setting and by `filetype` lines in the vimrc, whichever changed last.
    pub(crate) filetype: crate::ftplugin::Switches,
    /// `number` and `relativenumber` for an editor without its own: the
    /// global values after the Line Number Mode seed and the vimrc, never
    /// after a typed `:set`.
    pub(crate) line_number_default: (bool, bool),
    /// File requests of a detached host, until the plugin takes them.
    pub(crate) file_requests: Vec<crate::host::file::FileRequest>,
    /// The panel layer's keys in the script editor.
    pub(crate) editor_keys: EditorKeyMappings,
    /// `plugins/GodotVim/input/vim_keys_priority`.
    pub(crate) vim_keys_priority: bool,
    /// The notice the last routed key earned, for the plugin to take.
    pub(crate) key_notice: Option<(KeyEvent, vim_core::primitives::Mode, route::KeyNotice)>,
    /// The last routed key went to Godot to type, with its class.
    pub(crate) host_typed: Option<crate::state::sync::NotedKey>,
}

/// Per-editor orchestrator that bridges Godot's event-driven input to
/// vim-core's synchronous command model.
///
/// Created once in `enter_tree`, shared across all editor tabs. The engine
/// persists across attach/detach cycles; the host (`GodotHost`) is created
/// on attach and destroyed on detach. Between attach and detach, the engine
/// and host live together in a [`VimSession`]. When detached, the engine is
/// stored bare in [`ControllerPhase::Detached`].
///
/// Split into `phase` + `ctx` so that methods can borrow the session (via
/// `phase`) and transient/config state (via `ctx`) simultaneously without
/// conflicting `&mut self` borrows.
pub(crate) struct VimController {
    pub(crate) phase: ControllerPhase,
    pub(crate) ctx: ControllerContext,
}

impl VimController {
    #[must_use]
    pub(crate) fn new() -> Self {
        let mut engine = VimEngine::new();
        indent::own_options(&mut engine);
        // The undo store's size, unless a vimrc sets another.
        engine
            .options_mut()
            .set_undolevels(Some(crate::state::undo_store::DEFAULT_UNDOLEVELS));
        Self {
            phase: ControllerPhase::Detached {
                engine,
                state: ShellState::default(),
            },
            ctx: ControllerContext {
                transient: TransientShellState::new(),
                passthrough_keys: HashSet::new(),
                security_policy: SecurityPolicy {
                    shell_execution: ShellExecution::Disabled,
                    file_access_scope: FileAccessScope::ProjectOnly,
                },
                perf: perf::PerfTracker::new(PERF_RING_CAPACITY, PERF_BUDGET_US),
                highlight_yank_duration_ms: u32::try_from(
                    crate::settings::defaults::HIGHLIGHT_YANK_DURATION,
                )
                .unwrap_or(150),
                code_complete_enabled: true,
                last_applied: None,
                swap_in_flight: false,
                filetype: crate::ftplugin::Switches::default(),
                line_number_default: (false, false),
                file_requests: Vec::new(),
                editor_keys: EditorKeyMappings::default(),
                vim_keys_priority: crate::settings::defaults::VIM_KEYS_PRIORITY,
                key_notice: None,
                host_typed: None,
            },
        }
    }

    // ── Engine accessors (work in both attached and detached state) ───

    pub(crate) fn engine(&self) -> &VimEngine {
        match &self.phase {
            ControllerPhase::Attached { session } => session.engine(),
            ControllerPhase::Detached { engine, .. } => engine,
        }
    }

    pub(crate) fn engine_mut(&mut self) -> &mut VimEngine {
        match &mut self.phase {
            ControllerPhase::Attached { session } => session.engine_mut(),
            ControllerPhase::Detached { engine, .. } => engine,
        }
    }

    /// Number of active cursors (1 = single cursor, >1 = multi-cursor active).
    pub(crate) fn cursor_count(&self) -> usize {
        self.engine().state().multi_cursor().selections().len()
    }

    /// Mutable access to the host's shell state.
    ///
    /// Returns `None` when detached (no active session).
    fn host_state_mut(&mut self) -> Option<&mut ShellState> {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return None;
        };
        Some(session.host_mut().state_mut())
    }

    /// The shell state in either phase: the host's while attached, the
    /// parked one while detached. Saved buffer states live in it both ways.
    fn shell_state_mut(&mut self) -> &mut ShellState {
        match self.phase {
            ControllerPhase::Attached { ref mut session } => session.host_mut().state_mut(),
            ControllerPhase::Detached { ref mut state, .. } => state,
        }
    }

    /// What Godot's undo and redo were classified as in `editor`'s buffer.
    pub(crate) fn undo_counters(
        &self,
        editor: InstanceId,
    ) -> Option<crate::state::undo_journal::UndoCounters> {
        let state = match &self.phase {
            ControllerPhase::Attached { session } => session.host().state(),
            ControllerPhase::Detached { state, .. } => state,
        };
        state.buffer_ref(editor).map(|b| b.sync().journal.counters)
    }

    // ── Attach / detach lifecycle ────────────────────────────────────

    /// Create a `VimSession<GodotHost>` by taking the detached engine and
    /// pairing it with a new `GodotHost` wrapping the given editor.
    ///
    /// Must only be called when detached.
    /// Syncs controller-level config (security policy, highlight yank duration,
    /// auto-complete) into the new host.
    pub(crate) fn attach_session(&mut self, editor: Gd<CodeEdit>) {
        self.ctx.swap_in_flight = true;
        let old_phase = std::mem::replace(
            &mut self.phase,
            // Temporary placeholder; overwritten below.
            ControllerPhase::Detached {
                engine: VimEngine::new(),
                state: ShellState::default(),
            },
        );
        let (engine, state) = match old_phase {
            ControllerPhase::Detached { engine, state } => (engine, state),
            ControllerPhase::Attached { session } => {
                // Should be unreachable once detach paths are correct, but never panic:
                // reclaim engine+state from the stranded session instead of UB-on-unwind.
                log::warn!("attach_session: recovered from stranded Attached phase");
                let (engine, mut host) = session.into_parts();
                let state = host.take_state();
                (engine, state)
            }
        };
        let mut host = GodotHost::new(editor);
        host.set_state(state);
        // The engine's restored history ends at the text agreed at the last
        // detach; `pull_on_attach` then records what Godot changed since.
        host.restore_parked_text();
        host.set_security_policy(self.ctx.security_policy);
        host.set_highlight_yank_duration_ms(self.ctx.highlight_yank_duration_ms);
        host.set_code_complete_enabled(self.ctx.code_complete_enabled);
        let mut session = VimSession::from_parts(engine, host);
        let initial_text = session.host().text().to_owned();
        session.engine_mut().set_shadow_text(initial_text);
        self.phase = ControllerPhase::Attached { session };
        self.ctx.swap_in_flight = false;
    }

    /// Decompose the active session: drop the host, reclaim the engine.
    ///
    /// Returns the `GodotHost` for any final cleanup the caller needs.
    /// No-ops if already detached.
    pub(crate) fn detach_session(&mut self) -> Option<GodotHost> {
        self.ctx.swap_in_flight = true;
        let old_phase = std::mem::replace(
            &mut self.phase,
            ControllerPhase::Detached {
                engine: VimEngine::new(),
                state: ShellState::default(),
            },
        );
        let host = match old_phase {
            ControllerPhase::Attached { session } => {
                let (mut engine, mut host) = session.into_parts();
                sync::leave_held_keys(&mut engine);
                self.ctx.file_requests.extend(host.take_file_requests());
                host.park_agreed_text();
                let state = host.take_state();
                self.phase = ControllerPhase::Detached { engine, state };
                Some(host)
            }
            detached @ ControllerPhase::Detached { .. } => {
                self.phase = detached;
                None
            }
        };
        self.ctx.swap_in_flight = false;
        host
    }

    /// Whether a panic interrupted [`attach_session`](Self::attach_session)
    /// or [`detach_session`](Self::detach_session) and left its placeholder
    /// engine in place. Clears the flag. When it was set, the push record is
    /// forgotten too, since the fresh engine received nothing; the caller
    /// then pushes the settings and sources the vimrc again.
    ///
    /// Panic recovery must check this before it detaches, because a
    /// completed `detach_session` clears the flag.
    pub(crate) fn take_replaced_engine(&mut self) -> bool {
        let replaced = std::mem::take(&mut self.ctx.swap_in_flight);
        if replaced {
            self.forget_applied_settings();
        }
        replaced
    }

    /// Whether a session is currently active (editor attached).
    #[must_use]
    pub(crate) fn is_attached(&self) -> bool {
        matches!(self.phase, ControllerPhase::Attached { .. })
    }

    /// A completion popup Godot opens now was not asked for: outside Insert
    /// and Replace, or while the engine holds keys (a mapping prefix it
    /// holds; one Godot typed is in the text, as in vanilla).
    pub(crate) fn popup_unwanted(&self) -> bool {
        let engine = self.engine();
        let mode = engine.mode();
        !(mode.is_insert() || mode.is_replace())
            || (engine.key_hold().is_some() && !engine.has_host_prefix())
    }

    /// The OS IME should be off now (see [`process::keeps_ime`]).
    pub(crate) fn ime_unwanted(&self) -> bool {
        !process::keeps_ime(self.engine().mode())
    }

    /// The last routed key went to Godot to type.
    pub(crate) fn host_typed(&self) -> bool {
        self.ctx.host_typed.is_some()
    }

    /// The notice the last key earned (see [`route::key_notice`]).
    pub(crate) fn take_key_notice(
        &mut self,
    ) -> Option<(KeyEvent, vim_core::primitives::Mode, route::KeyNotice)> {
        self.ctx.key_notice.take()
    }

    /// Whether the user's Godot shortcuts alone take `key` from the engine
    /// in Normal mode at rest; `None` while the engine is elsewhere.
    pub(crate) fn moved_by_shortcut(
        &self,
        key: KeyEvent,
        godot: route::GodotFacts,
    ) -> Option<bool> {
        let engine = self.engine();
        if engine.mode() != vim_core::primitives::Mode::Normal || engine.key_hold().is_some() {
            return None;
        }
        let facts = route::RouteFacts::read(
            engine,
            key,
            &self.ctx.passthrough_keys,
            godot,
            self.ctx.vim_keys_priority,
            None,
            false,
        );
        Some(route::moved_by_shortcut(&facts))
    }

    // ── Configuration setters ─────────────────────────────────────────

    pub(crate) fn set_passthrough_keys(&mut self, keys: &[KeyEvent]) {
        self.ctx.passthrough_keys = keys.iter().copied().collect();
    }

    pub(crate) fn set_security_policy(&mut self, policy: SecurityPolicy) {
        self.ctx.security_policy = policy;
    }

    pub(crate) fn set_highlight_yank_duration(&mut self, ms: u32) {
        self.ctx.highlight_yank_duration_ms = ms;
    }

    /// Push an Editor Settings snapshot into the engine and the host config.
    ///
    /// Engine options get only the fields that changed since the last push
    /// (see [`SettingsSnapshot::option_delta`]), so a user's `:set` survives
    /// unrelated settings events. A changed field is written the way `:set`
    /// writes it, in every buffer (see [`set_option_everywhere`]), so the
    /// last change wins. A full push (`prev` forgotten) only seeds the
    /// global values, like a vimrc `:setglobal`: it is not a change the user
    /// made, and must not drop a `:setlocal` the buffers hold. The host-side
    /// fields below are not reachable from `:set` and are written every time.
    ///
    /// [`SettingsSnapshot::option_delta`]: crate::settings::SettingsSnapshot::option_delta
    /// [`set_option_everywhere`]: Self::set_option_everywhere
    pub(crate) fn apply_settings(&mut self, snapshot: &crate::settings::SettingsSnapshot) {
        let prev = self.ctx.last_applied.take();
        let seeding = prev.is_none();
        let mut reseed_numbers = false;
        for (id, value) in snapshot.option_delta(prev.as_ref()) {
            reseed_numbers |= LINE_NUMBER_OPTIONS.contains(&id);
            if seeding {
                self.engine_mut().options_mut().set_option(id, &value);
            } else {
                self.set_option_everywhere(id, &value);
            }
        }
        self.engine_mut().invalidate_option_cache();
        if reseed_numbers {
            self.capture_line_number_default();
            // A changed Line Number Mode or Show Line Numbers is the newest
            // writer in every editor; a full push only seeds the globals.
            if !seeding {
                self.shell_state_mut().forget_line_numbers();
                self.set_window_line_numbers(Default::default());
            }
        }
        // The setting is `filetype plugin on|off`: turning it on turns
        // detection on too, as `filetype plugin on` does after a vimrc
        // `filetype off`. A full push only seeds the plugin switch.
        match prev {
            Some(ref p) if p.filetype_plugin != snapshot.filetype_plugin => {
                self.ctx.filetype.apply(crate::ftplugin::FiletypeCommand {
                    detection: snapshot.filetype_plugin.then_some(true),
                    plugin: Some(snapshot.filetype_plugin),
                });
            }
            Some(_) => {}
            None => self.ctx.filetype.plugin = snapshot.filetype_plugin,
        }
        self.ctx.last_applied = Some(snapshot.clone());
        self.set_passthrough_keys(&snapshot.passthrough_keys);
        self.ctx.vim_keys_priority = snapshot.vim_keys_priority;
        self.shell_state_mut().typist_mut().stored = snapshot.engine_insert;
        self.shell_state_mut().godot_undo_mut().stored = snapshot.godot_undo;
        self.set_security_policy(crate::host::SecurityPolicy {
            shell_execution: snapshot.shell_execution,
            file_access_scope: snapshot.file_access_scope,
        });
        self.set_highlight_yank_duration(snapshot.highlight_yank_duration);
        self.ctx.code_complete_enabled = snapshot.code_complete_enabled;
        if let ControllerPhase::Attached { ref mut session } = self.phase {
            session
                .host_mut()
                .set_code_complete_enabled(snapshot.code_complete_enabled);
        }
    }

    /// Set an option the way `:set` does, in the current buffer and in every
    /// buffer the user has left: the global value changes, and a local value
    /// any of them got from an earlier `:set` or `:setlocal` is dropped.
    ///
    /// Since vim-core v0.8.0 every path reads the resolved options, so a
    /// local value wins over the global layer. Writing only the global layer
    /// (`options_mut()`) left a buffer that had run `:set tw=20` wrapping at
    /// 20 after the user changed the Editor Setting.
    pub(crate) fn set_option_everywhere(
        &mut self,
        id: vim_core::primitives::OptionId,
        value: &vim_core::primitives::OptionValue,
    ) {
        self.engine_mut().set_option(id, value);
        for saved in self.shell_state_mut().saved_engine_states_mut() {
            saved.clear_local_option(id);
        }
    }

    /// Forget what was pushed into the engine's options, so the next
    /// [`apply_settings`](Self::apply_settings) writes every field and the
    /// next indent follow writes unconditionally.
    ///
    /// Called wherever the engine's options may no longer hold what was last
    /// pushed: a delta against a stale record would skip fields the engine
    /// never received. Only there: forgetting while the engine still holds
    /// a user's `:set` makes the next unrelated settings event revert it.
    pub(crate) fn forget_applied_settings(&mut self) {
        self.ctx.last_applied = None;
        self.shell_state_mut().set_synced_indent(None);
    }

    // ── Public accessors ─────────────────────────────────────────────

    /// Build a snapshot of UI-relevant state for the rendering layer.
    ///
    /// **Side effect:** Drains one-shot events (`substitute_preview`,
    /// `highlight_yank`) from shell state. Safe to call once per cycle
    /// only — Godot's single-threaded signal model guarantees this.
    pub(crate) fn ui_snapshot(&mut self, editor_id: InstanceId) -> crate::types::UiSnapshot {
        // Extract engine-owned values first (immutable borrow of engine).
        let mode = self.engine().mode();
        let cmdline_prompt = if mode.is_command_line() {
            Some(self.engine().state().command_line().prompt())
        } else {
            None
        };
        let cmdline_input = VimString::from(self.engine().state().command_line().input());
        let cmdline_cursor = self.engine().state().command_line().cursor();
        let recording_register = self
            .engine()
            .state()
            .macros()
            .recording_register()
            .map(|r| r.char());
        let search_pattern = self.engine().state().search().pattern().map(|p| {
            (
                VimString::from(p),
                Direction::from(self.engine().state().search().direction()),
            )
        });
        let pending_keys = self.engine().pending_mapping_display();
        let pending_command = self.engine().pending_command_display();
        let cursor_count = self.cursor_count();
        let line_numbers = self.line_number_view();

        // Now borrow host state mutably for shell-state fields.
        let (
            message,
            hlsearch_enabled,
            cursor_style,
            visual_head,
            block_visual,
            substitute_preview,
            highlight_yank,
        ) = if let ControllerPhase::Attached { ref mut session } = self.phase {
            let state = session.host_mut().state_mut();
            let message = state.globals().message_status().clone();
            let hlsearch_enabled = state.globals().hlsearch_enabled();
            let cursor_style = state.cursor_style();
            let visual_head = state
                .buffer_ref(editor_id)
                .and_then(|b| b.visual().map(|v| v.head_pos));
            let block_visual = if matches!(
                mode,
                vim_core::primitives::Mode::Visual(vim_core::primitives::VisualType::Block)
            ) {
                state.buffer_ref(editor_id).and_then(|b| {
                    b.visual().map(|v| crate::types::BlockVisualGeometry {
                        anchor_line: v.anchor_pos.line,
                        anchor_col: v.anchor_pos.col,
                        head_line: v.head_pos.line,
                        head_col: v.head_pos.col,
                    })
                })
            } else {
                None
            };
            let substitute_preview = state.take_substitute_preview();
            let highlight_yank = state.take_highlight_yank();
            (
                message,
                hlsearch_enabled,
                cursor_style,
                visual_head,
                block_visual,
                substitute_preview,
                highlight_yank,
            )
        } else {
            use crate::types::StatusMessage;
            use vim_core::primitives::CursorStyle;
            (
                StatusMessage::default(),
                false,
                CursorStyle::for_mode(mode),
                None,
                None,
                None,
                None,
            )
        };

        let vimdebug = match (
            self.ctx.transient.vimdebug.provenance().cloned(),
            self.ctx.transient.vimdebug.effects_summary().cloned(),
        ) {
            (Some(provenance), Some(effects)) => {
                match self.ctx.transient.vimdebug.step_status_line() {
                    Some(step_status) => crate::types::VimdebugSnapshot::Step {
                        provenance,
                        effects,
                        range: self.ctx.transient.vimdebug.range(),
                        step_status,
                    },
                    None => crate::types::VimdebugSnapshot::Watch {
                        provenance,
                        effects,
                        range: self.ctx.transient.vimdebug.range(),
                    },
                }
            }
            _ => crate::types::VimdebugSnapshot::Inactive,
        };

        crate::types::UiSnapshot {
            mode,
            cursor_style,
            message,
            cmdline: crate::types::CommandLineState {
                prompt: cmdline_prompt,
                input: cmdline_input,
                cursor: cmdline_cursor,
            },
            recording_register,
            search_pattern,
            hlsearch_enabled,
            visual_head,
            pending_keys,
            pending_command,
            substitute_preview,
            vimdebug,
            highlight_yank,
            block_visual,
            cursor_count,
            line_numbers,
        }
    }

    /// What the attached editor's effective `number` and `relativenumber`
    /// draw, and whether they differ from the Line Number Mode seed.
    pub(crate) fn line_number_view(&self) -> crate::types::LineNumberView {
        use vim_core::primitives::{OptionId, OptionValue};
        let on = |id| matches!(self.engine().effective_option(id), OptionValue::Bool(true));
        let pair = (on(OptionId::Number), on(OptionId::RelativeNumber));
        let seed = self
            .ctx
            .last_applied
            .as_ref()
            .map(crate::settings::SettingsSnapshot::line_number_seed);
        crate::types::LineNumberView {
            mode: crate::settings::LineNumberMode::from_options(pair.0, pair.1),
            explicit: seed.is_some_and(|seed| seed != pair),
        }
    }

    /// The engine's global `number` and `relativenumber` become the default
    /// for every editor without its own.
    fn capture_line_number_default(&mut self) {
        let opts = self.engine().options();
        self.ctx.line_number_default = (opts.number(), opts.relativenumber());
    }

    /// Put `values` into the current window's `number` and
    /// `relativenumber`, the default for any that `values` lacks.
    fn set_window_line_numbers(&mut self, values: vim_core::primitives::OptionOverrides) {
        use vim_core::primitives::OptionValue;
        let (number, relativenumber) = self.ctx.line_number_default;
        let engine = self.engine_mut();
        let mut window = engine.take_window_overrides();
        for (id, default) in LINE_NUMBER_OPTIONS
            .into_iter()
            .zip([number, relativenumber])
        {
            let value = values
                .get(id)
                .cloned()
                .unwrap_or(OptionValue::Bool(default));
            window.set(id, value);
        }
        engine.set_window_overrides(window);
    }

    // ── Intent-revealing methods ─────────────────────────────────────
    //
    // Narrow, purpose-specific operations that limit the surface area
    // external callers can touch (vs. raw engine_mut()/state_mut()).

    /// Make the engine's `expandtab`, `shiftwidth` and `tabstop` Godot's
    /// `live` values, in every buffer: Godot owns indentation. Every engine
    /// entry does this first (`sync::begin_entry`); attach does it too.
    pub(crate) fn follow_godot_indent(&mut self, live: indent::Indent) -> indent::Followed {
        match &mut self.phase {
            ControllerPhase::Attached { session } => {
                let (engine, host) = session.engine_and_host_mut();
                indent::follow(engine, host.state_mut(), live)
            }
            ControllerPhase::Detached { engine, state } => indent::follow(engine, state, live),
        }
    }

    /// Detect the attached buffer's filetype and bring its own options up to
    /// date: the `commentstring` from Godot's comment delimiter and, when
    /// filetype plugins run, the plugin's `:setlocal` lines (see
    /// [`crate::ftplugin`]).
    ///
    /// Runs once per buffer: the record kept with the buffer's shell state
    /// says what was applied, and nothing is written again until the
    /// filetype, the plugin switch or the delimiter changes. A `:setlocal`
    /// the user made in between therefore survives buffer switches, which
    /// save and restore the buffer's options with the rest of its engine
    /// state. A path the script list does not show on a later attach does
    /// not count as a change: the buffer's last readable path is used.
    /// Must run after [`restore_buffer_engine_state`].
    ///
    /// The old commentstring sync wrote the global value on every attach,
    /// so a shader's `//` leaked into the next text file and a user's
    /// `:set cms` was overwritten; this writes the buffer's own value.
    ///
    /// [`restore_buffer_engine_state`]: Self::restore_buffer_engine_state
    pub(crate) fn setup_filetype(
        &mut self,
        editor_id: InstanceId,
        signals: &crate::ftplugin::detect::Signals,
    ) {
        use crate::ftplugin::{detect, runtime};
        // An unreadable path is no news: the script list hides a file its
        // filter does not match, and the buffer's file has not changed, so
        // detect from the last path read rather than undo its plugin.
        let buffer = self.shell_state_mut().buffer(editor_id);
        let remembered;
        let signals = match &signals.file_path {
            Some(path) => {
                buffer.set_file_path(path.clone());
                signals
            }
            None => match buffer.file_path() {
                Some(path) => {
                    remembered = detect::Signals {
                        file_path: Some(path.to_owned()),
                        ..signals.clone()
                    };
                    &remembered
                }
                None => signals,
            },
        };
        let switches = self.ctx.filetype;
        let filetype = if switches.detection {
            detect::detect(signals)
        } else {
            None
        };
        let setup = runtime::Setup {
            filetype,
            plugin: switches.plugins_run(),
            commentstring: detect::line_comment_delimiter(&signals.comment_delimiters)
                .map(|d| format!("{d} %s")),
        };
        // Only for filetype-specific mappings; options are set below.
        self.engine_mut()
            .set_filetype(filetype.map(detect::Filetype::name));

        let prev = self.shell_state_mut().buffer(editor_id).ftplugin().cloned();
        let engine = self.engine_mut();
        let mut overrides = engine.take_buffer_overrides();
        let applied = runtime::update(prev.as_ref(), setup, engine.options(), &mut overrides);
        engine.set_buffer_overrides(overrides);
        if let Some(applied) = applied {
            log::debug!(
                "ftplugin: editor #{} filetype={:?} plugin={} touched={:?}",
                editor_id.to_i64(),
                applied.setup.filetype.map(detect::Filetype::name),
                applied.setup.plugin,
                applied.touched
            );
            self.shell_state_mut()
                .buffer(editor_id)
                .set_ftplugin(applied);
        }
    }

    /// Where the key about to run the engine came from (`None` once it
    /// ran): Godot types a replayed key only for its own `gui_input`.
    pub(crate) fn set_key_stage(
        &mut self,
        stage: Option<crate::bridge::host_typing::KeyStage>,
        line_keys: bindings::LineKeys,
    ) {
        if let ControllerPhase::Attached { session } = &mut self.phase {
            session.host_mut().set_key_stage(stage, line_keys);
        }
    }

    /// Auto Brace Complete turned on or off while the file is open: sync
    /// again before the key.
    fn follow_auto_pairs(&mut self, editor: &Gd<godot::classes::CodeEdit>) {
        let engine_pairs = self.engine().options().auto_pairs().is_some();
        if editor.is_auto_brace_completion_enabled() != engine_pairs {
            self.sync_auto_pairs(editor);
        }
    }

    /// Sync Godot's pairs: vim-core pairs the single-character ones while
    /// Godot's auto-pairing is on, and Enter between any pair moves its
    /// closer below, as Godot's `_new_line` does whether it is on or not.
    pub(crate) fn sync_auto_pairs(&mut self, editor: &Gd<godot::classes::CodeEdit>) {
        use vim_core::primitives::{AutoPairs, Pair};

        let all: Vec<(String, String)> = editor
            .get_auto_brace_completion_pairs()
            .iter_shared()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        if let ControllerPhase::Attached { session } = &mut self.phase {
            session.host_mut().set_close_keys(all.clone());
        }

        if !editor.is_auto_brace_completion_enabled() {
            self.engine_mut().options_mut().set_auto_pairs(None);
            return;
        }

        let mut pairs = Vec::new();
        for (open_str, close_str) in &all {
            let mut open_chars = open_str.chars();
            let mut close_chars = close_str.chars();
            if let (Some(open), None, Some(close), None) = (
                open_chars.next(),
                open_chars.next(),
                close_chars.next(),
                close_chars.next(),
            ) {
                pairs.push(Pair { open, close });
            }
        }

        self.engine_mut()
            .options_mut()
            .set_auto_pairs(Some(AutoPairs {
                pairs: pairs.into(),
            }));
    }

    /// Restore per-buffer engine state for the given editor.
    ///
    /// Retrieves the saved `BufferLocalState` from `BufferState` (or uses
    /// `Default` for first-visit buffers) and calls `engine.on_buffer_enter()`
    /// to restore marks, changelist, last_visual, sticky_column, buffer_overrides,
    /// buffer_mappings, and exchange.
    ///
    /// The window's `number` and `relativenumber` become the ones this editor
    /// had when it was left, or the default for an editor not yet visited.
    pub(crate) fn restore_buffer_engine_state(&mut self, editor_id: InstanceId) {
        let buffer = self.shell_state_mut().buffer(editor_id);
        let engine_state = buffer.take_engine_state().unwrap_or_default();
        let line_numbers = buffer.take_line_numbers();
        self.engine_mut().on_buffer_enter(engine_state);
        self.set_window_line_numbers(line_numbers);
    }

    /// Evict buffer state for editors freed since the last sweep.
    ///
    /// Called from `attach()` and `perform_detach()` — natural choke points
    /// since every editor lifecycle transition passes through them. Uses
    /// Godot's ObjectDB to probe liveness.
    pub(crate) fn sweep_stale_buffers(&mut self) {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return;
        };
        let removed = session.host_mut().state_mut().sweep_invalid_buffers(|id| {
            Gd::<godot::classes::Object>::try_from_instance_id(id).is_ok()
        });
        if !removed.is_empty() {
            log::debug!(
                "sweep_stale_buffers: evicted {} stale buffer(s)",
                removed.len()
            );
        }
        for id in removed {
            log::debug!("Evicted stale buffer state for editor #{}", id.to_i64());
        }
    }

    #[must_use]
    pub(crate) fn mode(&self) -> vim_core::primitives::Mode {
        self.engine().mode()
    }

    /// Canonical Tier 1 cleanup: comprehensive internal reset when no editor
    /// is available (dead editor, panic recovery, tab switch).
    ///
    /// Delegates to [`VimEngine::emergency_reset`] which clears parser, mode,
    /// state, typeahead, host pending, recording, command-line session,
    /// cmd_buffer, is_repeating, and changelist in one call. Then discards
    /// any orphaned undo group pending text, clears substitute preview, and
    /// resets all transient shell state.
    pub(crate) fn force_cleanup_without_editor(&mut self) {
        log::debug!("force_cleanup_without_editor: canonical Tier 1 reset");
        self.engine_mut().emergency_reset();
        if let ControllerPhase::Attached { ref mut session } = self.phase {
            let host = session.host_mut();
            let editor_id = host.editor_id();
            // Discard any pending undo group text (orphaned begin_group).
            host.state_mut()
                .buffer(editor_id)
                .undo_store_mut()
                .take_pending_text();
            host.state_mut().clear_substitute_preview();
            host.state_mut().take_highlight_yank();
        }
        self.ctx.transient.reset();
    }

    /// Reset parser state — clears pending operator (e.g. `d` waiting for
    /// motion) so it doesn't leak to the next editor.
    ///
    /// Does NOT abort macro recording. Recording is a session-level concept
    /// that survives buffer switches, matching Vim's behavior where `qa...`
    /// continues across `:edit` commands. Recording is only aborted by
    /// emergency paths (`force_cleanup_without_editor` → `emergency_reset`).
    pub(crate) fn engine_reset_parser(&mut self) {
        self.engine_mut().reset_parser();
    }

    /// Convenience wrapper to reset transient shell state without touching
    /// the engine or undo depth. Used by cleanup paths that handle engine
    /// reset separately (e.g., the normal detach path).
    pub(crate) fn reset_transients(&mut self) {
        self.ctx.transient.reset();
    }

    /// Clear multi-cursor state on buffer leave. Multi-cursor is per-buffer
    /// and must not persist across buffer switches.
    pub(crate) fn clear_multi_cursor_on_detach(&mut self) {
        use vim_core::execution::MultiCursorContext;
        use vim_core::state::MultiCursorCommand;

        if self.engine().state().multi_cursor().selections().len() <= 1 {
            return;
        }
        // ClearSecondary doesn't use the context fields, but the API requires one.
        let ctx = MultiCursorContext {
            text: "",
            search_pattern: None,
            line_count: 0,
        };
        if let Err(e) = self
            .engine_mut()
            .execute_multi_cursor(&MultiCursorCommand::ClearSecondary, &ctx)
        {
            log::warn!("clear_multi_cursor_on_detach: {}", e);
        }
    }

    /// Discard any unconsumed yank highlight to prevent cross-editor flash.
    pub(crate) fn clear_highlight_yank(&mut self) {
        if let ControllerPhase::Attached { ref mut session } = self.phase {
            session.host_mut().state_mut().take_highlight_yank();
        }
    }

    /// Save all per-buffer engine state for the current editor.
    ///
    /// Computes the cursor byte offset, calls `engine.on_buffer_leave()` to
    /// extract all per-buffer state (marks, changelist, last_visual, sticky_column,
    /// buffer_overrides, buffer_mappings, exchange), and stores the result in
    /// `BufferState` for later restoration.
    pub(crate) fn save_buffer_engine_state(
        &mut self,
        editor_id: InstanceId,
        editor: &Gd<CodeEdit>,
    ) {
        let line = editor.get_caret_line();
        let col = editor.get_caret_column();
        let text = crate::bridge::code_edit_ext::read_text(editor).to_string();
        let line_index = crate::bridge::codec::LineIndex::new(&text);
        let offset = line_index.line_col_to_byte(&text, line, col);
        self.leave_buffer(editor_id, offset);
    }

    /// [`save_buffer_engine_state`](Self::save_buffer_engine_state) at a
    /// known cursor offset. The window's `number` and `relativenumber` go
    /// with the buffer; its other options stay for the next one.
    pub(crate) fn leave_buffer(&mut self, editor_id: InstanceId, cursor_offset: usize) {
        let engine = self.engine_mut();
        let engine_state = engine.on_buffer_leave(cursor_offset);
        let mut window = engine.take_window_overrides();
        let mut line_numbers = vim_core::primitives::OptionOverrides::default();
        for id in LINE_NUMBER_OPTIONS {
            if let Some(value) = window.remove(id) {
                line_numbers.set(id, value);
            }
        }
        engine.set_window_overrides(window);
        let buffer = self.shell_state_mut().buffer(editor_id);
        buffer.set_engine_state(engine_state);
        buffer.set_line_numbers(line_numbers);
    }

    /// Exit non-Normal mode by sending synthetic Escapes through the session
    /// pipeline until Normal mode is reached. This ensures macro recording
    /// captures the exit, visual marks (`<`/`>`), `LastVisualInfo`, insert-stop
    /// marks (`^`), and `EndUndo` effects are all produced -- identical to the
    /// user pressing Esc.
    ///
    /// Handles mode nesting (e.g., visual -> command-line -> visual -> normal)
    /// by looping. Safety limit of 5 prevents infinite loops if a bug causes
    /// Esc to not change mode.
    ///
    /// Returns `true` if the engine was in a non-Normal mode and Esc(s) were processed.
    pub(crate) fn exit_mode_via_pipeline(&mut self, _editor: &mut Gd<CodeEdit>) -> bool {
        if left_to_normal(self.engine()) {
            return false;
        }
        const MAX_ESC: usize = 5;

        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return true;
        };
        let mut entry = sync::begin_entry(session, sync::Reason::Escape);

        import_carets(&mut entry);
        for i in 0..MAX_ESC {
            if left_to_normal(entry.engine()) {
                break;
            }
            log::debug!(
                "exit_mode_via_pipeline: pass {}, mode={}",
                i + 1,
                entry.engine().mode()
            );
            report_primary(&mut entry);
            let _ = entry.process_key(KeyEvent::escape());
        }
        if !left_to_normal(entry.engine()) {
            log::error!(
                "exit_mode_via_pipeline: still in {} after {} Escapes",
                entry.engine().mode(),
                MAX_ESC
            );
        }

        // Sync multi-cursor positions and ensure undo balance after
        // pipeline-driven mode exit. Without this, multi-cursor Godot
        // carets can be stale and orphaned undo groups can leak.
        process::finish_engine_pass(&mut entry, None, false);
        process::finish_undo_entry(&mut entry);

        true
    }

    /// Clear Godot-side visual artifacts after the engine has already exited
    /// visual mode via the pipeline. Defense-in-depth: ensures no stale
    /// selection highlights remain even if the pipeline exit was a no-op.
    pub(crate) fn cleanup_visual_artifacts(
        &mut self,
        editor_id: InstanceId,
        editor: &mut Gd<CodeEdit>,
    ) {
        if let Some(state) = self.host_state_mut() {
            state.buffer(editor_id).clear_visual_selection();
        }
        editor.remove_secondary_carets();
        editor.deselect();
    }

    #[must_use]
    pub(crate) fn has_pending_mapping(&self) -> bool {
        self.engine().has_pending_mapping()
    }

    #[must_use]
    pub(crate) fn timeoutlen(&self) -> u32 {
        self.engine().timeoutlen()
    }

    /// Used by `on_mapping_timeout_impl` to detect whether timeout
    /// resolution produced any effects this cycle.
    #[must_use]
    pub(crate) fn operations_this_cycle(&self) -> u32 {
        self.ctx.transient.operations_this_cycle
    }

    // ── Config file sourcing ─────────────────────────────────────────

    /// Load a config from a clean slate: what a config can define is reset,
    /// the seeded defaults are loaded, then `text`, if there is one. So a
    /// line removed from the file leaves nothing behind.
    pub(crate) fn reload_config(
        &mut self,
        text: Option<ConfigText<'_>>,
        policy: &mut LoadPolicy<'_>,
    ) -> LoadReport {
        self.engine_mut().reset_config_state();
        self.seed_line_numbers();
        // Before the user's config, so a later mapping of the same key wins.
        let seeds = ConfigText::new(crate::config::policy::DEFAULTS_NAME, SEEDED_DEFAULTS)
            .with_trust(Tier::Builtin.tag());
        let mut report = self.load_config(seeds, policy);
        if let Some(text) = text {
            report.add(self.load_config(text, policy));
        }
        self.capture_line_number_default();
        report
    }

    /// Make `keys` the panel layer's script editor keys, replacing the last
    /// set. Returns the ones that act now (see [`EditorKeyMappings`]).
    pub(crate) fn install_editor_keys(
        &mut self,
        keys: &[crate::actions::bind::EditorKey],
    ) -> Vec<crate::actions::bind::EditorKey> {
        let mut mappings = std::mem::take(&mut self.ctx.editor_keys);
        let installed = mappings.install(self.engine_mut(), keys);
        self.ctx.editor_keys = mappings;
        installed
    }

    /// Write the Line Number Mode seed into the global `number` and
    /// `relativenumber`, as `:setglobal` would, so the vimrc can change it
    /// and no editor's own values move. Options survive
    /// `reset_config_state`, so a typed `:set` would otherwise become the
    /// next default.
    fn seed_line_numbers(&mut self) {
        let Some((number, relativenumber)) = self
            .ctx
            .last_applied
            .as_ref()
            .map(crate::settings::SettingsSnapshot::line_number_seed)
        else {
            return;
        };
        use vim_core::primitives::OptionValue;
        let engine = self.engine_mut();
        for (id, value) in LINE_NUMBER_OPTIONS
            .into_iter()
            .zip([number, relativenumber])
        {
            engine
                .options_mut()
                .set_option(id, &OptionValue::Bool(value));
        }
        engine.invalidate_option_cache();
    }

    /// Load a config on top of the current state, as Vim's `:source` does:
    /// nothing is cleared first. The policy's judge of the lines Sandbox
    /// mappings make replaces the one installed.
    ///
    /// The engine currently produces only `ShowMessage`, `ShowError`, and
    /// `ClearHighlights` from config sourcing. The catch-all arm trips a
    /// debug assertion if a new effect type appears.
    pub(crate) fn load_config(
        &mut self,
        text: ConfigText<'_>,
        policy: &mut LoadPolicy<'_>,
    ) -> LoadReport {
        self.engine_mut()
            .set_command_line_judge(Some(Box::new(policy.command_line_judge())));
        let mut response = self.engine_mut().source_script(text, policy).response;
        for command in policy.take_filetype() {
            self.ctx.filetype.apply(command);
        }
        let mut report = LoadReport::default();
        // When detached (no session), config effects cannot be routed to
        // shell state. This happens during initial enter_tree before any
        // editor is attached.
        for effect in response.take_effects() {
            match effect {
                vim_core::effects::Effect::ShowInfo { info } => {
                    let msg = format!("{}", info);
                    if let Some(state) = self.host_state_mut() {
                        crate::effects::messages::handle_show_message(state.globals_mut(), &msg);
                    }
                }
                vim_core::effects::Effect::ShowError { error, source } => {
                    report.error(&error, source.as_ref());
                    if let Some(state) = self.host_state_mut() {
                        crate::effects::messages::handle_show_error(state.globals_mut(), &error);
                    }
                }
                vim_core::effects::Effect::ClearHighlights => {
                    if let Some(state) = self.host_state_mut() {
                        crate::effects::search::handle_clear_highlights(state.globals_mut());
                    }
                }
                // `config::indent_lines` names each owned option with its
                // file and line, once per content.
                vim_core::effects::Effect::ShowWarning { text }
                    if text.starts_with(indent::OWNED_WARNING_PREFIX) =>
                {
                    log::debug!("load_config: {text}");
                }
                vim_core::effects::Effect::ShowWarning { text } => {
                    if let Some(state) = self.host_state_mut() {
                        crate::effects::messages::handle_show_message(state.globals_mut(), &text);
                    }
                }
                other => {
                    debug_assert!(
                        false,
                        "load_config: unexpected effect from config sourcing: {:?}. \
                         Add handling or add to the known-skip list.",
                        other.kind()
                    );
                    log::warn!(
                        "load_config: unhandled effect {:?} from config sourcing (skipped)",
                        other.kind()
                    );
                }
            }
        }
        report
    }

    /// Put `message` in the status bar. While detached it waits in the
    /// shell state, which the first attach takes over.
    pub(crate) fn show_status(&mut self, message: crate::types::StatusMessage) {
        use crate::types::StatusMessage;
        let globals = self.shell_state_mut().globals_mut();
        match message {
            StatusMessage::None => {}
            StatusMessage::Info(text) => globals.set_message(text),
            StatusMessage::Error(text) => globals.set_error(text),
        }
    }

    // ── File requests ────────────────────────────────────────────────

    /// The `:w`, `:q` and `:wq` requests answered `Deferred` since the last
    /// take, for the plugin's file-op queue, oldest first.
    pub(crate) fn take_file_requests(&mut self) -> Vec<crate::host::file::FileRequest> {
        let mut requests = std::mem::take(&mut self.ctx.file_requests);
        if let ControllerPhase::Attached { ref mut session } = self.phase {
            requests.extend(session.host_mut().take_file_requests());
        }
        requests
    }

    /// Answer a deferred file request through an entry, once. Returns
    /// whether the engine still waited for it. Detached, the request is
    /// dropped silently and the result goes to the status bar.
    pub(crate) fn complete_file_request(
        &mut self,
        result: &vim_core::execution::HostResult,
        editor: &mut Gd<CodeEdit>,
    ) -> bool {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return self.drop_file_request(result);
        };
        let mut entry = sync::begin_entry(session, sync::Reason::Request);
        let ran = sync::complete_once(&mut entry, result);
        let answered = ran.is_some();
        if let Some(message) = sync::success_message(result).filter(|_| answered) {
            entry
                .host_mut()
                .state_mut()
                .globals_mut()
                .set_message(message.clone());
        }
        process::finish_request_pass(&mut entry, &mut self.ctx, editor, ran);
        answered
    }

    /// Cancel a deferred file request as Vim drops the rest of a failed
    /// command line: silently, with vim-core's fallback for its kind.
    /// Detached, it is only forgotten.
    pub(crate) fn cancel_file_request(
        &mut self,
        id: vim_core::execution::HostRequestId,
        editor: &mut Gd<CodeEdit>,
    ) {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            self.remove_file_request(id);
            return;
        };
        let mut entry = sync::begin_entry(session, sync::Reason::Request);
        import_carets(&mut entry);
        let ran = entry.cancel_request(id);
        process::finish_request_pass(&mut entry, &mut self.ctx, editor, ran);
    }

    /// Drop a deferred file request without an engine pass, showing its
    /// result in the status bar. Returns whether the engine waited for it.
    pub(crate) fn drop_file_request(&mut self, result: &vim_core::execution::HostResult) -> bool {
        use vim_core::execution::HostResult;
        let waited = self.remove_file_request(result.id());
        if waited {
            match result {
                HostResult::Failure { error, .. } => {
                    self.show_status(crate::types::StatusMessage::Error(error.clone()));
                }
                HostResult::Success {
                    message: Some(m), ..
                } => self.show_status(crate::types::StatusMessage::Info(m.clone())),
                _ => {}
            }
        }
        waited
    }

    /// Forget a deferred file request, as Vim drops the rest of a cancelled
    /// command: silently. Returns whether the engine waited for it. See
    /// [`sync::forget_file_request`] for the keys typed behind it.
    pub(crate) fn remove_file_request(&mut self, id: vim_core::execution::HostRequestId) -> bool {
        sync::forget_file_request(self.engine_mut(), id)
    }

    // ── Pending UI actions ───────────────────────────────────────────

    pub(crate) fn take_pending_ui_actions(&mut self) -> Vec<PendingUiAction> {
        std::mem::take(&mut self.ctx.transient.pending_ui_actions)
    }

    /// Panic recovery composed from the canonical Tier 1 cleanup.
    ///
    /// Delegates to [`force_cleanup_without_editor`](Self::force_cleanup_without_editor)
    /// for engine + shell reset. If an undo group was pending (partial text
    /// mutation), restores the editor text from the pending snapshot.
    /// Restores the editor to a clean visual state.
    pub(crate) fn recover_from_panic(&mut self, editor: &mut Gd<CodeEdit>) {
        // Capture pending text BEFORE force_cleanup discards it.
        let pending_text = if let ControllerPhase::Attached { ref mut session } = self.phase {
            let editor_id = session.host().editor_id();
            let buffer = session.host_mut().state_mut().buffer(editor_id);
            // The engine may have committed a node whose text never
            // reached Godot.
            buffer.mark_undo_unsure();
            buffer.undo_store_mut().take_pending_text()
        } else {
            None
        };

        self.force_cleanup_without_editor();

        // Restore pre-mutation text if we had a pending group.
        if let Some(restore_text) = pending_text {
            log::warn!(
                "recover_from_panic: restoring editor text from pending undo group snapshot"
            );
            editor.set_text(&godot::prelude::GString::from(&restore_text));
        }

        editor.deselect();
        editor.remove_secondary_carets();
        let editor_id = editor.instance_id();
        if let ControllerPhase::Attached { ref mut session } = self.phase {
            session
                .host_mut()
                .state_mut()
                .buffer(editor_id)
                .clear_visual_selection();
            session
                .host_mut()
                .state_mut()
                .globals_mut()
                .set_error("Recovered from internal error \u{2014} state reset to Normal mode");
        }
    }

    /// The attached editor's theme or editor settings changed.
    pub(crate) fn invalidate_view_metrics(&mut self) {
        if let ControllerPhase::Attached { session } = &mut self.phase {
            session.host_mut().invalidate_view_metrics();
        }
    }

    // ── External text change reconciliation ─────────────────────────────

    /// Reconcile a `text_set` signal: `CodeEdit.set_text()` replaced the
    /// buffer wholesale (file reload, VCS revert).
    ///
    /// While Godot keeps its history, the reload is pulled as one undoable
    /// edit. Once Godot has cleared its history:
    /// - The caret is reset to (0,0) by Godot (`TextEdit::set_text`).
    /// - We fence (reset) the engine undo tree and clear the UndoStore,
    ///   since old undo entries reference pre-reload text.
    /// - Positions (marks, jumplist) are remapped through the diff so they
    ///   survive across the reload when possible.
    ///
    /// Returns `true` if a change was detected and reconciled.
    /// No-ops when detached (no session).
    pub(crate) fn reconcile_text_set(&mut self, editor: &Gd<CodeEdit>) -> bool {
        let session = match &mut self.phase {
            ControllerPhase::Attached { session } => session,
            ControllerPhase::Detached { .. } => return false,
        };

        // With Godot's history kept, `set_text` is one undoable operation:
        // the reload is an external edit like any other.
        if editor.has_undo() || editor.has_redo() {
            return sync::pull_text_set(session).edit.is_some();
        }

        let new_text = crate::bridge::code_edit_ext::read_text(editor).to_string();
        let old_text = session.host().text();

        if old_text == new_text {
            sync::note_reload_without_history(session, false);
            return false;
        }

        // ① Save the old cursor byte offset BEFORE any engine mutation.
        //    The host's cached cursor_offset was set during the last
        //    refresh_from_editor() call — still the pre-set_text() value
        //    since no process_key() has run in this cycle. Godot has already
        //    reset the live caret to (0,0) which would be useless for diff
        //    quality.
        let old_cursor_offset = session.host().cursor_offset();

        // Clone old text before mutably borrowing the session.
        let old_text_owned = old_text.to_owned();

        // ② Force Normal mode if not already.
        if !session.engine().mode().is_normal() {
            session.engine_mut().emergency_reset();
        }

        // ③ Remap marks, jumplist, changelist through the diff.
        //    Use the old cursor offset for better diff quality (Godot's 0,0
        //    would clamp the common-prefix to zero, defeating suffix detection).
        reconcile::reconcile_external_text_change(
            session.engine_mut(),
            &old_text_owned,
            &new_text,
            old_cursor_offset,
            vim_core::execution::ExternalEditKind::HostNotified,
        );

        // ④ Clear changelist — entries reference pre-reload positions.
        session.engine_mut().changelist_mut().clear();

        // ⑤ Fence the engine undo tree — all existing nodes reference
        //    pre-reload text and would produce garbage if replayed.
        session.engine_mut().undo_tree_mut().fence();

        // ⑥ Discard any force-committed or external-edit undo nodes that
        //    reconcile created (they were just fenced away).
        let _ = session.engine_mut().take_last_force_committed_node();
        let _ = session.engine_mut().take_last_external_edit_node();

        // ⑦ Clear UndoStore for this buffer.
        {
            let editor_id = session.host().editor().instance_id();
            session
                .host_mut()
                .state_mut()
                .buffer(editor_id)
                .undo_store_mut()
                .clear();
            undo_route::forget(session.host_mut());
        }

        // ⑧ Update shadow document directly to new text.
        session.engine_mut().set_shadow_text(&new_text);
        sync::note_reload_without_history(session, true);

        // ⑨ Refresh the host text cache so it reflects the new text.
        session.host_mut().invalidate_cache();

        // ⑩ Restore cursor: clamp old line/col to new text bounds.
        {
            let old_index = crate::bridge::codec::LineIndex::new(&old_text_owned);
            let old_lc = old_index.byte_to_line_col(&old_text_owned, old_cursor_offset);
            let new_index = crate::bridge::codec::LineIndex::new(&new_text);

            let max_line = new_index.line_count().saturating_sub(1);
            let clamped_line = (old_lc.line as usize).min(max_line);
            let clamped_line_i32 = crate::bridge::codec::usize_to_i32(clamped_line);

            // Clamp column to the length of the new line.
            let new_line_len = {
                let line_byte_start = new_index.line_col_to_byte(&new_text, clamped_line_i32, 0);
                // Find end of line (next newline or end of text).
                let rest = &new_text[line_byte_start..];
                let line_byte_len = rest.find('\n').unwrap_or(rest.len());
                // Count chars in the line for the column bound.
                new_text[line_byte_start..line_byte_start + line_byte_len]
                    .chars()
                    .count()
            };
            let clamped_col = (old_lc.col as usize).min(new_line_len.saturating_sub(1));
            let clamped_col_i32 = crate::bridge::codec::usize_to_i32(clamped_col);

            editor.clone().set_caret_line(clamped_line_i32);
            editor.clone().set_caret_column(clamped_col_i32);
        }

        // ⑪ Clear multi-cursor — positions are invalidated by full reload.
        if session.engine().state().multi_cursor().is_active() {
            use vim_core::execution::MultiCursorContext;
            use vim_core::state::MultiCursorCommand;

            let ctx = MultiCursorContext {
                text: &new_text,
                search_pattern: None,
                line_count: 0,
            };
            let _ = session
                .engine_mut()
                .execute_multi_cursor(&MultiCursorCommand::ClearSecondary, &ctx);
            editor.clone().remove_secondary_carets();
        }

        true
    }

    /// Catch up with an edit Godot reported through `text_changed` (Find
    /// and Replace, refactoring, a click on a completion row). Returns
    /// `true` if there was one to record. No-ops when detached.
    pub(crate) fn pull_signal(&mut self) -> bool {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return false;
        };
        sync::pull_now(session, sync::Reason::Signal).edit.is_some()
    }

    /// Record what Godot changed in this buffer while it was not attached
    /// (Save All formatting, final newlines, Find in Files, reloads) as one
    /// undo node.
    pub(crate) fn pull_on_attach(&mut self) {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return;
        };
        sync::pull_now(session, sync::Reason::Attach);
        process::finish_undo_entry(session);
    }

    /// godot-vim tagged the buffer saved for a discard: no save point.
    pub(crate) fn note_self_tag(&mut self) {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return;
        };
        sync::note_self_tag(session.host_mut());
    }

    /// The pull after `:e!` put the disk text in (`sync::pull_reload`).
    pub(crate) fn pull_reload(&mut self) {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return;
        };
        sync::pull_reload(session);
        process::finish_undo_entry(session);
    }

    /// A key went to an IME composition; the edit it makes is pulled as
    /// Godot typing, or as a completion if the popup was open.
    pub(crate) fn note_ime_key(&mut self, popup_open: bool) {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return;
        };
        let mode = session.engine().mode();
        let insert_like = mode.is_insert() || mode.is_replace();
        sync::note_host_key(session, insert_like, popup_open, None);
        sync::note_ime(session);
    }

    /// The attached editor lost focus.
    pub(crate) fn note_focus_lost(&mut self) {
        if let ControllerPhase::Attached { ref mut session } = self.phase {
            sync::note_focus_lost(session);
        }
    }

    /// The `'scrolloff'` to keep once, after a pull took Godot's typing in
    /// Insert or Replace; `None` otherwise, and while a gesture is open.
    pub(crate) fn insert_follow_scrolloff(&mut self) -> Option<i32> {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return None;
        };
        let mode = session.engine().mode();
        let scrolloff = crate::bridge::codec::usize_to_i32(session.engine().options().scrolloff());
        let sync = session.host_mut().host_sync_mut();
        let follow = std::mem::take(&mut sync.follow);
        (follow && (mode.is_insert() || mode.is_replace()) && !sync.gesture.is_open())
            .then_some(scrolloff)
    }

    /// Godot's caret and selection are where the last entry left them, so
    /// a `caret_changed` now is godot-vim's own move.
    pub(crate) fn view_is_agreed(&mut self) -> bool {
        match self.phase {
            ControllerPhase::Attached { ref mut session } => {
                sync::view_is_agreed(session.host_mut())
            }
            _ => false,
        }
    }
}

pub(crate) use sync::sync_undo_nodes_after_external_edit;

impl VimController {
    // ── Processing entry points ────────────────────────────────────────

    /// Single entry point for keystroke processing from `gui_input` (and
    /// the `_input` early route). `plan` builds what the `editor.completion`
    /// overlay resolves this key to, from the state the entry pulled; it is
    /// the caller's because the `BindingIndex` lives on `GodotVimCore` and
    /// the controller deliberately holds no reference to it: a controller
    /// that could read the binding plane could also read a stale generation
    /// of it. `Candidate` copies the `&'static ActionSpec` out of the
    /// registry, so no borrow crosses the seam. `godot` is what Godot binds
    /// the event to.
    pub(crate) fn process_cycle(
        &mut self,
        key: KeyEvent,
        editor: &mut Gd<CodeEdit>,
        godot: route::GodotFacts,
        plan: impl FnOnce(route::Pulled) -> crate::actions::resolve::OverlayPlan,
    ) -> PipelineOutcome {
        self.follow_auto_pairs(editor);
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            log::warn!("process_cycle: not attached");
            return PipelineOutcome::Passthrough;
        };
        let started = std::time::Instant::now();
        let mut entry = sync::begin_entry(session, sync::Reason::Key);
        let begin_entry_us =
            perf::Microseconds(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
        let plan = plan(route::Pulled::read(
            &entry,
            editor.get_code_completion_selected_index(),
        ));
        let quiet = self.ctx.editor_keys.arm(entry.engine_mut(), key);
        entry
            .host_mut()
            .state_mut()
            .globals_mut()
            .set_quiet_action(quiet);
        let outcome = {
            let mut armed = DisarmOnUnwind::new(&mut entry, |entry| entry.engine_mut());
            process::process_cycle_impl(
                &mut armed,
                &mut self.ctx,
                key,
                editor,
                plan,
                godot,
                begin_entry_us,
            )
        };
        self.ctx.editor_keys.disarm(entry.engine_mut());
        entry
            .host_mut()
            .state_mut()
            .globals_mut()
            .set_quiet_action(None);
        if matches!(outcome, PipelineOutcome::Passthrough) {
            use crate::bridge::code_edit_ext::CodeEditExt;
            let mode = entry.engine().mode();
            let insert_like = mode.is_insert() || mode.is_replace();
            sync::note_host_key(
                &mut entry,
                insert_like,
                editor.completion_popup_open(),
                self.ctx.host_typed,
            );
        }
        outcome
    }

    /// The buffer is left: a mapping prefix Godot typed stays as typed,
    /// once, after the pull took its edit. A no-op without one.
    pub(crate) fn commit_host_prefix(&mut self) {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return;
        };
        if !session.engine().has_host_prefix() {
            return;
        }
        let mut entry = sync::begin_entry(session, sync::Reason::Timeout);
        entry.engine_mut().commit_host_prefix();
    }

    /// Force-resolve a pending mapping after timeout, then drain expanded keys.
    /// `leaving` when the buffer is being detached.
    pub(crate) fn resolve_mapping_timeout(&mut self, editor: &mut Gd<CodeEdit>, leaving: bool) {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            log::warn!("resolve_mapping_timeout: not attached");
            return;
        };
        let mut entry = sync::begin_entry(session, sync::Reason::Timeout);
        process::resolve_mapping_timeout_impl(&mut entry, &mut self.ctx, editor, leaving);
    }

    /// A left-button event on the attached editor, before Godot handles
    /// it. Returns `true` when it changed the engine (a press in Visual
    /// clicks out of it).
    pub(crate) fn pointer_event(
        &mut self,
        event: view::PointerEvent,
        mode: sync::SelectionMode,
    ) -> bool {
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return false;
        };
        let in_visual = session.engine().mode().is_visual_or_select();
        let gesture = &mut session.host_mut().host_sync_mut().gesture;
        if !view::record_pointer(gesture, event, mode, in_visual) {
            return false;
        }
        let mut entry = sync::begin_entry(session, sync::Reason::Caret);
        let changed = view::click_out(&mut entry);
        process::finish_engine_pass(&mut entry, None, false);
        process::finish_undo_entry(&mut entry);
        changed
    }

    /// The view after a caret change godot-vim did not make, or after a
    /// release. Returns `true` when the engine or the editor changed: an
    /// Alt+click changes only the number of cursors.
    pub(crate) fn caret_step(&mut self, route: view::Route) -> bool {
        let before = self.cursor_count();
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return false;
        };
        let mut entry = sync::begin_entry(session, sync::Reason::Caret);
        let changed = view::caret_step(&mut entry, route);
        import_carets(&mut entry);
        if changed {
            process::finish_engine_pass(&mut entry, None, false);
        }
        process::finish_undo_entry(&mut entry);
        drop(entry);
        changed || self.cursor_count() != before
    }

    /// Take over the carets Godot added or removed without moving the main
    /// one. Returns `true` when the engine has another number of cursors.
    pub(crate) fn caret_count_step(&mut self) -> bool {
        let before = self.cursor_count();
        let ControllerPhase::Attached { ref mut session } = self.phase else {
            return false;
        };
        if !caret_count_differs(session) {
            return false;
        }
        let mut entry = sync::begin_entry(session, sync::Reason::Caret);
        import_carets(&mut entry);
        process::finish_undo_entry(&mut entry);
        drop(entry);
        self.cursor_count() != before
    }

    /// The left button was already down when the editor was attached: the
    /// press that focused it opened a gesture nobody saw.
    pub(crate) fn seed_pointer(&mut self, left_down: bool) {
        if let ControllerPhase::Attached { ref mut session } = self.phase {
            session.host_mut().host_sync_mut().gesture = if left_down {
                crate::state::sync::PointerGesture::pressed()
            } else {
                crate::state::sync::PointerGesture::default()
            };
        }
    }

    /// The editor lost focus: no gesture survives it.
    pub(crate) fn reset_pointer(&mut self) {
        self.seed_pointer(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{ProjectVimrc, SettingsSnapshot};

    /// Reload `text` as the user's own vimrc.
    fn reload(c: &mut VimController, text: &str) -> LoadReport {
        let config = ConfigText::new("user://.godot-vimrc", text).with_trust(Tier::Trusted.tag());
        c.reload_config(Some(config), &mut LoadPolicy::new(ProjectVimrc::Sandbox))
    }

    /// Source `text` as a trusted file on top.
    fn source(c: &mut VimController, text: &str) -> LoadReport {
        let config = ConfigText::new("user://extra.vim", text).with_trust(Tier::Trusted.tag());
        c.load_config(config, &mut LoadPolicy::new(ProjectVimrc::Sandbox))
    }

    /// Exhaustive field inventory for [`VimController`], [`ControllerPhase`],
    /// and [`ControllerContext`].
    ///
    /// Adding a new field causes a compile error until it is categorized here.
    /// This is the compile-time guarantee that cleanup paths stay complete.
    ///
    /// Categories:
    ///   engine     — cleaned by `emergency_reset()` inside `force_cleanup_without_editor`
    ///   shell      — cleaned selectively by `force_cleanup_without_editor`
    ///   transient  — in `TransientShellState`, cleaned by `transient.reset()`
    ///   config     — set via `apply_settings()`, never reset on cleanup
    ///   push record: what was last pushed into the engine's options,
    ///                forgotten by `forget_applied_settings()` on the enable
    ///                edge and when a panic left a placeholder engine
    ///   swap guard:  set only inside `attach_session()`/`detach_session()`,
    ///                read and cleared by `take_replaced_engine()` in panic
    ///                recovery
    ///   persistent — survives all cleanups
    #[test]
    fn cleanup_field_inventory() {
        #[allow(unused, unreachable_code)]
        fn check(c: VimController) {
            let VimController {
                phase, // engine+host lifecycle (see phase inventory below)
                ctx,   // config + transient (see ctx inventory below)
            } = c;

            match phase {
                ControllerPhase::Attached { session: _ } => {
                    // engine+host: emergency_reset() + host cleanup
                }
                ControllerPhase::Detached {
                    engine: _, // engine: emergency_reset() when detached
                    state: _,  // persistent: transferred to/from host on attach/detach
                } => {}
            }

            let ControllerContext {
                host_typed: _,                 // per key
                transient: _,                  // transient: .reset()
                passthrough_keys: _,           // config
                security_policy: _,            // config
                perf: _,                       // persistent
                highlight_yank_duration_ms: _, // config
                code_complete_enabled: _,      // config
                last_applied: _,               // push record
                swap_in_flight: _,             // swap guard
                filetype: _,                   // config
                line_number_default: _,        // config
                file_requests: _,              // handed on by take_file_requests()
                editor_keys: _,                // config
                vim_keys_priority: _,          // config
                key_notice: _,                 // taken after each key
            } = ctx;
        }
    }

    // ── undolevels ────────────────────────────────────────────────────

    #[test]
    fn undolevels_defaults_to_the_undo_store_size() {
        let c = VimController::new();
        assert_eq!(
            c.engine().options().undolevels(),
            Some(crate::state::undo_store::DEFAULT_UNDOLEVELS)
        );
    }

    #[test]
    fn a_vimrc_undolevels_replaces_the_default() {
        let mut c = VimController::new();
        source(&mut c, "set undolevels=20000");
        assert_eq!(c.engine().options().undolevels(), Some(20_000));
    }

    // ── Settings push ─────────────────────────────────────────────────

    #[test]
    fn apply_settings_keeps_a_user_set_across_an_unrelated_refresh() {
        let mut c = VimController::new();
        let snap = SettingsSnapshot::for_tests(5, 100, 1000);
        c.apply_settings(&snap);
        let _ = crate::config::source_text(c.engine_mut(), "set tw=0");

        let mut next = snap.clone();
        next.ignorecase = true;
        c.apply_settings(&next);

        assert_eq!(c.engine().options().textwidth(), 0);
        assert!(c.engine().options().ignorecase());
    }

    fn effective_tw(c: &VimController) -> vim_core::primitives::OptionValue {
        c.engine()
            .effective_option(vim_core::primitives::OptionId::TextWidth)
    }

    /// vim-core v0.8.0 reads the resolved options, where the buffer value
    /// `:set tw=20` leaves wins over the global layer. A changed Editor
    /// Setting must reach that layer too, or the buffer keeps wrapping at 20.
    #[test]
    fn a_changed_setting_wins_over_set_in_the_current_buffer() {
        use vim_core::primitives::OptionValue;
        let mut c = VimController::new();
        let snap = SettingsSnapshot::for_tests(5, 100, 1000);
        c.apply_settings(&snap);
        let _ = crate::config::source_text(c.engine_mut(), "set tw=20");
        assert_eq!(effective_tw(&c), OptionValue::Unsigned(20));

        let mut next = snap.clone();
        next.textwidth = 0;
        c.apply_settings(&next);
        assert_eq!(effective_tw(&c), OptionValue::Unsigned(0));
    }

    #[test]
    fn a_changed_setting_wins_over_set_in_a_saved_buffer() {
        use vim_core::primitives::OptionValue;
        let mut c = VimController::new();
        let snap = SettingsSnapshot::for_tests(5, 100, 1000);
        c.apply_settings(&snap);
        let _ = crate::config::source_text(c.engine_mut(), "set tw=20");
        let id = InstanceId::from_i64(7);
        let saved = c.engine_mut().on_buffer_leave(0);
        c.shell_state_mut().buffer(id).set_engine_state(saved);

        let mut next = snap.clone();
        next.textwidth = 0;
        c.apply_settings(&next);
        let saved = c.shell_state_mut().buffer(id).take_engine_state();
        c.engine_mut().on_buffer_enter(saved.unwrap_or_default());
        assert_eq!(effective_tw(&c), OptionValue::Unsigned(0));
    }

    /// A full push is a seed, not a change: it must not drop the local
    /// value a buffer holds.
    #[test]
    fn a_full_push_keeps_a_local_value() {
        use vim_core::primitives::OptionValue;
        let mut c = VimController::new();
        let snap = SettingsSnapshot::for_tests(5, 100, 1000);
        c.apply_settings(&snap);
        let _ = crate::config::source_text(c.engine_mut(), "set tw=20");
        c.forget_applied_settings();
        c.apply_settings(&snap);
        assert_eq!(effective_tw(&c), OptionValue::Unsigned(20));
    }

    fn godot_indent(expandtab: bool, shiftwidth: usize, tabstop: usize) -> indent::Indent {
        indent::Indent {
            expandtab,
            shiftwidth,
            tabstop,
        }
    }

    fn engine_indent(c: &VimController) -> indent::Indent {
        indent::Indent::of_engine(c.engine())
    }

    #[test]
    fn a_changed_code_edit_indent_wins_over_set() {
        let mut c = VimController::new();
        c.follow_godot_indent(godot_indent(true, 4, 4));
        let _ = crate::config::source_text(c.engine_mut(), "set ts=8 sw=8");
        assert_eq!(
            c.follow_godot_indent(godot_indent(true, 4, 2)),
            indent::Followed::Godot
        );
        assert_eq!(engine_indent(&c), godot_indent(true, 4, 2));
    }

    /// `engine.set_option` drops the current buffer's own value too
    /// (vim-core `public_api.rs` `set_option`), so a local value cannot keep
    /// an indent Godot does not have.
    #[test]
    fn following_godot_clears_local_values_here_and_in_saved_buffers() {
        use vim_core::primitives::{OptionId, OptionValue};
        let set_local = |c: &mut VimController, id, value| {
            let mut overrides = c.engine_mut().take_buffer_overrides();
            overrides.set(id, value);
            c.engine_mut().set_buffer_overrides(overrides);
        };
        let mut c = VimController::new();
        c.follow_godot_indent(godot_indent(false, 4, 4));
        set_local(&mut c, OptionId::ShiftWidth, OptionValue::Unsigned(2));
        let id = InstanceId::from_i64(7);
        let saved = c.engine_mut().on_buffer_leave(0);
        c.shell_state_mut().buffer(id).set_engine_state(saved);
        c.engine_mut().on_buffer_enter(Default::default());
        set_local(&mut c, OptionId::TabStop, OptionValue::Unsigned(3));
        assert_eq!(engine_indent(&c), godot_indent(false, 4, 3));

        c.follow_godot_indent(godot_indent(false, 8, 8));
        assert_eq!(engine_indent(&c), godot_indent(false, 8, 8), "current");
        let saved = c.shell_state_mut().buffer(id).take_engine_state();
        c.engine_mut().on_buffer_enter(saved.unwrap_or_default());
        assert_eq!(engine_indent(&c), godot_indent(false, 8, 8), "saved");
    }

    // ── Filetype setup ────────────────────────────────────────────────

    use crate::ftplugin::detect::Signals;
    use vim_core::primitives::{OptionId, OptionValue};

    fn gd_signals() -> Signals {
        Signals {
            script_class: Some("GDScript".into()),
            highlighter_class: Some("GDScriptSyntaxHighlighter".into()),
            comment_delimiters: vec!["##".into(), "#".into()],
            file_path: None,
        }
    }

    fn json_signals() -> Signals {
        Signals {
            script_class: None,
            highlighter_class: Some("EditorJSONSyntaxHighlighter".into()),
            comment_delimiters: Vec::new(),
            file_path: None,
        }
    }

    fn effective_str(c: &VimController, id: OptionId) -> String {
        match c.engine().effective_option(id) {
            OptionValue::Str(s) => s.to_string(),
            other => panic!("{id:?}: {other:?}"),
        }
    }

    /// Feed `keys` to the engine over `text`, applying the edit and cursor
    /// effects the way the host would, and return the final text.
    fn type_keys(c: &mut VimController, text: &str, keys: &str) -> String {
        use vim_core::effects::Effect;
        use vim_core::execution::InputContext;
        use vim_core::keymap::KeyEvent;
        let mut text = text.to_owned();
        let mut cursor = 0;
        for ch in keys.chars() {
            let key = match ch {
                '\x1b' => KeyEvent::escape(),
                '\r' => KeyEvent::enter(),
                _ => KeyEvent::char(ch),
            };
            let doc = crate::bridge::document::GodotDocument::new(&text);
            let ctx = InputContext::new(&doc, cursor).validate_clamped();
            let mut response = c.engine_mut().process(key, ctx);
            for effect in response.take_effects() {
                match effect {
                    Effect::Insert { offset, text: t } => text.insert_str(offset.get(), &t),
                    Effect::Delete { range } => {
                        text.replace_range(range.start().get()..range.end().get(), "");
                    }
                    Effect::Replace { range, text: t } => {
                        text.replace_range(range.start().get()..range.end().get(), &t);
                    }
                    Effect::SetCursor { offset } => cursor = offset.get(),
                    _ => {}
                }
            }
        }
        text
    }

    #[test]
    fn gdscript_setup_writes_the_buffer_value_only() {
        let mut c = VimController::new();
        let global_cms = c.engine().options().commentstring().to_owned();
        c.setup_filetype(InstanceId::from_i64(1), &gd_signals());
        assert_eq!(effective_str(&c, OptionId::FormatOptions), "jcql");
        assert_eq!(effective_str(&c, OptionId::Comments), "b:##,b:#");
        assert_eq!(effective_str(&c, OptionId::CommentString), "# %s");
        assert_eq!(c.engine().options().commentstring(), global_cms);
        assert_eq!(c.engine().filetype(), Some("gdscript"));
    }

    /// The point of #77: with a width set, GDScript code is never broken,
    /// and a comment wraps with its leader.
    #[test]
    fn gdscript_code_never_wraps_and_comments_do() {
        let mut c = VimController::new();
        let mut snap = SettingsSnapshot::for_tests(5, 20, 1000);
        snap.filetype_plugin = true;
        c.apply_settings(&snap);
        c.setup_filetype(InstanceId::from_i64(1), &gd_signals());

        let code = type_keys(&mut c, "", "ivar total = alpha + beta + gamma + delta\x1b");
        assert_eq!(code, "var total = alpha + beta + gamma + delta");

        let comment = type_keys(&mut c, "", "i# one two three four five six\x1b");
        assert_eq!(comment, "# one two three four\n# five six");
    }

    #[test]
    fn json_never_wraps() {
        let mut c = VimController::new();
        c.apply_settings(&SettingsSnapshot::for_tests(5, 20, 1000));
        c.setup_filetype(InstanceId::from_i64(1), &json_signals());
        let out = type_keys(&mut c, "", "i\"key\": \"one two three four five six\"\x1b");
        assert!(!out.contains('\n'), "{out:?}");
    }

    /// The `:cursorfilter` seeds leave the command line open after a blank
    /// for the pattern.
    #[test]
    fn the_cursorfilter_seeds_end_in_a_blank() {
        use vim_core::keymap::{KeyEvent, MappingMode};
        let mut c = VimController::new();
        let report = reload(&mut c, "");
        assert!(report.lines.is_empty(), "{:?}", report.lines);
        for (key, command) in [('f', ":cursorfilter "), ('F', ":cursorfilter! ")] {
            let lhs = [
                KeyEvent::char('\\'),
                KeyEvent::char('m'),
                KeyEvent::char(key),
            ];
            let mappings = c.engine().keymap().list_mappings(MappingMode::Normal);
            let (_, entry, _) = mappings
                .iter()
                .find(|(keys, _, _)| keys[..] == lhs)
                .expect("the seed is mapped");
            let keys: Vec<KeyEvent> = command.chars().map(KeyEvent::char).collect();
            assert_eq!(entry.sequence(), &keys[..], "<leader>m{key}");
        }
    }

    /// Re-reading the active config mirrors the file, so a mapping it no
    /// longer has goes away; sourcing another file only adds, as in Vim.
    #[test]
    fn reload_mirrors_the_file_and_source_config_adds() {
        let q = vim_core::keymap::KeyEvent::char('Q');
        let mut c = VimController::new();
        reload(&mut c, "nnoremap Q x");
        source(&mut c, "set tw=40");
        assert!(c.engine().could_start_mapping(q));
        assert_eq!(c.engine().options().textwidth(), 40);
        reload(&mut c, "");
        assert!(!c.engine().could_start_mapping(q));
        assert_eq!(c.engine().options().textwidth(), 40);
    }

    /// The startup load runs before an editor is attached; its status waits
    /// for the first attach.
    #[test]
    fn a_status_shown_while_detached_is_queued() {
        use crate::types::StatusMessage;
        let mut c = VimController::new();
        assert!(!c.is_attached());
        c.show_status(StatusMessage::Error("vimrc: 1 error".into()));
        assert_eq!(
            c.shell_state_mut().globals().message_status(),
            &StatusMessage::Error("vimrc: 1 error".into())
        );
    }

    /// The old sync wrote the global commentstring from Godot's delimiters
    /// on every attach. The buffer must still get it with plugins off, and
    /// a shader's `//` must not leak into the next buffer.
    #[test]
    fn commentstring_comes_from_godot_with_plugins_off() {
        let mut c = VimController::new();
        reload(&mut c, "filetype plugin off");
        c.setup_filetype(InstanceId::from_i64(1), &gd_signals());
        assert_eq!(effective_str(&c, OptionId::FormatOptions), "tcqj");
        assert_eq!(effective_str(&c, OptionId::CommentString), "# %s");
    }

    #[test]
    fn a_shader_commentstring_stays_in_its_buffer() {
        let mut c = VimController::new();
        let shader = Signals {
            script_class: None,
            highlighter_class: Some("GDShaderSyntaxHighlighter".into()),
            comment_delimiters: vec!["//".into(), "/* */".into()],
            file_path: None,
        };
        c.engine_mut().options_mut().set_commentstring("/* %s */");
        c.engine_mut().invalidate_option_cache();
        c.setup_filetype(InstanceId::from_i64(1), &shader);
        assert_eq!(effective_str(&c, OptionId::CommentString), "// %s");
        let saved = c.engine_mut().on_buffer_leave(0);
        c.shell_state_mut()
            .buffer(InstanceId::from_i64(1))
            .set_engine_state(saved);
        c.restore_buffer_engine_state(InstanceId::from_i64(2));
        c.setup_filetype(InstanceId::from_i64(2), &Signals::default());
        assert_eq!(effective_str(&c, OptionId::CommentString), "/* %s */");
    }

    #[test]
    fn the_engine_ignores_filetype_lines() {
        let mut engine = vim_core::execution::VimEngine::new();
        let mut response =
            crate::config::source_text(&mut engine, "filetype plugin off\nfiletype on");
        let errors = response
            .take_effects()
            .into_iter()
            .filter(|e| matches!(e, vim_core::effects::Effect::ShowError { .. }))
            .count();
        assert_eq!(errors, 0);
    }

    /// Switching buffers saves and restores the buffer's options; the setup
    /// does not run again, so a `:setlocal` survives.
    #[test]
    fn a_setlocal_survives_a_buffer_switch() {
        let mut c = VimController::new();
        let a = InstanceId::from_i64(1);
        let b = InstanceId::from_i64(2);
        c.setup_filetype(a, &gd_signals());
        let _ = type_keys(&mut c, "", ":setlocal fo+=t\r");
        assert_eq!(effective_str(&c, OptionId::FormatOptions), "jcqlt");

        let saved = c.engine_mut().on_buffer_leave(0);
        c.shell_state_mut().buffer(a).set_engine_state(saved);
        c.restore_buffer_engine_state(b);
        c.setup_filetype(b, &json_signals());
        assert_eq!(effective_str(&c, OptionId::FormatOptions), "cqj");

        let saved = c.engine_mut().on_buffer_leave(0);
        c.shell_state_mut().buffer(b).set_engine_state(saved);
        c.restore_buffer_engine_state(a);
        c.setup_filetype(a, &gd_signals());
        assert_eq!(effective_str(&c, OptionId::FormatOptions), "jcqlt");
        assert_eq!(c.engine().filetype(), Some("gdscript"));
    }

    #[test]
    fn the_setting_turns_plugins_off_at_the_next_setup() {
        let mut c = VimController::new();
        let snap = SettingsSnapshot::for_tests(5, 0, 1000);
        c.apply_settings(&snap);
        let id = InstanceId::from_i64(1);
        c.setup_filetype(id, &gd_signals());
        assert_eq!(effective_str(&c, OptionId::FormatOptions), "jcql");

        let mut off = snap.clone();
        off.filetype_plugin = false;
        c.apply_settings(&off);
        c.setup_filetype(id, &gd_signals());
        assert_eq!(effective_str(&c, OptionId::FormatOptions), "tcqj");
        assert_eq!(effective_str(&c, OptionId::CommentString), "# %s");
    }

    /// Last change wins between the vimrc and the Editor Setting.
    #[test]
    fn vimrc_and_setting_last_change_wins() {
        let mut c = VimController::new();
        let snap = SettingsSnapshot::for_tests(5, 0, 1000);
        c.apply_settings(&snap);
        reload(&mut c, "filetype plugin off");
        assert!(!c.ctx.filetype.plugins_run());

        let mut unrelated = snap.clone();
        unrelated.ignorecase = true;
        c.apply_settings(&unrelated);
        assert!(
            !c.ctx.filetype.plugins_run(),
            "unrelated event kept the vimrc"
        );

        let mut off = unrelated.clone();
        off.filetype_plugin = false;
        c.apply_settings(&off);
        let mut on = off.clone();
        on.filetype_plugin = true;
        c.apply_settings(&on);
        assert!(c.ctx.filetype.plugins_run(), "changing the setting wins");
    }

    /// The setting is `filetype plugin on`, which turns detection on too:
    /// after a vimrc `filetype off`, turning the setting on must run the
    /// plugins again.
    #[test]
    fn turning_the_setting_on_after_filetype_off_runs_the_plugins() {
        let mut c = VimController::new();
        let snap = SettingsSnapshot::for_tests(5, 20, 1000);
        c.apply_settings(&snap);
        reload(&mut c, "filetype off");
        assert!(!c.ctx.filetype.plugins_run());

        let mut off = snap.clone();
        off.filetype_plugin = false;
        c.apply_settings(&off);
        c.apply_settings(&snap);
        assert!(c.ctx.filetype.plugins_run());
        c.setup_filetype(InstanceId::from_i64(1), &gd_signals());
        assert_eq!(effective_str(&c, OptionId::FormatOptions), "jcql");
        let code = type_keys(&mut c, "", "ivar total = alpha + beta + gamma + delta\x1b");
        assert_eq!(code, "var total = alpha + beta + gamma + delta");
    }

    /// `:filetype` takes a trailing `"` comment and a `|`, and a leading
    /// colon, as in Vim. It is `EX_TRLBAR` (Vim's `ex_cmds.h`), so the
    /// command after its `|` runs.
    #[test]
    fn vimrc_filetype_lines_take_comments_bars_and_a_colon() {
        for (line, after_bar) in [
            ("filetype plugin off \" no plugins", false),
            ("filetype plugin off | set tw=10", true),
            (":filetype plugin off", false),
            ("  :filetype plugin off", false),
        ] {
            let mut c = VimController::new();
            let tw = c.engine().options().textwidth();
            reload(&mut c, line);
            assert!(!c.ctx.filetype.plugins_run(), "{line}");
            let expected = if after_bar { 10 } else { tw };
            assert_eq!(c.engine().options().textwidth(), expected, "{line}");
        }
    }

    /// The point of #77 for C#: code and strings never wrap, comments do.
    #[test]
    fn csharp_code_and_strings_never_wrap() {
        let mut c = VimController::new();
        c.apply_settings(&SettingsSnapshot::for_tests(5, 20, 1000));
        let cs = Signals {
            script_class: Some("CSharpScript".into()),
            highlighter_class: None,
            comment_delimiters: vec!["//".into(), "/* */".into()],
            file_path: None,
        };
        c.setup_filetype(InstanceId::from_i64(1), &cs);
        assert_eq!(c.engine().filetype(), Some("cs"));

        let s = type_keys(&mut c, "", "i\tGD.Print(\"one two three four\");\x1b");
        assert!(!s.contains('\n'), "{s:?}");
        let code = type_keys(&mut c, "", "ivar v = a + b + c + d + e + f + g;\x1b");
        assert_eq!(code, "var v = a + b + c + d + e + f + g;");
        let comment = type_keys(&mut c, "", "i// one two three four five six\x1b");
        assert_eq!(comment, "// one two three\n// four five six");
    }

    /// A `.cfg` value never wraps: a break inside a quoted value would turn
    /// it into a multi-line string.
    #[test]
    fn cfg_values_never_wrap() {
        let mut c = VimController::new();
        c.apply_settings(&SettingsSnapshot::for_tests(5, 20, 1000));
        let cfg = Signals {
            script_class: None,
            highlighter_class: Some("EditorConfigFileSyntaxHighlighter".into()),
            comment_delimiters: Vec::new(),
            file_path: None,
        };
        c.setup_filetype(InstanceId::from_i64(1), &cfg);
        assert_eq!(c.engine().filetype(), Some("cfg"));
        let out = type_keys(&mut c, "", "idescription=\"A small game\"\x1b");
        assert_eq!(out, "description=\"A small game\"");
    }

    /// A text tab Godot shows with its plain-text highlighter, as it does
    /// for every text extension it has no highlighter for.
    fn plain_text_signals(path: Option<&str>) -> Signals {
        Signals {
            script_class: None,
            highlighter_class: Some("EditorPlainTextSyntaxHighlighter".into()),
            comment_delimiters: Vec::new(),
            file_path: path.map(str::to_owned),
        }
    }

    /// Godot opens `.yml` and `.yaml` with the plain-text highlighter. A
    /// break inside a value corrupts the YAML, and Vim's yaml.vim drops `t`.
    #[test]
    fn yaml_values_never_wrap_and_comments_do() {
        for path in ["res://data/config.yml", "res://CI.YAML"] {
            let mut c = VimController::new();
            c.apply_settings(&SettingsSnapshot::for_tests(5, 20, 1000));
            c.setup_filetype(InstanceId::from_i64(1), &plain_text_signals(Some(path)));
            assert_eq!(c.engine().filetype(), Some("yaml"), "{path}");
            let value = type_keys(&mut c, "", "ititle: \"A small game here\"\x1b");
            assert_eq!(value, "title: \"A small game here\"", "{path}");
            let comment = type_keys(&mut c, "", "i# one two three four five six\x1b");
            assert_eq!(comment, "# one two three four\n# five six", "{path}");
        }
    }

    /// Godot opens `.xml` with the plain-text highlighter; xml.vim drops `t`.
    #[test]
    fn xml_never_wraps() {
        let mut c = VimController::new();
        c.apply_settings(&SettingsSnapshot::for_tests(5, 20, 1000));
        c.setup_filetype(
            InstanceId::from_i64(1),
            &plain_text_signals(Some("res://export/feed.xml")),
        );
        assert_eq!(c.engine().filetype(), Some("xml"));
        let out = type_keys(&mut c, "", "i<name>one two three four five</name>\x1b");
        assert_eq!(out, "<name>one two three four five</name>");
    }

    /// Only a `.txt` file is `text`. Without a readable path the highlighter
    /// says nothing about the file, so no plugin runs.
    #[test]
    fn plain_text_is_text_only_for_txt_files() {
        let mut c = VimController::new();
        c.setup_filetype(
            InstanceId::from_i64(1),
            &plain_text_signals(Some("res://notes.txt")),
        );
        assert_eq!(c.engine().filetype(), Some("text"));
        for path in [None, Some("res://server.log"), Some("Unsaved file.")] {
            let mut c = VimController::new();
            c.setup_filetype(InstanceId::from_i64(1), &plain_text_signals(path));
            assert_eq!(c.engine().filetype(), None, "{path:?}");
        }
    }

    /// Detection runs on every attach, and the script list hides a file
    /// its filter does not match. A file detected from its path keeps its
    /// filetype when a later attach cannot read the path, so a YAML value
    /// does not start wrapping after the user filters the script list.
    #[test]
    fn unreadable_path_on_a_later_attach_keeps_the_filetype() {
        let mut c = VimController::new();
        c.apply_settings(&SettingsSnapshot::for_tests(5, 20, 1000));
        let id = InstanceId::from_i64(1);
        c.setup_filetype(id, &plain_text_signals(Some("res://config.yml")));
        assert_eq!(c.engine().filetype(), Some("yaml"));
        c.setup_filetype(id, &plain_text_signals(None));
        assert_eq!(c.engine().filetype(), Some("yaml"));
        assert_eq!(effective_str(&c, OptionId::FormatOptions), "jcql");
        let value = type_keys(&mut c, "", "iname: one two three four five six\x1b");
        assert_eq!(value, "name: one two three four five six");
    }

    #[test]
    fn filetype_off_detects_nothing() {
        let mut c = VimController::new();
        reload(&mut c, "filetype off");
        c.setup_filetype(InstanceId::from_i64(1), &gd_signals());
        assert_eq!(c.engine().filetype(), None);
        assert_eq!(effective_str(&c, OptionId::FormatOptions), "tcqj");
        assert_eq!(effective_str(&c, OptionId::CommentString), "# %s");
    }

    #[test]
    fn forget_applied_settings_makes_the_next_push_write_everything() {
        let mut c = VimController::new();
        let snap = SettingsSnapshot::for_tests(5, 100, 1000);
        c.apply_settings(&snap);
        // Stands in for an engine that lost the push, such as the fresh
        // placeholder a panic can leave behind.
        c.engine_mut().options_mut().set_textwidth(0);

        c.apply_settings(&snap);
        assert_eq!(
            c.engine().options().textwidth(),
            0,
            "same snapshot, no write"
        );

        c.forget_applied_settings();
        c.apply_settings(&snap);
        assert_eq!(c.engine().options().textwidth(), 100);
    }

    /// Panic recovery used to forget the push record for every panic, so
    /// the next unrelated settings event rewrote every pushed option and
    /// the indent, reverting a user's `:set`.
    #[test]
    fn recovery_with_the_engine_intact_keeps_a_user_set() {
        let mut c = VimController::new();
        let snap = SettingsSnapshot::for_tests(5, 100, 1000);
        c.apply_settings(&snap);
        let _ = crate::config::source_text(c.engine_mut(), "set tw=0");

        // What recover_controller_from_panic does with no editor attached.
        assert!(!c.take_replaced_engine());
        c.force_cleanup_without_editor();
        // An unrelated settings event afterwards.
        c.apply_settings(&snap);

        assert_eq!(c.engine().options().textwidth(), 0);
    }

    #[test]
    fn an_interrupted_swap_reports_the_replaced_engine_once() {
        let mut c = VimController::new();
        let snap = SettingsSnapshot::for_tests(5, 100, 1000);
        c.apply_settings(&snap);
        // What a panic between the swap and its end leaves behind.
        c.ctx.swap_in_flight = true;
        c.engine_mut().options_mut().set_textwidth(0);

        assert!(c.take_replaced_engine());
        c.apply_settings(&snap);
        assert_eq!(c.engine().options().textwidth(), 100, "full push");
        assert!(!c.take_replaced_engine());
    }

    #[test]
    fn a_completed_swap_does_not_report_a_replaced_engine() {
        let mut c = VimController::new();
        assert!(c.detach_session().is_none());
        assert!(!c.take_replaced_engine());
    }

    /// A config sourced between entries (`:source`, a Mapping Dialog save)
    /// is not a change Godot made, but the engine follows Godot anyway.
    #[test]
    fn following_restores_a_set_made_between_entries() {
        let mut c = VimController::new();
        c.follow_godot_indent(godot_indent(true, 4, 4));
        let _ = crate::config::source_text(c.engine_mut(), "set ts=8 sw=2 noet");

        assert_eq!(
            c.follow_godot_indent(godot_indent(true, 4, 4)),
            indent::Followed::Engine
        );
        assert_eq!(engine_indent(&c), godot_indent(true, 4, 4));
        assert_eq!(
            c.follow_godot_indent(godot_indent(true, 4, 4)),
            indent::Followed::Same
        );
    }

    #[test]
    fn following_takes_a_changed_code_edit() {
        let mut c = VimController::new();
        c.follow_godot_indent(godot_indent(true, 4, 4));
        let _ = crate::config::source_text(c.engine_mut(), "set ts=8");

        assert_eq!(
            c.follow_godot_indent(godot_indent(false, 2, 2)),
            indent::Followed::Godot
        );
        assert_eq!(engine_indent(&c), godot_indent(false, 2, 2));
    }

    #[test]
    fn following_writes_after_forget() {
        let mut c = VimController::new();
        c.follow_godot_indent(godot_indent(true, 4, 4));
        c.forget_applied_settings();
        let _ = crate::config::source_text(c.engine_mut(), "set ts=8");

        assert_eq!(
            c.follow_godot_indent(godot_indent(true, 4, 4)),
            indent::Followed::Godot
        );
        assert_eq!(c.engine().options().tabstop(), 4);
    }

    #[test]
    fn refusal_messages_name_every_option_and_godots_control() {
        let control = "Editor Settings > Text Editor > Behavior > Indent, or Edit > Indentation";
        assert_eq!(
            indent::refusal_message(&["shiftwidth"], false),
            format!("'shiftwidth' follows Godot: {control}")
        );
        assert_eq!(
            indent::refusal_message(&["expandtab", "shiftwidth", "tabstop"], true),
            format!(
                "'expandtab', 'shiftwidth' and 'tabstop' follow Godot: {control}; \
                 the text was changed before it was restored, u undoes that"
            )
        );
    }

    // ── number and relativenumber per editor ──────────────────────────

    mod line_numbers {
        use super::*;
        use crate::settings::LineNumberMode;

        fn settings(mode: LineNumberMode, show: bool) -> SettingsSnapshot {
            let mut snap = SettingsSnapshot::for_tests(5, 0, 1000);
            snap.line_number_mode = mode;
            snap.show_line_numbers = show;
            snap
        }

        /// The plugin's startup: the settings, then the vimrc.
        fn started(mode: LineNumberMode, show: bool, vimrc: &str) -> VimController {
            let mut c = VimController::new();
            c.apply_settings(&settings(mode, show));
            reload(&mut c, vimrc);
            c
        }

        fn numbers(c: &VimController) -> (bool, bool) {
            let on = |id| matches!(c.engine().effective_option(id), OptionValue::Bool(true));
            (on(OptionId::Number), on(OptionId::RelativeNumber))
        }

        fn enter(c: &mut VimController, id: i64) {
            c.restore_buffer_engine_state(InstanceId::from_i64(id));
        }

        fn leave(c: &mut VimController, id: i64) {
            c.leave_buffer(InstanceId::from_i64(id), 0);
        }

        fn switch(c: &mut VimController, from: i64, to: i64) {
            leave(c, from);
            enter(c, to);
        }

        #[test]
        fn each_line_number_mode_seeds_its_pair() {
            use LineNumberMode as M;
            let table = [
                (M::None, true, (false, false)),
                (M::Absolute, true, (true, false)),
                (M::Relative, true, (false, true)),
                (M::Hybrid, true, (true, true)),
                (M::None, false, (false, false)),
                (M::Absolute, false, (false, false)),
                (M::Relative, false, (false, false)),
                (M::Hybrid, false, (false, false)),
            ];
            for (mode, show, pair) in table {
                let mut c = started(mode, show, "");
                enter(&mut c, 1);
                assert_eq!(numbers(&c), pair, "{mode:?} show={show}");
                assert_eq!(
                    c.line_number_view(),
                    crate::types::LineNumberView {
                        mode: LineNumberMode::from_options(pair.0, pair.1),
                        explicit: false,
                    }
                );
            }
        }

        #[test]
        fn set_nonu_nornu_hides_one_editor_across_a_switch() {
            let mut c = started(LineNumberMode::Hybrid, true, "");
            enter(&mut c, 1);
            let _ = type_keys(&mut c, "", ":set nonu nornu\r");
            assert_eq!(numbers(&c), (false, false));

            switch(&mut c, 1, 2);
            assert_eq!(numbers(&c), (true, true), "a typed :set became the default");
            switch(&mut c, 2, 1);
            assert_eq!(numbers(&c), (false, false));
            switch(&mut c, 1, 2);
            assert_eq!(numbers(&c), (true, true));
        }

        #[test]
        fn a_mode_change_reseeds_every_editor() {
            let snap = settings(LineNumberMode::Hybrid, true);
            let mut c = started(LineNumberMode::Hybrid, true, "");
            enter(&mut c, 1);
            let _ = type_keys(&mut c, "", ":set nonu nornu\r");
            switch(&mut c, 1, 2);
            let _ = type_keys(&mut c, "", ":set nonu\r");

            let mut next = snap.clone();
            next.line_number_mode = LineNumberMode::Absolute;
            c.apply_settings(&next);
            assert_eq!(numbers(&c), (true, false), "the attached editor");
            switch(&mut c, 2, 1);
            assert_eq!(numbers(&c), (true, false), "a left editor");
            switch(&mut c, 1, 3);
            assert_eq!(numbers(&c), (true, false), "a new editor");

            // Show Line Numbers is a change of its own.
            let mut off = next.clone();
            off.show_line_numbers = false;
            c.apply_settings(&off);
            assert_eq!(numbers(&c), (false, false));
            switch(&mut c, 3, 1);
            assert_eq!(numbers(&c), (false, false));
        }

        #[test]
        fn a_vimrc_set_rnu_wins_until_the_setting_changes() {
            let snap = settings(LineNumberMode::Absolute, true);
            let mut c = started(LineNumberMode::Absolute, true, "set rnu");
            enter(&mut c, 1);
            assert_eq!(numbers(&c), (true, true));

            let mut unrelated = snap.clone();
            unrelated.ignorecase = true;
            c.apply_settings(&unrelated);
            assert_eq!(numbers(&c), (true, true));
            switch(&mut c, 1, 2);
            assert_eq!(numbers(&c), (true, true));

            let mut changed = unrelated.clone();
            changed.line_number_mode = LineNumberMode::None;
            c.apply_settings(&changed);
            assert_eq!(numbers(&c), (false, false));
            switch(&mut c, 2, 1);
            assert_eq!(numbers(&c), (false, false));

            // The next reload makes the vimrc the last writer again.
            reload(&mut c, "set rnu");
            switch(&mut c, 1, 3);
            assert_eq!(numbers(&c), (false, true));
        }

        #[test]
        fn scrolloff_stays_shared() {
            let mut c = started(LineNumberMode::Hybrid, true, "");
            enter(&mut c, 1);
            let _ = type_keys(&mut c, "", ":set so=3 nonu\r");
            switch(&mut c, 1, 2);
            assert_eq!(
                c.engine().effective_option(OptionId::ScrollOff),
                OptionValue::Unsigned(3)
            );
            assert_eq!(numbers(&c), (true, true));
        }

        /// The option is the live value, so `:set nu` shows the
        /// column even while Godot's Show Line Numbers is off.
        #[test]
        fn set_nu_is_explicit_while_godot_hides_numbers() {
            let mut c = started(LineNumberMode::Hybrid, false, "");
            enter(&mut c, 1);
            assert_eq!(
                c.line_number_view(),
                crate::types::LineNumberView {
                    mode: LineNumberMode::None,
                    explicit: false,
                }
            );
            let _ = type_keys(&mut c, "", ":set nu\r");
            assert_eq!(
                c.line_number_view(),
                crate::types::LineNumberView {
                    mode: LineNumberMode::Absolute,
                    explicit: true,
                }
            );
            switch(&mut c, 1, 2);
            assert!(!c.line_number_view().explicit);
        }

        /// A config source leaves an editor's own value, as Vim's `:source`
        /// leaves a window's value the file does not mention.
        #[test]
        fn a_typed_rnu_survives_a_mapping_dialog_save() {
            let mut c = started(LineNumberMode::Absolute, true, "");
            enter(&mut c, 1);
            switch(&mut c, 1, 2);
            let _ = type_keys(&mut c, "", ":set rnu\r");
            assert_eq!(numbers(&c), (true, true));

            reload(&mut c, "set ts=4\nnmap Q gq");
            assert_eq!(numbers(&c), (true, true), "the attached editor");
            switch(&mut c, 2, 3);
            assert_eq!(
                numbers(&c),
                (true, false),
                "the typed :set is not the default"
            );
            switch(&mut c, 3, 2);
            assert_eq!(numbers(&c), (true, true));
        }

        /// The seed is global only: a reload with no number lines changes
        /// no editor that has its own values, left or attached.
        #[test]
        fn a_reload_keeps_a_left_editors_values() {
            let mut c = started(LineNumberMode::Hybrid, true, "");
            enter(&mut c, 1);
            let _ = type_keys(&mut c, "", ":set nornu\r");
            switch(&mut c, 1, 2);
            reload(&mut c, "");
            switch(&mut c, 2, 1);
            assert_eq!(numbers(&c), (true, false));
        }
    }
}
