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
    CodeEdit, EditorInterface, Engine, InputEventShortcut, PopupMenu, SceneTree, Shortcut, Viewport,
};
use godot::obj::InstanceId;
use godot::prelude::*;
use vim_core::execution::{HostRequest, HostRequestId, HostResult};
use vim_core::VimString;

use super::GodotVimCore;
use crate::host::editor_host::{FileOp, Trigger};
use crate::host::error::HostError;
use crate::host::file::{FileRequest, FileStep};
use crate::settings::FileAccessScope;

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

/// Whether any op is queued, armed, running or finishing: a tab switch
/// then waits its turn.
pub(crate) fn any_pending() -> bool {
    with_queue(|q| q.any())
}

/// Whether a tab switch is queued or runs: a request now acts on the tab
/// attached when it runs.
pub(crate) fn switch_ahead() -> bool {
    with_queue(|q| q.has_switch())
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

/// How a key pass ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyPass {
    /// An action ran: the key was consumed and the engine not entered.
    Gated,
    Ran,
    /// The pass panicked: the key was consumed and `recover` ran.
    Recovered,
}

/// The rules every key handler of the attached editor runs its pass under:
/// while an action runs, `consume` and nothing else; otherwise `pass` under
/// a panic guard, and `consume` and `recover` when it panicked. A key left
/// to Godot there would type into the text. `consume` comes first: `recover`
/// can detach the editor.
pub(crate) fn key_pass<S>(
    state: &mut S,
    label: &str,
    consume: impl FnOnce(&mut S),
    pass: impl FnOnce(&mut S),
    recover: impl FnOnce(&mut S),
) -> KeyPass {
    if gated(Handler::Key) {
        consume(state);
        return KeyPass::Gated;
    }
    let ok = crate::safety::panic_guard(
        label,
        || {
            pass(state);
            true
        },
        false,
    );
    if ok {
        KeyPass::Ran
    } else {
        consume(state);
        recover(state);
        KeyPass::Recovered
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

/// How many frames an op behind a tab switch waits for the new tab to
/// attach before it is refused.
const MAX_WAITS: u8 = 10;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Op {
    pub(crate) id: u64,
    pub(crate) generation: u64,
    /// The engine pass that asked for it: a failed op drops the rest of
    /// its batch, as Vim drops the rest of a `|` line or a mapping.
    pub(crate) batch: u64,
    /// `None` for `:close`, which vim-core answered itself.
    pub(crate) request: Option<HostRequestId>,
    pub(crate) step: FileStep,
    /// The editor attached when the request was made.
    pub(crate) editor: InstanceId,
    /// Its version then.
    pub(crate) version: u32,
    /// Behind a tab switch: acts on the editor attached when it runs.
    pub(crate) retarget: bool,
    pub(crate) scope: FileAccessScope,
    pub(crate) switch: Option<Box<HostRequest>>,
    /// Frames waited for the attach after a switch.
    pub(crate) waits: u8,
    /// What a Close answers with: `:wq`'s written message.
    pub(crate) message: Option<VimString>,
    /// Paths of `resource_saved` and `scene_saved` during the action.
    pub(crate) evidence: Vec<String>,
}

/// The editor before a Save, for its confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Before {
    /// Godot showed it unsaved.
    pub(crate) modified: bool,
    /// Edited after the request, in the same key, mapping or frame.
    pub(crate) later_edits: bool,
    /// A clean tab whose file another program changed: the text on disk.
    pub(crate) changed_on_disk: Option<String>,
    /// A built-in script's Save saves its scene and every unsaved open
    /// script: the other tabs' saved versions before it.
    pub(crate) others: Option<Vec<TabMark>>,
}

/// An open script, shader or text tab and its saved version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabMark {
    pub(crate) editor: InstanceId,
    pub(crate) path: String,
    pub(crate) saved_version: u32,
}

/// The tabs Godot tagged saved since `before`.
pub(crate) fn written_since(before: &[TabMark], after: &[TabMark]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for tab in after {
        let moved = before
            .iter()
            .any(|b| b.editor == tab.editor && b.saved_version != tab.saved_version);
        if moved && !names.contains(&tab.path) {
            names.push(tab.path.clone());
        }
    }
    names
}

