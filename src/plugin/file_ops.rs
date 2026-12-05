//! Godot's own Save and Close for `:w`, `:q` and `:wq`, run from one FIFO
//! queue.
//!
//! Each action runs from a [`FileOpRunner`] connected one-shot to
//! `SceneTree.process_frame`, which Godot emits before it flushes the message
//! queue (`scene_tree.cpp` `process`), so the action runs outside the
//! plugin's borrow and outside the flush. The runner then defers the
//! plugin's `finish_file_op`, which answers vim-core and arms the next op.
//!
//! The queue lives in a thread-local rather than a plugin field: a runner
//! must read it without binding the plugin, which a key pass may hold (a
//! progress dialog's `Main::iteration` emits a nested `process_frame`).
//! The plugin owns it all the same: it fills it, and clears it on exit,
//! disable and panic recovery.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

use godot::classes::object::ConnectFlags;
use godot::classes::{
    CodeEdit, Engine, InputEventShortcut, PopupMenu, SceneTree, Shortcut, Viewport,
};
use godot::obj::InstanceId;
use godot::prelude::*;
use vim_core::execution::{HostRequestId, HostResult};
use vim_core::VimString;

use super::GodotVimCore;
use crate::host::editor_host::{FileOp, Trigger};
use crate::host::error::HostError;
use crate::host::file::{FileRequest, FileStep};

thread_local! {
    static IN_FLIGHT: Cell<bool> = const { Cell::new(false) };
    static KEY_PASS: Cell<u32> = const { Cell::new(0) };
    static QUEUE: RefCell<FileQueue> = RefCell::new(FileQueue::default());
    static RUNNER: Cell<Option<InstanceId>> = const { Cell::new(None) };
}

/// Whether a Godot action of the queue is running now.
pub(crate) fn in_flight() -> bool {
    IN_FLIGHT.with(Cell::get)
}

/// The in-flight flag for exactly one Godot action; cleared on unwind too.
struct InFlight;

impl InFlight {
    fn set() -> Self {
        IN_FLIGHT.with(|f| f.set(true));
        Self
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        IN_FLIGHT.with(|f| f.set(false));
    }
}

/// A key pass (or another `ProcessingKeyGuard` scope) holds the plugin.
pub(super) fn enter_key_pass() {
    KEY_PASS.with(|k| k.set(k.get() + 1));
}

pub(super) fn leave_key_pass() {
    KEY_PASS.with(|k| k.set(k.get().saturating_sub(1)));
}

fn in_key_pass() -> bool {
    KEY_PASS.with(Cell::get) > 0
}

pub(crate) fn with_queue<R>(f: impl FnOnce(&mut FileQueue) -> R) -> R {
    QUEUE.with(|q| f(&mut q.borrow_mut()))
}

/// Whether an op is queued, armed, running or finishing for `editor`: the
/// E37 of a `:q` then waits for its Close to run.
pub(crate) fn pending_for(editor: InstanceId) -> bool {
    with_queue(|q| q.pending_for(editor))
}

/// The plugin handlers the in-flight flag concerns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Handler {
    Key,
    TextPoke,
    CaretPoke,
    MappingTimeout,
    /// `perform_attach`: held while an action runs, then re-queued.
    Attach,
    /// `perform_detach`: its Esc pipeline is an engine entry; held and
    /// re-queued like `Attach`.
    Detach,
    /// `resource_saved` and `scene_saved`: they only record.
    Evidence,
}

/// Whether `handler` must return at once. Checked in the handlers, never
/// in `begin_entry`: the next pull catches up. The attached editor's
/// `tree_exited` is never gated: Close frees the editor inside the action,
/// and the detach must still resolve the mapping timeout and run the Esc
/// pipeline.
pub(crate) fn gated(handler: Handler) -> bool {
    match handler {
        Handler::Key
        | Handler::TextPoke
        | Handler::CaretPoke
        | Handler::MappingTimeout
        | Handler::Attach
        | Handler::Detach => in_flight(),
        Handler::Evidence => false,
    }
}

/// A deferred attach or detach held while an action ran.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum HeldCall<T> {
    Attach(T),
    Detach,
}