/// How an action ended, for `finish_file_op`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Outcome {
    /// Refused before acting; the request waits for this error.
    Refused(String),
    /// A Save or Save All ran the menu call; `activated` is its return value.
    Ran {
        menu: FileOp,
        activated: bool,
        before: Before,
    },
    /// A Close whose request was answered before the action.
    Closed { activated: bool },
    /// `:saveall` or `:savescene` ran; `saved` is what Godot returned.
    Scenes { saved: bool },
    /// Answered before any action; nothing is left to do.
    Done,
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

impl Head {
    fn op(&self) -> Option<&Op> {
        match self {
            Head::Idle => None,
            Head::Armed(op) | Head::Running(op) | Head::Finishing(op, _) => Some(op),
        }
    }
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
    next_batch: u64,
}

impl FileQueue {
    /// A batch number for the requests of one engine pass.
    pub(crate) fn new_batch(&mut self) -> u64 {
        self.next_batch += 1;
        self.next_batch
    }

    /// Queue `request`. `Some` is the op to arm a runner for now.
    pub(crate) fn request(&mut self, request: FileRequest, batch: u64) -> Option<Op> {
        self.next_id += 1;
        let retarget = request.retarget || self.has_switch();
        let op = Op {
            id: self.next_id,
            generation: self.generation,
            batch,
            request: request.request,
            step: request.step,
            editor: request.editor,
            version: request.version,
            retarget,
            scope: request.scope,
            switch: request.switch,
            waits: 0,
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

    #[cfg(test)]
    pub(crate) fn queued(&self) -> Vec<Op> {
        self.queued.iter().cloned().collect()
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

    /// Op `id`, behind a tab switch, waits one more frame for the attach:
    /// Running becomes Armed again.
    pub(crate) fn wait(&mut self, id: u64) -> bool {
        match std::mem::take(&mut self.head) {
            Head::Running(mut op) if self.is_current(&op, id) && op.retarget => {
                op.waits += 1;
                self.head = Head::Armed(op);
                true
            }
            other => {
                self.head = other;
                false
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

    /// The queued ops of `batch` go; the head, which failed, stays.
    pub(crate) fn cancel_batch(&mut self, batch: u64) -> Vec<Op> {
        let (gone, kept): (Vec<Op>, Vec<Op>) = std::mem::take(&mut self.queued)
            .into_iter()
            .partition(|op| op.batch == batch);
        self.queued = kept.into();
        gone
    }

    /// A detach: the Queued ops requested in `editor` go, except those
    /// behind a switch, which never belonged to it. The head stays, whether
    /// or not its own action caused the detach.
    pub(crate) fn cancel_queued_for(&mut self, editor: InstanceId) -> Vec<Op> {
        let (gone, kept): (Vec<Op>, Vec<Op>) = std::mem::take(&mut self.queued)
            .into_iter()
            .partition(|op| op.editor == editor && !op.retarget);
        self.queued = kept.into();
        gone
    }

    /// Exit, disable, panic recovery: everything goes, the head too, and a
    /// late runner or `finish_file_op` of the old generation does nothing.
    pub(crate) fn cancel_all(&mut self) -> Vec<Op> {
        self.generation += 1;
        let head = std::mem::take(&mut self.head).op().cloned();
        head.into_iter()
            .chain(std::mem::take(&mut self.queued))
            .collect()
    }

    fn ops(&self) -> impl Iterator<Item = &Op> {
        self.head.op().into_iter().chain(&self.queued)
    }

    pub(crate) fn pending_for(&self, editor: InstanceId) -> bool {
        self.ops().any(|op| op.editor == editor)
    }

    pub(crate) fn any(&self) -> bool {
        self.ops().next().is_some()
    }

    /// A tab switch is queued or runs: a request now lands behind it.
    pub(crate) fn has_switch(&self) -> bool {
        self.ops().any(|op| op.step == FileStep::Switch)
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

/// Where the attached editor's tab keeps its text on disk.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum OwnFile {
    /// A file of its own, with its text on disk (`None`: unreadable).
    Disk(Option<String>),
    /// A built-in script, saved with its scene.
    BuiltIn { scene: String },
    /// Godot names no file for it.
    Unknown,
}

/// The attached editor after a Save, for the confirmation.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Saved {
    /// Godot's saved version equals its version.
    pub(crate) saved: bool,
    pub(crate) label: String,
    pub(crate) text: String,
    pub(crate) file: OwnFile,
}

impl Saved {
    /// Vim's write message, counted on the saved (formatted) text, naming
    /// the other files Godot wrote with it.
    fn message(&self, later_edits: bool, others: &[String]) -> String {
        let mut written = format!(
            "\"{}\" {}L, {}B written",
            self.label,
            self.text.lines().count(),
            self.text.len()
        );
        if later_edits {
            written.push_str(" (includes later edits from the same command)");
        }
        if !others.is_empty() {
            written.push_str(&format!("; Godot also saved {}", others.join(", ")));
        }
        written
    }
}

/// What Godot's Save did to the tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Written,
    Skipped,
    /// The tab took the text another program wrote: Godot reloaded the
    /// file instead of writing it (4.6 and 4.7 on a clean tab).
    Reloaded,
}

fn lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// Whether Godot's Save wrote the tab. A modified buffer: its saved
/// version moved to its version. A clean one has no version to move, so
/// its file must hold the buffer afterwards: no mtime is read, so two saves
/// within the disk clock's second both confirm. A built-in script has no
/// file of its own: Godot must have said it saved the scene.
pub(crate) fn verdict(before: &Before, saved: &Saved, evidence: &[String]) -> Verdict {
    let written = |yes: bool| {
        if yes {
            Verdict::Written
        } else {
            Verdict::Skipped
        }
    };
    if before.modified {
        return written(saved.saved);
    }
    if before
        .changed_on_disk
        .as_deref()
        .is_some_and(|disk| lf(disk) == saved.text)
    {
        return Verdict::Reloaded;
    }
    written(match &saved.file {
        OwnFile::Disk(Some(disk)) => lf(disk) == saved.text,
        OwnFile::BuiltIn { scene } => evidence.iter().any(|path| path == scene),
        OwnFile::Disk(None) | OwnFile::Unknown => false,
    })
}

/// What the steps need of the plugin and of Godot.
pub(crate) trait Port {
    type Action;
    fn attached(&self) -> Option<InstanceId>;
    /// Find the File-menu item for `op` and check the editor is its
    /// owner's current tab. Save All needs neither.
    fn route(&mut self, op: FileOp) -> Result<Self::Action, RouteError>;
    fn is_modified(&self) -> bool;
    fn version(&self) -> Option<u32>;
    /// The attached editor's text.
    fn text(&self) -> Option<String>;
    /// The text of the attached tab's own file on disk.
    fn own_disk_text(&self) -> Option<String>;
    /// Answer through `complete_once`. Returns whether the engine waited.
    fn complete(&mut self, result: &HostResult) -> bool;
    /// `cancel_request`: silent, with the kind's fallback. Cancelling the
    /// last request that holds keys runs them, as a completion does.
    fn cancel(&mut self, request: HostRequestId);
    /// Run a tab switch now; the result answers its request.
    fn switch(&mut self, request: &HostRequest, scope: FileAccessScope) -> HostResult;
    /// The attached editor after a Save; `evidence` names the files Godot
    /// reported saved.
    fn saved(&self, evidence: &[String]) -> Option<Saved>;
    /// The files of the tabs Godot still shows unsaved.
    fn unsaved_tabs(&self) -> Vec<String>;
    /// The attached tab is a built-in script or shader.
    fn is_built_in(&self) -> bool;
    /// Every open script, shader and text tab but the attached one.
    fn other_tabs(&self) -> Vec<TabMark>;
    /// The action of `:saveall` or `:savescene`.
    fn scene_action(&mut self, step: FileStep) -> Self::Action;
    /// `:e!`: the disk text into the tab's resource and its buffer, tagged
    /// saved, then the Reload pull. `Ok` is the file message.
    fn reload(&mut self) -> Result<String, String>;
    /// `:q!` before its Close: the disk text into the tab's resource, the
    /// buffer tagged saved.
    fn discard(&mut self) -> Result<(), String>;
    /// An error no request answers.
    fn report(&mut self, error: &str);
}

/// A Godot action found, with what its end needs.
pub(crate) struct Act<A> {
    pub(crate) action: A,
    pub(crate) menu: FileOp,
    pub(crate) before: Before,
}

pub(crate) enum Prepared<A> {
    Act(Act<A>),
    /// `:saveall` or `:savescene`, run by [`run_scenes`].
    Scenes(A),
    Done(Outcome),
    /// Behind a switch whose tab has not attached yet: try next frame.
    Wait,
}

fn not_done(op: FileOp) -> &'static str {
    match op {
        FileOp::Close => "not closed",
        FileOp::Save | FileOp::SaveAll => "not written",
    }
}

fn refusal(op: FileOp, error: RouteError) -> String {
    match (op, error) {
        (FileOp::Close, RouteError::NoMenu) => HostError::NotClosed.to_string(),
        (FileOp::Save, RouteError::NoMenu) => HostError::NoSaveMenu.to_string(),
        (FileOp::SaveAll, _) => "not written: no Save All item in Godot's script editor".to_owned(),
        (_, RouteError::NotCurrent) => format!(
            "{}: this tab is not the current tab of its editor",
            not_done(op)
        ),
    }
}

/// Answer `op` with `result`, or show the error when vim-core answered it
/// already (`:close`).
fn answer<P: Port>(
    port: &mut P,
    op: &Op,
    result: impl FnOnce(HostRequestId) -> HostResult,
) -> bool {
    match op.request {
        Some(id) => {
            let result = result(id);
            port.complete(&result)
        }
        None => {
            if let HostResult::Failure { error, .. } = result(HostRequestId::new(0)) {
                port.report(error.as_str());
            }
            true
        }
    }
}

/// `op` failed: the rest of its batch is cancelled first, silently, then
/// `op` is answered with `error`. `op` still holds keys while the rest is
/// cancelled, so the keys typed behind the batch run only in that last
/// answer, after the failure (vim-core runs held keys in `complete_request`
/// and `cancel_request` once no file request holds them).
fn fail<P: Port>(port: &mut P, op: &Op, error: &str) {
    for rest in with_queue(|q| q.cancel_batch(op.batch)) {
        if let Some(request) = rest.request {
            port.cancel(request);
        }
    }
    answer(port, op, |id| HostResult::Failure {
        id,
        error: error.into(),
    });
}

/// The runner's step inside the plugin, before the in-flight flag. A Close
/// is answered here, E37 decided included, because the Close frees the
/// editor and the detach that follows leaves no session to answer through.
/// A switch runs here as it ran inside the key.
pub(crate) fn prepare<P: Port>(port: &mut P, op: &Op) -> Prepared<P::Action> {
    match op.step {
        FileStep::Switch => return prepare_switch(port, op),
        FileStep::Reload => return prepare_reload(port, op),
        FileStep::SaveScenes | FileStep::SaveScene => {
            return Prepared::Scenes(port.scene_action(op.step));
        }
        FileStep::SaveAll => {
            return match port.route(FileOp::SaveAll) {
                Ok(action) => Prepared::Act(Act {
                    action,
                    menu: FileOp::SaveAll,
                    before: Before::default(),
                }),
                Err(e) => Prepared::Done(Outcome::Refused(refusal(FileOp::SaveAll, e))),
            };
        }
        _ => {}
    }
    let mut menu = match op.step {
        FileStep::Close | FileStep::Discard => FileOp::Close,
        _ => FileOp::Save,
    };
    let target = match port.attached() {
        Some(editor) if editor == op.editor || op.retarget => Ok(()),
        Some(_) => Err(format!(
            "{}: the tab changed before Godot's {} ran",
            not_done(menu),
            menu.label()
        )),
        None => Err(format!("{}: no editor is attached", not_done(menu))),
    };
    if target.is_ok() && !port.is_modified() {
        match op.step {
            // Vim's `:update` writes nothing then and says nothing.
            FileStep::Update => {
                answer(port, op, |id| HostResult::Success { id, message: None });
                return Prepared::Done(Outcome::Done);
            }
            FileStep::SaveThenClose => menu = FileOp::Close,
            _ => {}
        }
    }
    let routed = target.and_then(|()| port.route(menu).map_err(|e| refusal(menu, e)));
    if routed.is_err() && op.retarget && op.waits < MAX_WAITS {
        return Prepared::Wait;
    }
    if menu == FileOp::Save {
        return match routed {
            Ok(action) => {
                let modified = port.is_modified();
                let changed_on_disk = if modified {
                    None
                } else {
                    let text = port.text();
                    port.own_disk_text().filter(|disk| Some(lf(disk)) != text)
                };
                Prepared::Act(Act {
                    action,
                    menu,
                    before: Before {
                        modified,
                        later_edits: !op.retarget
                            && port.version().is_some_and(|v| v != op.version),
                        changed_on_disk,
                        others: port.is_built_in().then(|| port.other_tabs()),
                    },
                })
            }
            Err(error) => Prepared::Done(Outcome::Refused(error)),
        };
    }
    let action = match routed {
        Ok(action) if op.step == FileStep::Discard => port.discard().map(|()| action),
        Ok(_) if port.is_modified() => Err(HostError::UnsavedChanges.to_string()),
        other => other,
    };
    match action {
        Err(error) => {
            fail(port, op, &error);
            Prepared::Done(Outcome::Done)
        }
        Ok(action) => {
            let message = op.message.clone();
            if answer(port, op, |id| HostResult::Success { id, message }) {
                Prepared::Act(Act {
                    action,
                    menu,
                    before: Before::default(),
                })
            } else {
                Prepared::Done(Outcome::Done)
            }
        }
    }
}

/// `:e!` runs here, inside the plugin, as a switch does: it needs the
/// engine for its pull and no Godot menu.
fn prepare_reload<P: Port, A>(port: &mut P, op: &Op) -> Prepared<A> {
    let result = match port.attached() {
        Some(editor) if editor == op.editor || op.retarget => port.reload(),
        Some(_) => Err("not reloaded: the tab changed before the reload ran".to_owned()),
        None => Err("not reloaded: no editor is attached".to_owned()),
    };
    match result {
        Ok(message) => {
            answer(port, op, |id| HostResult::Success {
                id,
                message: Some(message.into()),
            });
        }
        Err(error) => fail(port, op, &error),
    }
    Prepared::Done(Outcome::Done)
}

fn prepare_switch<P: Port, A>(port: &mut P, op: &Op) -> Prepared<A> {
    let result = match &op.switch {
        Some(request) => port.switch(request, op.scope),
        None => HostResult::Failure {
            id: op.request.unwrap_or(HostRequestId::new(0)),
            error: "not switched: the request is missing".into(),
        },
    };
    match result {
        HostResult::Failure { error, .. } => fail(port, op, error.as_str()),
        result => {
            port.complete(&result);
        }
    }
    Prepared::Done(Outcome::Done)
}

/// Run the Godot action with the in-flight flag set. `act` returns the
/// menu call's result.
pub(crate) fn run<A>(act: Act<A>, call: impl FnOnce(A) -> bool) -> Outcome {
    let activated = {
        let _flag = InFlight::set();
        call(act.action)
    };
    match act.menu {
        FileOp::Close => Outcome::Closed { activated },
        menu => Outcome::Ran {
            menu,
            activated,
            before: act.before,
        },
    }
}

/// Run `:saveall` or `:savescene` with the in-flight flag set: the progress
/// dialog's `Main::iteration` runs input and deferred calls inside it.
pub(crate) fn run_scenes<A>(action: A, call: impl FnOnce(A) -> bool) -> Outcome {
    let saved = {
        let _flag = InFlight::set();
        call(action)
    };
    Outcome::Scenes { saved }
}

/// [`run`] for the runner: a panic in the action still ends the op, so the
/// ops behind it run.
pub(crate) fn run_guarded<A>(act: Act<A>, call: impl FnOnce(A) -> bool) -> Outcome {
    let menu = act.menu;
    let failed = match menu {
        FileOp::Close => Outcome::Closed { activated: false },
        menu => Outcome::Ran {
            menu,
            activated: false,
            before: Before::default(),
        },
    };
    crate::safety::panic_guard("file op action", || run(act, call), failed)
}

/// [`run_scenes`] for the runner, as [`run_guarded`].
pub(crate) fn run_scenes_guarded<A>(action: A, call: impl FnOnce(A) -> bool) -> Outcome {
    crate::safety::panic_guard(
        "file op action",
        || run_scenes(action, call),
        Outcome::Scenes { saved: false },
    )
}

/// Exit, disable and panic recovery: every op goes, the head too, and the
/// attach and detach calls held for the head's end with them.
pub(crate) fn cancel_all<T>(held: &mut HeldCalls<T>) -> Vec<Op> {
    held.clear();
    with_queue(FileQueue::cancel_all)
}

/// `finish_file_op`: confirm and answer op `id`, then pop it. Returns the
/// op to arm a runner for. A Close was answered before its action and is
/// only popped here.
pub(crate) fn finish<P: Port>(port: &mut P, id: u64) -> Option<Op> {
    let (op, outcome) = with_queue(|q| q.finishing(id))?;
    let mut then = None;
    match outcome {
        Outcome::Refused(error) => fail(port, &op, &error),
        Outcome::Ran {
            menu,
            activated: false,
            ..
        } => fail(
            port,
            &op,
            &format!("{}: Godot's {} did not run", not_done(menu), menu.label()),
        ),
        Outcome::Ran {
            menu: FileOp::SaveAll,
            ..
        } => {
            let unsaved = port.unsaved_tabs();
            if unsaved.is_empty() {
                answer(port, &op, |id| HostResult::Success { id, message: None });
            } else {
                fail(port, &op, &format!("not written: {}", unsaved.join(", ")));
            }
        }
        Outcome::Scenes { saved: true } => {
            answer(port, &op, |id| HostResult::Success { id, message: None });
        }
        Outcome::Scenes { saved: false } => fail(port, &op, "E514: Failed to save scene"),
        Outcome::Ran { before, .. } => match port.saved(&op.evidence) {
            Some(saved) if verdict(&before, &saved, &op.evidence) == Verdict::Written => {
                let others = match (&before.others, &saved.file) {
                    (Some(tabs), OwnFile::BuiltIn { scene }) => {
                        let mut names = vec![scene.clone()];
                        for name in written_since(tabs, &port.other_tabs()) {
                            if !names.contains(&name) {
                                names.push(name);
                            }
                        }
                        names
                    }
                    _ => Vec::new(),
                };
                let message = VimString::from(saved.message(before.later_edits, &others));
                if op.step == FileStep::SaveThenClose {
                    then = Some(Op {
                        step: FileStep::Close,
                        editor: port.attached().unwrap_or(op.editor),
                        retarget: false,
                        waits: 0,
                        message: Some(message),
                        evidence: Vec::new(),
                        ..op.clone()
                    });
                } else {
                    answer(port, &op, |id| HostResult::Success {
                        id,
                        message: Some(message),
                    });
                }
            }
            Some(saved) if verdict(&before, &saved, &op.evidence) == Verdict::Reloaded => fail(
                port,
                &op,
                "not written: the file changed on disk and Godot reloaded it",
            ),
            Some(_) => fail(port, &op, "not written: Godot skipped the save"),
            None => fail(port, &op, "not written: the editor is gone"),
        },
        Outcome::Closed { activated: false } => {
            port.report("not closed: Godot's Close did not run")
        }
        Outcome::Closed { activated: true } | Outcome::Done => {}
    }
    log::debug!("file op {} finished: {:?}", op.id, op.step);
    with_queue(|q| q.end(id, then))
}

// ── Godot side ──────────────────────────────────────────────────────────

/// A Godot action, ready to run outside the plugin.
pub(crate) enum Activation {
    /// The found File-menu item.
    Menu {
        popup: Gd<PopupMenu>,
        shortcut: Gd<Shortcut>,
        viewport: Gd<Viewport>,
        trigger: Trigger,
    },
    /// `EditorInterface.save_all_scenes`, with its progress dialog.
    SaveScenes,
    /// `EditorInterface.save_scene`.
    SaveScene,
}

impl Activation {
    fn activate(self) -> bool {
        let (popup, shortcut, viewport, trigger) = match self {
            Self::Menu {
                popup,
                shortcut,
                viewport,
                trigger,
            } => (popup, shortcut, viewport, trigger),
            Self::SaveScenes => {
                EditorInterface::singleton().save_all_scenes();
                return true;
            }
            Self::SaveScene => {
                return EditorInterface::singleton().save_scene() == godot::global::Error::OK;
            }
        };
        // `Shortcut::matches_event` takes an InputEventShortcut carrying the
        // same object, whatever keys the user bound.
        let mut event = InputEventShortcut::new_gd();
        event.set_shortcut(&shortcut);
        match trigger {
            Trigger::Menu => {
                let mut popup = popup;
                popup
                    .activate_item_by_event_ex(&event)
                    .for_global_only(false)
                    .done()
            }
            Trigger::Push => {
                let mut viewport = viewport;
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
        if op == FileOp::SaveAll {
            let (popup, shortcut) =
                crate::host::editor_host::save_all_action().ok_or(RouteError::NoMenu)?;
            let viewport = popup.get_viewport().ok_or(RouteError::NoMenu)?;
            return Ok(Activation::Menu {
                popup,
                shortcut,
                viewport,
                trigger: Trigger::Menu,
            });
        }
        let editor = self.editor().ok_or(RouteError::NoMenu)?;
        let (popup, shortcut, viewport) =
            crate::host::editor_host::file_action(&editor, op).ok_or(RouteError::NoMenu)?;
        if !crate::host::editor_host::owner_current(&editor) {
            return Err(RouteError::NotCurrent);
        }
        log::debug!("file op: {} through '{}'", op.label(), shortcut.get_name());
        Ok(Activation::Menu {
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

    fn version(&self) -> Option<u32> {
        self.editor().map(|e| e.get_version())
    }

    fn text(&self) -> Option<String> {
        self.editor()
            .map(|e| crate::bridge::code_edit_ext::read_text(&e).to_string())
    }

    fn own_disk_text(&self) -> Option<String> {
        let path = crate::host::editor_host::own_file_path(&self.editor()?)?;
        if crate::host::file::is_built_in(&path) {
            return None;
        }
        crate::host::editor_host::disk_text(&path)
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

    fn cancel(&mut self, request: HostRequestId) {
        let Some(controller) = self.core.controller.as_mut() else {
            return;
        };
        match self.core.attached_editor.clone() {
            Some(mut editor) if editor.is_instance_valid() && controller.is_attached() => {
                let _guard =
                    super::processing_guard::ProcessingKeyGuard::new(&mut self.core.processing_key);
                controller.cancel_file_request(request, &mut editor);
            }
            _ => {
                controller.remove_file_request(request);
            }
        }
    }

    fn switch(&mut self, request: &HostRequest, scope: FileAccessScope) -> HostResult {
        let mut editor = self.editor();
        crate::host::run_switch(request, editor.as_mut(), scope)
    }

    fn saved(&self, evidence: &[String]) -> Option<Saved> {
        let editor = self.editor()?;
        let own = crate::host::editor_host::own_file_path(&editor);
        let file = match &own {
            Some(path) if crate::host::file::is_built_in(path) => OwnFile::BuiltIn {
                scene: path.split("::").next().unwrap_or_default().to_owned(),
            },
            Some(path) => OwnFile::Disk(crate::host::editor_host::disk_text(path)),
            None => OwnFile::Unknown,
        };
        let label = own
            .or_else(|| evidence.last().cloned())
            .unwrap_or_else(|| "[No Name]".to_owned());
        Some(Saved {
            saved: editor.get_version() == editor.get_saved_version(),
            label,
            text: crate::bridge::code_edit_ext::read_text(&editor).to_string(),
            file,
        })
    }

    fn unsaved_tabs(&self) -> Vec<String> {
        crate::host::editor_host::unsaved_tabs()
    }

    fn is_built_in(&self) -> bool {
        self.editor()
            .and_then(|e| crate::host::editor_host::own_file_path(&e))
            .is_some_and(|path| crate::host::file::is_built_in(&path))
    }

    fn other_tabs(&self) -> Vec<TabMark> {
        let attached = self.attached();
        crate::host::editor_host::open_tabs()
            .into_iter()
            .filter(|(editor, ..)| Some(*editor) != attached)
            .map(|(editor, path, saved_version)| TabMark {
                editor,
                path,
                saved_version,
            })
            .collect()
    }

    fn scene_action(&mut self, step: FileStep) -> Activation {
        if step == FileStep::SaveScene {
            Activation::SaveScene
        } else {
            Activation::SaveScenes
        }
    }

    fn reload(&mut self) -> Result<String, String> {
        let mut editor = self
            .editor()
            .ok_or_else(|| "not reloaded: no editor is attached".to_owned())?;
        let controller = self
            .core
            .controller
            .as_mut()
            .filter(|c| c.is_attached())
            .ok_or_else(|| "not reloaded: no editor is attached".to_owned())?;
        let _guard =
            super::processing_guard::ProcessingKeyGuard::new(&mut self.core.processing_key);
        let (path, text) =
            crate::host::file::reload(&mut crate::host::GodotEditorHost(&mut editor))
                .map_err(|e| e.to_string())?;
        controller.pull_reload();
        Ok(crate::host::file::file_info(&path, &text))
    }

    fn discard(&mut self) -> Result<(), String> {
        let mut editor = self
            .editor()
            .ok_or_else(|| "not closed: no editor is attached".to_owned())?;
        crate::host::file::discard_changes(&mut crate::host::GodotEditorHost(&mut editor))
            .map_err(|e| e.to_string())?;
        if let Some(controller) = self.core.controller.as_mut() {
            controller.note_self_tag();
        }
        Ok(())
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
            Prepared::Act(act) => run_guarded(act, Activation::activate),
            Prepared::Scenes(action) => run_scenes_guarded(action, Activation::activate),
            Prepared::Done(outcome) => outcome,
            Prepared::Wait => {
                log::debug!("file op {}: the switched tab is not attached yet", op.id);
                if with_queue(|q| q.wait(op.id)) {
                    if connect_runner(&me) {
                        return;
                    }
                    with_queue(|q| q.begin(op.id));
                }
                Outcome::Refused("not run: cannot wait for the switched tab".to_owned())
            }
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
        let requests = controller.take_file_requests();
        if requests.is_empty() {
            return;
        }
        let batch = with_queue(FileQueue::new_batch);
        for request in requests {
            if let Some(op) = with_queue(|q| q.request(request, batch)) {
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
                Outcome::Refused(format!("not run: cannot schedule {:?}", op.step)),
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
    /// drop every op and held call, the engine's requests with them.
    pub(super) fn cancel_file_ops(&mut self) {
        drop_armed_runner();
        let ops = cancel_all(&mut self.held_calls);
        let Some(controller) = self.controller.as_mut() else {
            return;
        };
        let requests = controller.take_file_requests();
        for request in ops
            .iter()
            .filter_map(|op| op.request)
            .chain(requests.iter().filter_map(|r| r.request))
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
    /// silently, through the bare engine, except those behind a switch.
    /// The head stays.
    pub(super) fn cancel_file_ops_for(&mut self, editor: InstanceId) {
        let ops = with_queue(|q| q.cancel_queued_for(editor));
        let Some(controller) = self.controller.as_mut() else {
            return;
        };
        let (gone, kept): (Vec<_>, Vec<_>) = controller
            .take_file_requests()
            .into_iter()
            .partition(|r| r.editor == editor && !r.retarget);
        for request in ops
            .iter()
            .filter_map(|op| op.request)
            .chain(gone.iter().filter_map(|r| r.request))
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