/// The attach and detach calls held while an action ran, sent again by
/// `finish_file_op` in the order they came. A later call of the same kind
/// replaces the earlier one: each re-reads the live editor when it runs.
#[derive(Debug)]
pub(crate) struct HeldCalls<T>(Vec<HeldCall<T>>);

impl<T> Default for HeldCalls<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> HeldCalls<T> {
    pub(crate) fn hold(&mut self, call: HeldCall<T>) {
        self.0
            .retain(|held| std::mem::discriminant(held) != std::mem::discriminant(&call));
        self.0.push(call);
    }

    pub(crate) fn take(&mut self) -> Vec<HeldCall<T>> {
        std::mem::take(&mut self.0)
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

// ── The queue ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Op {
    pub(crate) id: u64,
    pub(crate) generation: u64,
    pub(crate) request: HostRequestId,
    pub(crate) step: FileStep,
    /// The editor attached when the request was made.
    pub(crate) editor: InstanceId,
    /// What a Close answers with: `:wq`'s written message.
    pub(crate) message: Option<VimString>,
    /// Paths of `resource_saved` and `scene_saved` during the action.
    pub(crate) evidence: Vec<String>,
}

/// How an action ended, for `finish_file_op`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Outcome {
    /// Refused before acting; the request waits for this error.
    Refused(String),
    /// A Save ran the menu call; `activated` is its return value.
    Ran { activated: bool },
    /// A Close step whose request was answered before the action:
    /// `closing` when it was answered with success.
    Answered { closing: bool, activated: bool },
}

#[derive(Debug, Default)]
enum Head {
    #[default]
    Idle,
    /// A runner is connected and waits for `process_frame`.
    Armed(Op),
    /// The runner took the op; the in-flight flag is set only during its
    /// Godot action.
    Running(Op),
    /// The action ended; `finish_file_op` is deferred.
    Finishing(Op, Outcome),
}

/// The head's state, for logs and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeadState {
    Idle,
    Armed(u64),
    Running(u64),
    Finishing(u64),
}

/// One FIFO queue: the head and the ops queued behind it. Only a request
/// that finds the head Idle arms a runner; only [`FileQueue::end`] pops the
/// head and arms the next.
#[derive(Debug, Default)]
pub(crate) struct FileQueue {
    head: Head,
    queued: VecDeque<Op>,
    generation: u64,
    next_id: u64,
}

impl FileQueue {
    /// Queue `request`. `Some` is the op to arm a runner for now.
    pub(crate) fn request(&mut self, request: FileRequest) -> Option<Op> {
        self.next_id += 1;
        let op = Op {
            id: self.next_id,
            generation: self.generation,
            request: request.request,
            step: request.step,
            editor: request.editor,
            message: None,
            evidence: Vec::new(),
        };
        if matches!(self.head, Head::Idle) {
            self.head = Head::Armed(op.clone());
            Some(op)
        } else {
            self.queued.push_back(op);
            None
        }
    }

    pub(crate) fn state(&self) -> HeadState {
        match &self.head {
            Head::Idle => HeadState::Idle,
            Head::Armed(op) => HeadState::Armed(op.id),
            Head::Running(op) => HeadState::Running(op.id),
            Head::Finishing(op, _) => HeadState::Finishing(op.id),
        }
    }

    #[cfg(test)]
    pub(crate) fn queued_len(&self) -> usize {
        self.queued.len()
    }

    fn is_current(&self, op: &Op, id: u64) -> bool {
        op.id == id && op.generation == self.generation
    }

    /// The runner of op `id` fired: Armed(id) becomes Running. Anything
    /// else (a nested `process_frame`, a stale runner) gets `None`.
    pub(crate) fn begin(&mut self, id: u64) -> Option<Op> {
        match std::mem::take(&mut self.head) {
            Head::Armed(op) if self.is_current(&op, id) => {
                self.head = Head::Running(op.clone());
                Some(op)
            }
            other => {
                self.head = other;
                None
            }
        }
    }

    /// The action of op `id` ended.
    pub(crate) fn ended(&mut self, id: u64, outcome: Outcome) -> bool {
        match std::mem::take(&mut self.head) {
            Head::Running(op) if self.is_current(&op, id) => {
                self.head = Head::Finishing(op, outcome);
                true
            }
            other => {
                self.head = other;
                false
            }
        }
    }

    /// Note a save Godot reported while the head's action runs.
    pub(crate) fn record_evidence(&mut self, path: String) -> Option<u64> {
        match &mut self.head {
            Head::Running(op) => {
                op.evidence.push(path);
                Some(op.id)
            }
            _ => None,
        }
    }

    /// The Finishing head `id`, still in place, so that requests its
    /// completion makes are queued behind it, never armed.
    fn finishing(&self, id: u64) -> Option<(Op, Outcome)> {
        match &self.head {
            Head::Finishing(op, outcome) if self.is_current(op, id) => {
                Some((op.clone(), outcome.clone()))
            }
            _ => None,
        }
    }

    /// Pop head `id` and arm what comes next: `then` (the Close of a
    /// `:wq`) before the queued ops. `Some` is the op to arm a runner for.
    pub(crate) fn end(&mut self, id: u64, then: Option<Op>) -> Option<Op> {
        match &self.head {
            Head::Running(op) | Head::Finishing(op, _) if self.is_current(op, id) => {}
            _ => return None,
        }
        let next = then.or_else(|| self.queued.pop_front());
        self.head = next.clone().map_or(Head::Idle, Head::Armed);
        next
    }

    /// A detach: the Queued ops requested in `editor` go. The head stays,
    /// whether or not its own action caused the detach.
    pub(crate) fn cancel_queued_for(&mut self, editor: InstanceId) -> Vec<Op> {
        let (gone, kept): (Vec<Op>, Vec<Op>) = std::mem::take(&mut self.queued)
            .into_iter()
            .partition(|op| op.editor == editor);
        self.queued = kept.into();
        gone
    }

    /// Exit, disable, panic recovery: everything goes, the head too, and a
    /// late runner or `finish_file_op` of the old generation does nothing.
    pub(crate) fn cancel_all(&mut self) -> Vec<Op> {
        self.generation += 1;
        let head = match std::mem::take(&mut self.head) {
            Head::Idle => None,
            Head::Armed(op) | Head::Running(op) | Head::Finishing(op, _) => Some(op),
        };
        head.into_iter()
            .chain(std::mem::take(&mut self.queued))
            .collect()
    }

    pub(crate) fn pending_for(&self, editor: InstanceId) -> bool {
        let head = match &self.head {
            Head::Idle => None,
            Head::Armed(op) | Head::Running(op) | Head::Finishing(op, _) => Some(op),
        };
        head.into_iter()
            .chain(&self.queued)
            .any(|op| op.editor == editor)
    }
}

// ── The steps ───────────────────────────────────────────────────────────

/// What a runner does when `process_frame` calls it.
#[derive(Debug, PartialEq)]
pub(crate) enum Fire {
    /// A key pass holds the plugin: connect again for the next frame.
    Rearm,
    /// Not the Armed op (a nested frame, a cancelled op): do nothing.
    Stale,
    Run(Op),
}

pub(crate) fn fire(queue: &mut FileQueue, id: u64, key_pass: bool) -> Fire {
    if key_pass {
        return match queue.state() {
            HeadState::Armed(armed) if armed == id => Fire::Rearm,
            _ => Fire::Stale,
        };
    }
    queue.begin(id).map_or(Fire::Stale, Fire::Run)
}

/// Why the File-menu route was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RouteError {
    /// No File menu of Godot's acts on this editor from here.
    NoMenu,
    /// The editor is not its owner's current tab.
    NotCurrent,
}

/// The attached editor after a Save, for the confirmation.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Saved {
    /// Godot's saved version equals its version.
    pub(crate) saved: bool,
    pub(crate) label: String,
    pub(crate) text: String,
}

impl Saved {
    /// Vim's write message, counted on the saved (formatted) text.
    fn message(&self) -> String {
        format!(
            "\"{}\" {}L, {}B written",
            self.label,
            self.text.lines().count(),
            self.text.len()
        )
    }
}

/// What the steps need of the plugin and of Godot.
pub(crate) trait Port {
    type Action;
    fn attached(&self) -> Option<InstanceId>;
    /// Find the File-menu item for `op` and check the editor is its
    /// owner's current tab.
    fn route(&mut self, op: FileOp) -> Result<Self::Action, RouteError>;
    fn is_modified(&self) -> bool;
    /// Answer through `complete_once`. Returns whether the engine waited.
    fn complete(&mut self, result: &HostResult) -> bool;
    /// The attached editor after a Save; `evidence` names the files Godot
    /// reported saved.
    fn saved(&self, evidence: &[String]) -> Option<Saved>;
    /// An error no request answers any more.
    fn report(&mut self, error: &str);
}

pub(crate) enum Prepared<A> {
    Act(A),
    Done(Outcome),
}

fn not_done(op: FileOp) -> &'static str {
    match op {
        FileOp::Close => "not closed",
        FileOp::Save => "not written",
    }
}

fn refusal(op: FileOp, error: RouteError) -> String {
    match (op, error) {
        (FileOp::Close, RouteError::NoMenu) => HostError::NotClosed.to_string(),
        (_, RouteError::NoMenu) => format!(
            "{}: no File menu of Godot's {}s this editor from here",
            not_done(op),
            op.label().to_lowercase()
        ),
        (_, RouteError::NotCurrent) => format!(
            "{}: this tab is not the current tab of its editor",
            not_done(op)
        ),
    }
}

fn failure(op: &Op, error: impl Into<VimString>) -> HostResult {
    HostResult::Failure {
        id: op.request,
        error: error.into(),
    }
}

/// The runner's step inside the plugin, before the in-flight flag: route
/// the op on the attached editor. A Close is answered here, E37 decided
/// included, because the Close frees the editor and the detach that
/// follows leaves no session to answer through.
pub(crate) fn prepare<P: Port>(port: &mut P, op: &Op) -> Prepared<P::Action> {
    let menu_op = op.step.menu_op();
    let routed = match port.attached() {
        Some(editor) if editor == op.editor => port.route(menu_op).map_err(|e| refusal(menu_op, e)),
        Some(_) => Err(format!(
            "{}: the tab changed before Godot's {} ran",
            not_done(menu_op),
            menu_op.label()
        )),
        None => Err(format!("{}: no editor is attached", not_done(menu_op))),
    };
    if menu_op != FileOp::Close {
        return match routed {
            Ok(action) => Prepared::Act(action),
            Err(error) => Prepared::Done(Outcome::Refused(error)),
        };
    }
    let (result, action) = match routed {
        Err(error) => (failure(op, error), None),
        Ok(_) if port.is_modified() => (failure(op, HostError::UnsavedChanges.to_string()), None),
        Ok(action) => (
            HostResult::Success {
                id: op.request,
                message: op.message.clone(),
            },
            Some(action),
        ),
    };
    let answered = port.complete(&result);
    match action {
        Some(action) if answered => Prepared::Act(action),
        _ => Prepared::Done(Outcome::Answered {
            closing: false,
            activated: false,
        }),
    }
}

/// Run the Godot action with the in-flight flag set. `act` returns the
/// menu call's result.
pub(crate) fn run<A>(op: &Op, action: A, act: impl FnOnce(A) -> bool) -> Outcome {
    let activated = {
        let _flag = InFlight::set();
        act(action)
    };
    match op.step.menu_op() {
        FileOp::Close => Outcome::Answered {
            closing: true,
            activated,
        },
        FileOp::Save => Outcome::Ran { activated },
    }
}

/// `finish_file_op`: confirm and answer op `id`, then pop it. Returns the
/// op to arm a runner for. A Close was answered before its action and is
/// only popped here.
pub(crate) fn finish<P: Port>(port: &mut P, id: u64) -> Option<Op> {
    let (op, outcome) = with_queue(|q| q.finishing(id))?;
    let mut then = None;
    match outcome {
        Outcome::Refused(error) => {
            port.complete(&failure(&op, error));
        }
        Outcome::Ran { activated: false } => {
            port.complete(&failure(&op, "not written: Godot's Save did not run"));
        }
        Outcome::Ran { activated: true } => match port.saved(&op.evidence) {
            Some(saved) if saved.saved => {
                let message = VimString::from(saved.message());
                if op.step == FileStep::SaveThenClose {
                    then = Some(Op {
                        step: FileStep::Close,
                        message: Some(message),
                        evidence: Vec::new(),
                        ..op.clone()
                    });
                } else {
                    port.complete(&HostResult::Success {
                        id: op.request,
                        message: Some(message),
                    });
                }
            }
            Some(_) => {
                port.complete(&failure(&op, "not written: Godot skipped the save"));
            }
            None => {
                port.complete(&failure(&op, "not written: the editor is gone"));
            }
        },
        Outcome::Answered {
            closing: true,
            activated: false,
        } => port.report("not closed: Godot's Close did not run"),
        Outcome::Answered { .. } => {}
    }
    log::debug!("file op {} finished: {:?}", op.id, op.step);
    with_queue(|q| q.end(id, then))
}

// ── Godot side ──────────────────────────────────────────────────────────

/// The found File-menu item, ready to activate outside the plugin.
pub(crate) struct Activation {
    popup: Gd<PopupMenu>,
    shortcut: Gd<Shortcut>,
    viewport: Gd<Viewport>,
    trigger: Trigger,
}

impl Activation {
    fn activate(self) -> bool {
        // `Shortcut::matches_event` takes an InputEventShortcut carrying the
        // same object, whatever keys the user bound.
        let mut event = InputEventShortcut::new_gd();
        event.set_shortcut(&self.shortcut);
        match self.trigger {
            Trigger::Menu => {
                let mut popup = self.popup;
                popup
                    .activate_item_by_event_ex(&event)
                    .for_global_only(false)
                    .done()
            }
            Trigger::Push => {
                let mut viewport = self.viewport;
                viewport.push_input_ex(&event).in_local_coords(false).done();
                // No result: the confirmation decides.
                true
            }
        }
    }
}

struct GodotPort<'a> {
    core: &'a mut GodotVimCore,
}

impl GodotPort<'_> {
    fn editor(&self) -> Option<Gd<CodeEdit>> {
        self.core
            .attached_editor
            .clone()
            .filter(|e| e.is_instance_valid())
    }
}

impl Port for GodotPort<'_> {
    type Action = Activation;

    fn attached(&self) -> Option<InstanceId> {
        self.editor().map(|e| e.instance_id())
    }

    fn route(&mut self, op: FileOp) -> Result<Activation, RouteError> {
        let editor = self.editor().ok_or(RouteError::NoMenu)?;
        let (popup, shortcut, viewport) =
            crate::host::editor_host::file_action(&editor, op).ok_or(RouteError::NoMenu)?;
        if !crate::host::editor_host::owner_current(&editor) {
            return Err(RouteError::NotCurrent);
        }
        log::debug!("file op: {} through '{}'", op.label(), shortcut.get_name());
        Ok(Activation {
            popup,
            shortcut,
            viewport,
            trigger: crate::host::editor_host::trigger(),
        })
    }

    fn is_modified(&self) -> bool {
        self.editor()
            .is_some_and(|e| e.get_version() != e.get_saved_version())
    }

    fn complete(&mut self, result: &HostResult) -> bool {
        let Some(controller) = self.core.controller.as_mut() else {
            return false;
        };
        let answered = match self.core.attached_editor.clone() {
            Some(mut editor) if editor.is_instance_valid() && controller.is_attached() => {
                let _guard =
                    super::processing_guard::ProcessingKeyGuard::new(&mut self.core.processing_key);
                controller.complete_file_request(result, &mut editor)
            }
            _ => controller.drop_file_request(result),
        };
        self.core.run_pending_ui_actions();
        self.core.refresh_ui();
        answered
    }

    fn saved(&self, evidence: &[String]) -> Option<Saved> {
        let editor = self.editor()?;
        let label = evidence
            .last()
            .cloned()
            .or_else(|| crate::host::editor_host::attached_script_path(&editor))
            .or_else(|| crate::host::editor_host::script_list_path(&editor))
            .unwrap_or_else(|| "[No Name]".to_owned());
        Some(Saved {
            saved: editor.get_version() == editor.get_saved_version(),
            label,
            text: editor.get_text().to_string(),
        })
    }

    fn report(&mut self, error: &str) {
        if let Some(controller) = self.core.controller.as_mut() {
            controller.show_status(crate::types::StatusMessage::Error(VimString::from(error)));
        }
        self.core.refresh_ui();
    }
}

fn scene_tree() -> Option<Gd<SceneTree>> {
    Engine::singleton()
        .get_main_loop()?
        .try_cast::<SceneTree>()
        .ok()
}

/// Connect `runner` to the next `process_frame`. ONE_SHOT, never PERSIST:
/// one-shot slots are dropped before emission (`object.cpp` `emit_signalp`),
/// so a runner cannot fire twice.
fn connect_runner(runner: &Gd<FileOpRunner>) -> bool {
    let Some(mut tree) = scene_tree() else {
        return false;
    };
    let callable = Callable::from_object_method(runner, "act");
    let err = tree.connect_flags("process_frame", &callable, ConnectFlags::ONE_SHOT);
    if err != godot::global::Error::OK {
        log::warn!("file op: cannot connect the runner: {err:?}");
        return false;
    }
    RUNNER.with(|r| r.set(Some(runner.instance_id())));
    true
}

/// Disconnect and free a runner that has not fired.
fn drop_armed_runner() {
    let Some(id) = RUNNER.with(Cell::take) else {
        return;
    };
    let Ok(runner) = Gd::<FileOpRunner>::try_from_instance_id(id) else {
        return;
    };
    if let Some(mut tree) = scene_tree() {
        let callable = Callable::from_object_method(&runner, "act");
        if tree.is_connected("process_frame", &callable) {
            tree.disconnect("process_frame", &callable);
        }
    }
    runner.free();
}

/// Runs one op of the queue from `process_frame`.
#[derive(GodotClass)]
#[class(tool, no_init, base=Object)]
pub(crate) struct FileOpRunner {
    base: Base<Object>,
    plugin: InstanceId,
    op: u64,
}

#[godot_api]
impl FileOpRunner {
    #[func]
    fn act(&mut self) {
        let me = self.to_gd();
        RUNNER.with(|r| {
            if r.get() == Some(me.instance_id()) {
                r.set(None);
            }
        });
        let op = match with_queue(|q| fire(q, self.op, in_key_pass())) {
            Fire::Run(op) => op,
            Fire::Rearm => {
                log::debug!(
                    "file op {}: a key pass holds the plugin, next frame",
                    self.op
                );
                if connect_runner(&me) {
                    return;
                }
                with_queue(|q| q.cancel_all());
                self.base_mut().call_deferred("free", &[]);
                return;
            }
            Fire::Stale => {
                log::debug!("file op {}: runner not for the armed op", self.op);
                self.base_mut().call_deferred("free", &[]);
                return;
            }
        };
        let Ok(mut plugin) = Gd::<GodotVimCore>::try_from_instance_id(self.plugin) else {
            with_queue(|q| q.cancel_all());
            self.base_mut().call_deferred("free", &[]);
            return;
        };
        let prepared = plugin.bind_mut().prepare_file_op(&op);
        let outcome = match prepared {
            Prepared::Act(action) => run(&op, action, Activation::activate),
            Prepared::Done(outcome) => outcome,
        };
        log::debug!("file op {}: {outcome:?}", op.id);
        if with_queue(|q| q.ended(op.id, outcome)) {
            let id = i64::try_from(op.id).unwrap_or(i64::MAX);
            plugin.call_deferred("finish_file_op", &[id.to_variant()]);
        }
        self.base_mut().call_deferred("free", &[]);
    }
}

impl GodotVimCore {
    /// Queue the file requests the last engine pass deferred.
    pub(super) fn enqueue_file_requests(&mut self) {
        let Some(controller) = self.controller.as_mut() else {
            return;
        };
        for request in controller.take_file_requests() {
            if let Some(op) = with_queue(|q| q.request(request)) {
                self.arm_runner(&op);
            }
        }
    }

    fn arm_runner(&mut self, op: &Op) {
        let plugin = self.base().instance_id();
        let runner = Gd::from_init_fn(|base| FileOpRunner {
            base,
            plugin,
            op: op.id,
        });
        if connect_runner(&runner) {
            return;
        }
        runner.free();
        // Nothing will run it: end it through the normal path.
        with_queue(|q| {
            q.begin(op.id);
            q.ended(
                op.id,
                Outcome::Refused(format!(
                    "{}: cannot schedule Godot's {}",
                    not_done(op.step.menu_op()),
                    op.step.menu_op().label()
                )),
            )
        });
        let id = i64::try_from(op.id).unwrap_or(i64::MAX);
        self.base_mut()
            .call_deferred("finish_file_op", &[id.to_variant()]);
    }

    /// The runner's call before the in-flight flag; see [`prepare`].
    fn prepare_file_op(&mut self, op: &Op) -> Prepared<Activation> {
        let prepared = crate::safety::panic_guard(
            "prepare_file_op",
            || Some(prepare(&mut GodotPort { core: self }, op)),
            None,
        );
        match prepared {
            Some(prepared) => {
                // Requests the Close's completion drained go behind the head.
                self.enqueue_file_requests();
                prepared
            }
            None => {
                self.recover_controller_from_panic();
                Prepared::Done(Outcome::Refused("not run: internal error".to_owned()))
            }
        }
    }

    /// The deferred end of op `id`.
    pub(super) fn finish_file_op_impl(&mut self, id: i64) {
        let Ok(id) = u64::try_from(id) else {
            return;
        };
        let next = finish(&mut GodotPort { core: self }, id);
        self.enqueue_file_requests();
        if let Some(op) = next {
            self.arm_runner(&op);
        }
        for call in self.held_calls.take() {
            match call {
                HeldCall::Attach(node) => {
                    self.base_mut().call_deferred("perform_attach", &[node]);
                }
                HeldCall::Detach => {
                    self.base_mut().call_deferred("perform_detach", &[]);
                }
            }
        }
    }

    /// Exit, disable and panic recovery: disconnect the armed runner and
    /// drop every op, the engine's requests with them.
    pub(super) fn cancel_file_ops(&mut self) {
        drop_armed_runner();
        let ops = with_queue(FileQueue::cancel_all);
        let Some(controller) = self.controller.as_mut() else {
            return;
        };
        let requests = controller.take_file_requests();
        for request in ops
            .iter()
            .map(|op| op.request)
            .chain(requests.iter().map(|r| r.request))
        {
            controller.remove_file_request(request);
        }
        if !ops.is_empty() || !requests.is_empty() {
            log::debug!(
                "file ops cancelled: {} queued, {} unqueued",
                ops.len(),
                requests.len()
            );
        }
    }

    /// A detach of `editor`: its Queued ops and unqueued requests go,
    /// silently, through the bare engine. The head stays.
    pub(super) fn cancel_file_ops_for(&mut self, editor: InstanceId) {
        let ops = with_queue(|q| q.cancel_queued_for(editor));
        let Some(controller) = self.controller.as_mut() else {
            return;
        };
        let (gone, kept): (Vec<_>, Vec<_>) = controller
            .take_file_requests()
            .into_iter()
            .partition(|r| r.editor == editor);
        for request in ops
            .iter()
            .map(|op| op.request)
            .chain(gone.iter().map(|r| r.request))
        {
            controller.remove_file_request(request);
        }
        controller.ctx.file_requests.extend(kept);
    }

    /// `resource_saved` and `scene_saved`, emitted while Godot saves inside
    /// an action. Never gated, never entering the engine.
    pub(super) fn record_file_evidence(&mut self, path: String) {
        debug_assert!(!gated(Handler::Evidence));
        match with_queue(|q| q.record_evidence(path.clone())) {
            Some(op) => log::debug!("file op {op}: Godot saved {path}"),
            None => log::trace!("Godot saved {path} outside a file op"),
        }
    }
}

#[cfg(test)]
mod tests;
