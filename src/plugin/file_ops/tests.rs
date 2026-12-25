//! The queue, the runner's steps and the in-flight flag, on vim-core's
//! engine through `Harness` (`MockHost` answers file requests `Deferred`
//! as `GodotHost` does). The Godot action is a closure.

use super::*;
use crate::bridge::port::TextEditorPort;
use crate::testing::Harness;
use crate::types::StatusMessage;

fn editor() -> InstanceId {
    Harness::editor_id()
}

fn other_editor() -> InstanceId {
    InstanceId::from_i64(2)
}

fn req(n: u64, step: FileStep, editor: InstanceId) -> FileRequest {
    FileRequest {
        request: Some(HostRequestId::new(n)),
        step,
        editor,
        version: 0,
        retarget: false,
        scope: FileAccessScope::default(),
        switch: None,
    }
}

/// The plugin side of the steps over a `Harness`.
struct MockPort<'h> {
    h: &'h mut Harness,
    attached: Option<InstanceId>,
    route: Result<(), RouteError>,
    /// Where a switch moves the attach; its error when it fails.
    switch_to: Result<InstanceId, String>,
    /// The tab's file on disk after the action.
    file: OwnFile,
    /// The same before the action.
    disk_before: Option<String>,
    unsaved: Vec<String>,
    completions: usize,
    reports: Vec<String>,
    /// Every call that answers the engine, in order, with the buffer text
    /// at that moment.
    calls: Vec<(String, String)>,
    /// The attached tab is a built-in script.
    built_in: bool,
    /// The other open tabs, as `other_tabs` reads them now.
    tabs: Vec<TabMark>,
    /// What `:e!` reads from disk; `None`: the file cannot be read.
    reload_disk: Option<String>,
    /// The refusal of a `:q!` discard.
    discard_error: Option<String>,
}

impl<'h> MockPort<'h> {
    /// A fresh queue too: a test thread may be reused.
    fn new(h: &'h mut Harness) -> Self {
        reset();
        Self {
            h,
            attached: Some(editor()),
            route: Ok(()),
            switch_to: Ok(other_editor()),
            file: OwnFile::Unknown,
            disk_before: None,
            unsaved: Vec::new(),
            completions: 0,
            reports: Vec::new(),
            calls: Vec::new(),
            built_in: false,
            tabs: Vec::new(),
            reload_disk: None,
            discard_error: None,
        }
    }

    /// The deferred requests of the last keys, into the queue, as
    /// `enqueue_file_requests` does: one batch. Returns the op armed now.
    fn enqueue(&mut self) -> Option<Op> {
        let requests = self.h.take_file_requests();
        let batch = with_queue(FileQueue::new_batch);
        let mut armed = None;
        for request in requests {
            if let Some(op) = with_queue(|q| q.request(request, batch)) {
                armed = Some(op);
            }
        }
        armed
    }

    /// Close freed the editor: `tree_exited`, then the plugin's detach,
    /// which runs the Esc pipeline and drops the editor's Queued ops.
    fn tree_exited(&mut self) {
        self.h.escape_pipeline();
        self.attached = None;
        for op in with_queue(|q| q.cancel_queued_for(editor())) {
            if let Some(request) = op.request {
                self.h.remove_file_request(request);
            }
        }
    }

    /// The file on disk holds the buffer, as after a write.
    fn disk_holds_buffer(&mut self) {
        self.file = OwnFile::Disk(Some(self.h.text()));
    }

    fn status(&self) -> StatusMessage {
        self.h.status().clone()
    }

    fn log(&mut self, call: String) {
        let text = self.h.text();
        self.calls.push((call, text));
    }
}

impl Port for MockPort<'_> {
    type Action = ();

    fn attached(&self) -> Option<InstanceId> {
        self.attached
    }

    fn route(&mut self, _op: FileOp) -> Result<(), RouteError> {
        self.route
    }

    fn is_modified(&self) -> bool {
        let e = self.h.editor();
        e.get_version() != e.get_saved_version()
    }

    fn version(&self) -> Option<u32> {
        self.attached.map(|_| self.h.editor().get_version())
    }

    fn text(&self) -> Option<String> {
        self.attached.map(|_| self.h.text())
    }

    fn own_disk_text(&self) -> Option<String> {
        self.disk_before.clone()
    }

    fn complete(&mut self, result: &HostResult) -> bool {
        self.completions += 1;
        self.log(format!("complete {:?}", result.id()));
        let answered = if self.attached.is_some() {
            self.h.complete_file_request(result)
        } else {
            self.h.remove_file_request(result.id())
        };
        self.log("after complete".to_owned());
        answered
    }

    fn cancel(&mut self, request: HostRequestId) {
        self.log(format!("cancel {request:?}"));
        self.h.cancel_file_request(request);
    }

    fn switch(&mut self, request: &HostRequest, _scope: FileAccessScope) -> HostResult {
        match self.switch_to.clone() {
            Ok(to) => {
                self.attached = Some(to);
                HostResult::Success {
                    id: request.id(),
                    message: None,
                }
            }
            Err(error) => HostResult::Failure {
                id: request.id(),
                error: error.into(),
            },
        }
    }

    fn saved(&self, evidence: &[String]) -> Option<Saved> {
        self.attached?;
        let e = self.h.editor();
        Some(Saved {
            saved: e.get_version() == e.get_saved_version(),
            label: evidence
                .last()
                .cloned()
                .unwrap_or_else(|| "res://main.gd".to_owned()),
            text: e.get_text(),
            file: self.file.clone(),
        })
    }

    fn unsaved_tabs(&self) -> Vec<String> {
        self.unsaved.clone()
    }

    fn report(&mut self, error: &str) {
        self.reports.push(error.to_owned());
    }

    fn is_built_in(&self) -> bool {
        self.built_in
    }

    fn other_tabs(&self) -> Vec<TabMark> {
        self.tabs.clone()
    }

    fn scene_action(&mut self, _step: FileStep) {}

    fn reload(&mut self) -> Result<String, String> {
        let disk = self
            .reload_disk
            .clone()
            .ok_or_else(|| "E484: Can't open file \"res://main.gd\"".to_owned())?;
        self.log("reload".to_owned());
        self.h.reload(&disk);
        Ok(crate::host::file::file_info("res://main.gd", &disk))
    }

    fn discard(&mut self) -> Result<(), String> {
        self.log("discard".to_owned());
        if let Some(error) = self.discard_error.clone() {
            return Err(error);
        }
        self.h.self_tag();
        Ok(())
    }
}

/// One runner turn: fire, prepare, act, end. Returns the outcome.
fn turn(port: &mut MockPort<'_>, id: u64, act: impl FnOnce(&mut MockPort<'_>) -> bool) -> Outcome {
    let Fire::Run(op) = with_queue(|q| fire(q, id, false)) else {
        panic!("op {id} is not armed: {:?}", with_queue(|q| q.state()));
    };
    let outcome = match prepare(port, &op) {
        Prepared::Act(a) => run(a, |()| act(port)),
        Prepared::Scenes(()) => run_scenes((), |()| act(port)),
        Prepared::Done(outcome) => outcome,
        Prepared::Wait => panic!("op {id} waits"),
    };
    assert!(with_queue(|q| q.ended(id, outcome.clone())));
    assert_eq!(with_queue(|q| q.state()), HeadState::Finishing(id));
    assert!(!in_flight(), "the flag is clear while Finishing");
    outcome
}

/// A turn, then its finish. Returns the next armed op.
fn turn_and_finish(
    port: &mut MockPort<'_>,
    id: u64,
    act: impl FnOnce(&mut MockPort<'_>) -> bool,
) -> Option<Op> {
    turn(port, id, act);
    finish(port, id)
}

/// Godot's Save on a modified buffer: it tags the saved version.
fn godot_saves(port: &mut MockPort<'_>) -> bool {
    port.h.godot_save();
    port.disk_holds_buffer();
    true
}

fn error_text(status: &StatusMessage) -> String {
    match status {
        StatusMessage::Error(text) => text.to_string(),
        other => panic!("expected an error, got {other:?}"),
    }
}

fn info_text(status: &StatusMessage) -> String {
    match status {
        StatusMessage::Info(text) => text.to_string(),
        other => panic!("expected a message, got {other:?}"),
    }
}

fn reset() {
    with_queue(FileQueue::cancel_all);
}

// ── The queue ───────────────────────────────────────────────────────────

#[test]
fn ops_run_in_request_order() {
    let mut q = FileQueue::default();
    let first = q.request(req(1, FileStep::Save, editor()), 1).unwrap();
    assert!(q.request(req(2, FileStep::Close, editor()), 1).is_none());
    assert!(q
        .request(req(3, FileStep::Save, other_editor()), 2)
        .is_none());
    let mut order = vec![first.request];
    let mut id = first.id;
    while let Some(op) = {
        q.begin(id);
        q.ended(id, Outcome::Done);
        q.end(id, None)
    } {
        order.push(op.request);
        id = op.id;
    }
    assert_eq!(
        order,
        [1, 2, 3].map(|n| Some(HostRequestId::new(n))),
        "first in, first out"
    );
    assert_eq!(q.state(), HeadState::Idle);
}

#[test]
fn a_detach_cancels_only_the_queued_ops_of_its_editor() {
    let mut q = FileQueue::default();
    let head = q.request(req(1, FileStep::Close, editor()), 1).unwrap();
    q.request(req(2, FileStep::Save, editor()), 1);
    q.request(req(3, FileStep::Save, other_editor()), 1);
    q.request(req(4, FileStep::Close, editor()), 1);
    q.begin(head.id);
    let gone: Vec<_> = q
        .cancel_queued_for(editor())
        .into_iter()
        .map(|op| op.request)
        .collect();
    assert_eq!(gone, [2, 4].map(|n| Some(HostRequestId::new(n))));
    assert_eq!(
        q.state(),
        HeadState::Running(head.id),
        "the op whose action caused the detach stays"
    );
    assert_eq!(q.queued_len(), 1);
    assert!(q.pending_for(other_editor()));
}

/// Ops behind a switch never belonged to the tab the switch leaves.
#[test]
fn a_detach_keeps_the_ops_behind_a_switch() {
    let mut q = FileQueue::default();
    q.request(req(1, FileStep::Save, editor()), 1).unwrap();
    q.request(req(2, FileStep::Switch, editor()), 1);
    q.request(req(3, FileStep::Save, editor()), 1);
    let behind = q.queued().last().cloned().unwrap();
    assert!(behind.retarget, "a request behind a switch retargets");
    let gone = q.cancel_queued_for(editor());
    assert_eq!(gone.len(), 1, "only the switch itself");
    assert_eq!(q.queued(), [behind]);
}

#[test]
fn a_batch_cancel_takes_only_the_rest_of_that_batch() {
    let mut q = FileQueue::default();
    let head = q.request(req(1, FileStep::Save, editor()), 7).unwrap();
    q.request(req(2, FileStep::Close, editor()), 7);
    q.request(req(3, FileStep::Save, editor()), 8);
    q.request(req(4, FileStep::Close, editor()), 7);
    q.begin(head.id);
    let gone: Vec<_> = q.cancel_batch(7).into_iter().map(|op| op.request).collect();
    assert_eq!(gone, [2, 4].map(|n| Some(HostRequestId::new(n))));
    assert_eq!(q.state(), HeadState::Running(head.id), "the head stays");
    assert_eq!(q.queued_len(), 1);
}

/// A second `:w` while the first op is Armed, and another while it is
/// Finishing: each waits for the first op's `finish_file_op`.
#[test]
fn requests_while_armed_or_finishing_run_after_the_head() {
    let mut q = FileQueue::default();
    let first = q.request(req(1, FileStep::Save, editor()), 1).unwrap();
    assert!(
        q.request(req(2, FileStep::Save, editor()), 1).is_none(),
        "Armed"
    );
    assert_eq!(q.state(), HeadState::Armed(first.id));
    q.begin(first.id);
    q.ended(first.id, Outcome::Done);
    assert!(
        q.request(req(3, FileStep::Save, editor()), 2).is_none(),
        "Finishing"
    );
    assert_eq!(q.state(), HeadState::Finishing(first.id));
    let second = q.end(first.id, None).unwrap();
    assert_eq!(second.request, Some(HostRequestId::new(2)));
    assert_eq!(q.state(), HeadState::Armed(second.id));
    assert_eq!(q.queued_len(), 1);
}

/// Godot's progress dialog runs `Main::iteration` inside an action, which
/// emits `process_frame` again: a runner firing then does nothing.
#[test]
fn a_runner_from_a_nested_frame_does_not_act() {
    let mut q = FileQueue::default();
    let op = q.request(req(1, FileStep::Save, editor()), 1).unwrap();
    assert!(matches!(fire(&mut q, op.id, false), Fire::Run(_)));
    assert_eq!(fire(&mut q, op.id, false), Fire::Stale);
    assert_eq!(fire(&mut q, op.id + 1, false), Fire::Stale);
    assert_eq!(q.state(), HeadState::Running(op.id));
}

/// A runner that fires while a key pass holds the plugin waits a frame.
#[test]
fn a_runner_inside_a_key_pass_rearms() {
    let mut q = FileQueue::default();
    let op = q.request(req(1, FileStep::Save, editor()), 1).unwrap();
    assert_eq!(fire(&mut q, op.id, true), Fire::Rearm);
    assert_eq!(q.state(), HeadState::Armed(op.id));
    assert!(matches!(fire(&mut q, op.id, false), Fire::Run(_)));
    assert_eq!(fire(&mut q, op.id, true), Fire::Stale);
}

#[test]
fn an_op_ends_once() {
    let mut q = FileQueue::default();
    let op = q.request(req(1, FileStep::Save, editor()), 1).unwrap();
    assert!(q.end(op.id, None).is_none() && q.state() == HeadState::Armed(op.id));
    q.begin(op.id);
    assert!(!q.ended(op.id + 1, Outcome::Done));
    q.ended(op.id, Outcome::Done);
    assert!(q.finishing(op.id).is_some());
    q.end(op.id, None);
    assert!(q.finishing(op.id).is_none());
    assert!(!q.ended(op.id, Outcome::Done));
}

/// Only an op behind a switch may go back from Running to Armed.
#[test]
fn only_an_op_behind_a_switch_waits() {
    let mut q = FileQueue::default();
    let op = q.request(req(1, FileStep::Save, editor()), 1).unwrap();
    q.begin(op.id);
    assert!(!q.wait(op.id));
    assert_eq!(q.state(), HeadState::Running(op.id));
    let mut q = FileQueue::default();
    let behind = FileRequest {
        retarget: true,
        ..req(1, FileStep::Save, editor())
    };
    let op = q.request(behind, 1).unwrap();
    q.begin(op.id);
    assert!(q.wait(op.id));
    assert_eq!(q.state(), HeadState::Armed(op.id));
    assert_eq!(q.begin(op.id).unwrap().waits, 1);
}

// ── The in-flight flag ──────────────────────────────────────────────────

/// Held attaches and detaches come back in the order they came, the
/// latest of each kind only.
#[test]
fn held_calls_come_back_in_order_with_the_latest_of_each_kind() {
    let mut held = HeldCalls::default();
    held.hold(HeldCall::Attach(1));
    held.hold(HeldCall::Detach);
    held.hold(HeldCall::Attach(2));
    held.hold(HeldCall::Detach);
    assert_eq!(held.take(), [HeldCall::Attach(2), HeldCall::Detach]);
    assert!(held.take().is_empty());
    held.hold(HeldCall::Detach);
    held.clear();
    assert!(held.take().is_empty());
}

#[test]
fn the_flag_gates_keys_pokes_the_timeout_attach_and_detach_only_during_the_action() {
    let gated_kinds = [
        Handler::Key,
        Handler::TextPoke,
        Handler::CaretPoke,
        Handler::MappingTimeout,
        Handler::Attach,
        Handler::Detach,
    ];
    let act = || Act {
        action: (),
        menu: FileOp::Save,
        before: Before::default(),
    };
    assert!(gated_kinds.iter().all(|&h| !gated(h)));
    run(act(), |()| {
        assert!(in_flight());
        for h in gated_kinds {
            assert!(gated(h), "{h:?}");
        }
        assert!(!gated(Handler::Evidence));
        true
    });
    assert!(gated_kinds.iter().all(|&h| !gated(h)));
    let unwound = std::panic::catch_unwind(|| run(act(), |()| panic!("action")));
    assert!(unwound.is_err());
    assert!(!in_flight(), "cleared on unwind");
}

/// A key pressed while Godot's own Save runs, by either key handler, is
/// consumed and never reaches the engine.
#[test]
fn a_key_pass_while_an_action_runs_is_consumed_without_the_engine() {
    let act = || Act {
        action: (),
        menu: FileOp::Save,
        before: Before::default(),
    };
    let mut h = Harness::new("abc\n");
    let mut consumed = false;
    run(act(), |()| {
        let ended = key_pass(
            &mut (&mut h, &mut consumed),
            "test",
            |(_, consumed)| **consumed = true,
            |(h, _)| h.feed("x"),
            |_| unreachable!("nothing panicked"),
        );
        assert_eq!(ended, KeyPass::Gated);
        true
    });
    assert!(consumed);
    assert_eq!(h.text(), "abc\n", "the engine was not entered");
    let ended = key_pass(&mut h, "test", |_| unreachable!(), |h| h.feed("x"), |_| {});
    assert_eq!(ended, KeyPass::Ran);
    assert_eq!(h.text(), "bc\n");
}

/// A pass that panics halfway is recovered, its key does not reach Godot,
/// and the next key works.
#[test]
fn a_panicking_key_pass_is_recovered_and_the_next_key_works() {
    let mut h = Harness::new("abc\n");
    let mut steps = Vec::new();
    let ended = key_pass(
        &mut (&mut h, &mut steps),
        "test",
        |(_, steps)| steps.push("consume"),
        |(h, _)| {
            h.feed("d");
            panic!("a pass that panics with an operator pending");
        },
        |(h, steps)| {
            steps.push("recover");
            h.engine_mut().emergency_reset();
        },
    );
    assert_eq!(ended, KeyPass::Recovered);
    assert_eq!(steps, ["consume", "recover"]);
    assert_eq!(h.engine().mode(), vim_core::primitives::Mode::Normal);
    key_pass(&mut h, "test", |_| unreachable!(), |h| h.feed("x"), |_| {});
    assert_eq!(h.text(), "bc\n", "x deletes a character, not a d motion");
}

#[test]
fn evidence_is_recorded_while_the_flag_is_set() {
    let mut h = Harness::deferring_files("x\n");
    h.feed("ix<Esc>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    turn(&mut port, op.id, |port| {
        assert!(in_flight());
        assert_eq!(
            with_queue(|q| q.record_evidence("res://main.gd".to_owned())),
            Some(op.id)
        );
        godot_saves(port)
    });
    assert_eq!(
        with_queue(|q| q.finishing(op.id)).unwrap().0.evidence,
        ["res://main.gd"]
    );
    assert_eq!(
        with_queue(|q| q.record_evidence("res://late.gd".to_owned())),
        None,
        "only during the action"
    );
    reset();
}

// ── Confirmation ────────────────────────────────────────────────────────

fn saved(saved: bool, text: &str, file: OwnFile) -> Saved {
    Saved {
        saved,
        label: "res://main.gd".to_owned(),
        text: text.to_owned(),
        file,
    }
}

fn written(before: &Before, saved: &Saved, evidence: &[String]) -> bool {
    verdict(before, saved, evidence) == Verdict::Written
}

#[test]
fn a_modified_buffer_is_confirmed_by_its_saved_version() {
    let before = Before {
        modified: true,
        ..Before::default()
    };
    assert!(written(&before, &saved(true, "a\n", OwnFile::Unknown), &[]));
    let disk = OwnFile::Disk(Some("a\n".to_owned()));
    assert!(!written(&before, &saved(false, "a\n", disk), &[]));
}

/// Since 4.8 Godot's Save skips a clean script (`script_editor_plugin.cpp`
/// `save_current_script()`) and emits no `resource_saved`: the file alone
/// decides, and no evidence is needed.
#[test]
fn a_clean_buffer_is_confirmed_by_its_file_on_disk() {
    let clean = Before::default();
    let same = OwnFile::Disk(Some("a\n".to_owned()));
    assert!(written(&clean, &saved(true, "a\n", same), &[]));
    let crlf = OwnFile::Disk(Some("a\r\n".to_owned()));
    assert!(written(&clean, &saved(true, "a\n", crlf), &[]));
    let other = OwnFile::Disk(Some("b\n".to_owned()));
    assert!(!written(
        &clean,
        &saved(true, "a\n", other),
        &["res://main.gd".to_owned()]
    ));
    assert!(!written(
        &clean,
        &saved(true, "a\n", OwnFile::Disk(None)),
        &[]
    ));
    assert!(!written(&clean, &saved(true, "a\n", OwnFile::Unknown), &[]));
}

/// Another program changed a clean tab's file. Godot 4.5 writes the tab
/// over it (written); 4.6 and 4.7 reload the tab from it, so tab and file
/// agree although nothing was written; 4.8 keeps both (skipped).
#[test]
fn a_clean_buffer_whose_file_changed_elsewhere() {
    let before = Before {
        changed_on_disk: Some("b\n".to_owned()),
        ..Before::default()
    };
    let disk = |t: &str| OwnFile::Disk(Some(t.to_owned()));
    assert_eq!(
        verdict(&before, &saved(true, "a\n", disk("a\n")), &[]),
        Verdict::Written
    );
    assert_eq!(
        verdict(&before, &saved(true, "b\n", disk("b\n")), &[]),
        Verdict::Reloaded
    );
    assert_eq!(
        verdict(&before, &saved(true, "a\n", disk("b\n")), &[]),
        Verdict::Skipped
    );
}

#[test]
fn a_clean_built_in_script_needs_its_scene_saved() {
    let clean = Before::default();
    let built_in = || OwnFile::BuiltIn {
        scene: "res://main.tscn".to_owned(),
    };
    assert!(written(
        &clean,
        &saved(true, "a\n", built_in()),
        &["res://main.tscn".to_owned()]
    ));
    assert!(!written(&clean, &saved(true, "a\n", built_in()), &[]));
}

// ── Steps on the engine ─────────────────────────────────────────────────

#[test]
fn w_is_answered_in_finish_with_the_written_message() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    let request = op.request.unwrap();
    assert!(
        port.h.has_pending_request(request),
        "Deferred, not answered"
    );
    turn(&mut port, op.id, godot_saves);
    assert!(port.h.has_pending_request(request));
    assert!(finish(&mut port, op.id).is_none());
    assert_eq!(port.completions, 1);
    assert!(!port.h.has_pending_request(request));
    assert_eq!(
        info_text(&port.status()),
        "\"res://main.gd\" 1L, 5B written"
    );
    assert!(finish(&mut port, op.id).is_none(), "ends once");
    assert_eq!(port.completions, 1);
    assert_eq!(with_queue(|q| q.state()), HeadState::Idle);
}

/// A clean script's `:w` on 4.8: the menu call returns true, Godot
/// emits no `resource_saved`, and the file holds the buffer.
#[test]
fn a_clean_w_with_the_file_equal_to_the_buffer_says_written() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":w<CR>");
    let mut port = MockPort::new(&mut h);
    port.disk_holds_buffer();
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, |_| true);
    assert_eq!(
        info_text(&port.status()),
        "\"res://main.gd\" 1L, 4B written"
    );
}

/// Another program changed the file and Godot's Save did not write it.
#[test]
fn a_clean_w_whose_file_differs_afterwards_is_not_written() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":w<CR>");
    let mut port = MockPort::new(&mut h);
    port.file = OwnFile::Disk(Some("changed elsewhere\n".to_owned()));
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, |_| true);
    assert_eq!(
        error_text(&port.status()),
        "not written: Godot skipped the save"
    );
}

/// Godot 4.6 and 4.7 reload a clean tab whose file changed elsewhere
/// instead of saving it: the tab then equals the file, and still nothing
/// was written.
#[test]
fn a_clean_w_that_godot_answered_with_a_reload_is_not_written() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":w<CR>");
    let mut port = MockPort::new(&mut h);
    port.disk_before = Some("changed elsewhere\n".to_owned());
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, |port| {
        port.h.godot_edit(|m| {
            let last = m.get_line_count() - 1;
            let end = m.get_line(last).chars().count() as i32;
            m.remove_text(0, 0, last, end);
            m.insert_text("changed elsewhere\n", 0, 0);
        });
        port.h.godot_save();
        port.disk_holds_buffer();
        true
    });
    assert_eq!(
        error_text(&port.status()),
        "not written: the file changed on disk and Godot reloaded it"
    );
}

#[test]
fn a_menu_call_returning_false_fails_the_op() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    assert!(matches!(
        turn(&mut port, op.id, |_| false),
        Outcome::Ran {
            activated: false,
            ..
        }
    ));
    finish(&mut port, op.id);
    assert_eq!(
        error_text(&port.status()),
        "not written: Godot's Save did not run"
    );
    assert!(!port.h.has_pending_request(op.request.unwrap()));
}

#[test]
fn a_save_godot_skipped_is_not_written() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, |_| true);
    assert_eq!(
        error_text(&port.status()),
        "not written: Godot skipped the save"
    );
}

#[test]
fn a_refused_route_acts_on_nothing() {
    for (error, want) in [
        (
            RouteError::NotCurrent,
            "not written: this tab is not the current tab of its editor",
        ),
        (
            RouteError::NoMenu,
            "E382: Cannot write, no File menu of Godot's saves this editor",
        ),
    ] {
        let mut h = Harness::deferring_files("one\n");
        h.feed("ix<Esc>:w<CR>");
        let mut port = MockPort::new(&mut h);
        port.route = Err(error);
        let op = port.enqueue().unwrap();
        turn_and_finish(&mut port, op.id, |_| panic!("no action on a refusal"));
        assert_eq!(error_text(&port.status()), want);
        reset();
    }
}

/// Edits after `:w` in the same command line land in the save, and the
/// message says so: vim-core runs the whole line before the host sees the
/// write.
#[test]
fn edits_after_w_in_the_same_command_are_named() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w | normal x<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, godot_saves);
    assert_eq!(
        info_text(&port.status()),
        "\"res://main.gd\" 1L, 4B written (includes later edits from the same command)"
    );
}

/// `:q` on a clean buffer: answered before the action, one completion, no
/// message, and nothing left in the queue or the engine.
#[test]
fn q_is_answered_before_its_close_and_leaves_the_queue_empty() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":q<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    let request = op.request.unwrap();
    let outcome = turn(&mut port, op.id, |port| {
        assert!(
            !port.h.has_pending_request(request),
            "answered before Godot frees the editor"
        );
        port.tree_exited();
        true
    });
    assert_eq!(outcome, Outcome::Closed { activated: true });
    assert!(finish(&mut port, op.id).is_none());
    assert_eq!(port.completions, 1);
    assert_eq!(port.status(), StatusMessage::None);
    assert_eq!(
        with_queue(|q| (q.state(), q.queued_len())),
        (HeadState::Idle, 0)
    );
}

/// `:w` then `:q` typed before the save ran: vim-core holds the `:q`
/// until the save is answered, so it finds the buffer saved.
#[test]
fn q_behind_a_pending_save_is_not_e37() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>:q<CR>");
    let mut port = MockPort::new(&mut h);
    let save = port.enqueue().unwrap();
    assert_eq!(
        with_queue(|q| q.queued_len()),
        0,
        "the :q waits in vim-core"
    );
    assert_eq!(port.h.pending_requests(), 1);
    assert!(turn_and_finish(&mut port, save.id, godot_saves).is_none());
    let close = port.enqueue().expect("the held :q ran after the save");
    assert_eq!(close.step, FileStep::Close);
    turn_and_finish(&mut port, close.id, |port| {
        port.tree_exited();
        true
    });
    assert!(!port.h.has_pending_request(close.request.unwrap()));
    assert_eq!(with_queue(|q| q.state()), HeadState::Idle);
}

/// `:q` typed while a save is queued, the save refused: the `:q` runs
/// when the refusal is answered, while the save still finishes, so its
/// Close is queued and decides E37 when it runs, once, closing nothing.
#[test]
fn q_behind_a_failed_save_of_another_pass_gives_one_e37_and_closes_nothing() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let save = port.enqueue().unwrap();
    port.h.feed(":q<CR>");
    assert!(port.enqueue().is_none(), "held behind the save");
    assert!(turn_and_finish(&mut port, save.id, |_| false).is_none());
    let close = port.enqueue().expect("the held :q made a Close");
    let completions = port.completions;
    turn(&mut port, close.id, |_| panic!("E37 closes nothing"));
    assert_eq!(port.completions, completions + 1);
    assert!(error_text(&port.status()).starts_with("E37"));
    assert!(finish(&mut port, close.id).is_none());
    assert_eq!(port.completions, completions + 1, "nothing more in finish");
    assert!(port.reports.is_empty());
}

#[test]
fn q_on_a_modified_buffer_with_nothing_pending_is_e37_at_once() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:q<CR>");
    assert!(h.take_file_requests().is_empty());
    assert!(error_text(h.status()).starts_with("E37"));
}

/// vim-core runs a whole `|` line in one pass and makes every request of it
/// before any is answered, so the line's requests are one batch. When the
/// first `:w` fails, Vim drops the rest of the line: the `:q` or second
/// `:w` is cancelled silently and only the save's error shows.
#[test]
fn a_failed_save_drops_the_rest_of_its_line() {
    for line in [":w | q<CR>", ":w | w<CR>"] {
        let mut h = Harness::deferring_files("one\n");
        h.feed("ix<Esc>");
        h.feed(line);
        let mut port = MockPort::new(&mut h);
        let save = port.enqueue().unwrap();
        let rest = with_queue(|q| q.queued());
        assert_eq!(rest.len(), 1, "{line}: one pass made both requests");
        let rest = rest[0].request.unwrap();
        assert!(port.h.has_pending_request(rest), "{line}");
        assert!(turn_and_finish(&mut port, save.id, |_| false).is_none());
        assert!(!port.h.has_pending_request(rest), "{line}: cancelled");
        assert_eq!(
            error_text(&port.status()),
            "not written: Godot's Save did not run",
            "{line}: the save's error, nothing from the rest"
        );
        assert_eq!(port.completions, 1, "{line}");
        assert_eq!(with_queue(|q| q.state()), HeadState::Idle, "{line}");
    }
}

/// The order of a batch cancel: the rest of the batch first, then the
/// failing op's completion, whose drain runs the keys still in typeahead.
#[test]
fn a_batch_cancel_runs_typed_keys_after_the_failing_op() {
    let mut h = Harness::deferring_files("one two\n");
    h.feed(":w | q<CR>");
    h.feed("x");
    let mut port = MockPort::new(&mut h);
    let save = port.enqueue().unwrap();
    let rest = with_queue(|q| q.queued())[0].request.unwrap();
    turn_and_finish(&mut port, save.id, |_| false);
    let calls: Vec<&str> = port.calls.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(
        calls,
        [
            format!("cancel {rest:?}").as_str(),
            format!("complete {:?}", save.request.unwrap()).as_str(),
            "after complete",
        ]
    );
    assert_eq!(port.calls[1].1, "one two\n", "no typed key ran before");
    assert_eq!(port.calls[2].1, "ne two\n", "the typed x ran after");
}

/// `:wq` with `tree_exited` during the Close: the Save is confirmed, the
/// Close answers with the written message before acting, and the detach
/// inside the action answers nothing again.
#[test]
fn wq_with_tree_exited_during_the_close() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:wq<CR>");
    let mut port = MockPort::new(&mut h);
    let save = port.enqueue().unwrap();
    assert_eq!(save.step, FileStep::SaveThenClose);
    let close = turn_and_finish(&mut port, save.id, godot_saves).expect("the Close comes next");
    assert_eq!(port.completions, 0, "the request waits for the Close");
    assert_eq!(close.request, save.request);
    turn(&mut port, close.id, |port| {
        port.tree_exited();
        true
    });
    assert_eq!(port.completions, 1);
    assert_eq!(
        info_text(&port.status()),
        "\"res://main.gd\" 1L, 5B written"
    );
    finish(&mut port, close.id);
    assert_eq!(port.completions, 1);
    assert!(!port.h.has_pending_request(save.request.unwrap()));
    assert_eq!(with_queue(|q| q.state()), HeadState::Idle);
}

/// `:x` and `ZZ` on a clean buffer close without saving; `:wq` acts the
/// same (one request kind in vim-core).
#[test]
fn x_on_a_clean_buffer_only_closes() {
    for keys in [":x<CR>", "ZZ", ":wq<CR>"] {
        let mut h = Harness::deferring_files("one\n");
        h.feed(keys);
        let mut port = MockPort::new(&mut h);
        let op = port.enqueue().unwrap();
        assert_eq!(op.step, FileStep::SaveThenClose, "{keys}");
        let outcome = turn(&mut port, op.id, |port| {
            port.tree_exited();
            true
        });
        assert_eq!(outcome, Outcome::Closed { activated: true }, "{keys}");
        assert!(finish(&mut port, op.id).is_none(), "{keys}");
        assert_eq!(port.completions, 1, "{keys}");
        assert_eq!(port.status(), StatusMessage::None, "{keys}");
    }
}

#[test]
fn update_saves_only_an_unsaved_tab() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":up<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    assert_eq!(op.step, FileStep::Update);
    let outcome = turn(&mut port, op.id, |_| panic!("nothing to write"));
    assert_eq!(outcome, Outcome::Done);
    assert!(finish(&mut port, op.id).is_none());
    assert_eq!(port.completions, 1);
    assert_eq!(port.status(), StatusMessage::None, "Vim says nothing");

    port.h.feed("ix<Esc>:up<CR>");
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, godot_saves);
    assert_eq!(
        info_text(&port.status()),
        "\"res://main.gd\" 1L, 5B written"
    );
}

#[test]
fn wa_names_every_tab_left_unsaved() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":wa<CR>");
    let mut port = MockPort::new(&mut h);
    port.unsaved = vec!["res://t.gdshader".to_owned()];
    let op = port.enqueue().unwrap();
    assert_eq!(op.step, FileStep::SaveAll);
    turn_and_finish(&mut port, op.id, |_| true);
    assert_eq!(error_text(&port.status()), "not written: res://t.gdshader");

    port.unsaved.clear();
    port.h.feed(":wa<CR>");
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, |_| true);
    assert_eq!(port.status(), StatusMessage::None);
    assert!(!port.h.has_pending_request(op.request.unwrap()));
}

/// `:close` and `<C-w>c`: vim-core answers `CloseWindow` itself, so the
/// Close has no request; E37 goes to the status bar.
#[test]
fn close_is_queued_without_a_request() {
    for keys in [":close<CR>", "<C-w>c", "<C-w>q"] {
        let mut h = Harness::deferring_files("one\n");
        h.feed(keys);
        let mut port = MockPort::new(&mut h);
        let op = port.enqueue().unwrap_or_else(|| panic!("{keys}"));
        assert_eq!((op.step, op.request), (FileStep::Close, None), "{keys}");
        let outcome = turn(&mut port, op.id, |port| {
            port.tree_exited();
            true
        });
        assert_eq!(outcome, Outcome::Closed { activated: true }, "{keys}");
        finish(&mut port, op.id);
        assert_eq!(port.completions, 0, "{keys}");
    }
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:close<CR>");
    assert!(h.take_file_requests().is_empty());
    assert!(error_text(h.status()).starts_with("E37"));
}

#[test]
fn a_close_godot_did_not_run_is_reported() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":q<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, |_| false);
    assert_eq!(port.reports, ["not closed: Godot's Close did not run"]);
}

/// A key typed between `:q` and its frame runs when the Close is answered,
/// before Godot closes the tab: the detach the Close causes still runs the
/// Esc pipeline.
#[test]
fn a_detach_during_a_close_runs_the_esc_pipeline() {
    let mut h = Harness::deferring_files("one two\n");
    h.feed(":q<CR>v");
    assert!(h.mode().is_normal(), "the v waits for the :q");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    turn(&mut port, op.id, |port| {
        assert!(
            port.h.mode().is_visual(),
            "the v ran when the :q was answered"
        );
        port.tree_exited();
        true
    });
    assert!(port.h.mode().is_normal());
    reset();
}

/// Ops queued behind a Close of the same editor go with its detach. A
/// `:w` typed after the `:q` runs when the Close is answered, and its save
/// is queued before Godot closes the tab (`prepare_file_op`).
#[test]
fn ops_behind_a_close_go_with_its_detach() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":q<CR>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let close = port.enqueue().unwrap();
    assert_eq!(port.h.pending_requests(), 1, "the :w waits for the :q");
    let mut behind = None;
    turn(&mut port, close.id, |port| {
        assert!(port.enqueue().is_none());
        behind = with_queue(|q| q.queued()).first().and_then(|op| op.request);
        port.tree_exited();
        true
    });
    let behind = behind.expect("the held :w was queued behind the Close");
    assert!(!port.h.has_pending_request(behind), "cancelled silently");
    assert!(finish(&mut port, close.id).is_none());
}

/// Panic recovery while an op is Finishing: the queue is cancelled, and
/// the late `finish_file_op` and runner do nothing.
#[test]
fn panic_recovery_while_finishing() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w | w<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    turn(&mut port, op.id, godot_saves);
    let cancelled = with_queue(FileQueue::cancel_all);
    assert_eq!(cancelled.len(), 2);
    for c in &cancelled {
        port.h.remove_file_request(c.request.unwrap());
    }
    assert!(finish(&mut port, op.id).is_none());
    assert_eq!(port.completions, 0);
    assert_eq!(with_queue(|q| fire(q, op.id, false)), Fire::Stale);
    assert_eq!(with_queue(|q| q.state()), HeadState::Idle);
    assert!(!pending_for(editor()));
}

/// A panic inside the Godot action still ends the op: the flag clears, the
/// request gets its error, and a `:w` typed behind it runs and is queued.
#[test]
fn a_panic_in_the_action_ends_the_op_and_the_next_runs() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let save = port.enqueue().unwrap();
    port.h.feed(":w<CR>");
    assert!(port.enqueue().is_none(), "held behind the save");
    let Fire::Run(op) = with_queue(|q| fire(q, save.id, false)) else {
        panic!("not armed");
    };
    let Prepared::Act(act) = prepare(&mut port, &op) else {
        panic!("no action");
    };
    let outcome = run_guarded(act, |()| -> bool { panic!("in the action") });
    assert!(!in_flight());
    assert!(with_queue(|q| q.ended(save.id, outcome)));
    assert!(finish(&mut port, save.id).is_none());
    let next = port.enqueue().expect("the held :w runs next");
    assert_eq!(
        error_text(&port.status()),
        "not written: Godot's Save did not run"
    );
    assert!(!port.h.has_pending_request(save.request.unwrap()));

    let Fire::Run(op) = with_queue(|q| fire(q, next.id, false)) else {
        panic!("not armed");
    };
    let outcome = match prepare(&mut port, &op) {
        Prepared::Act(act) => run_guarded(act, |()| -> bool { panic!("in the action") }),
        Prepared::Done(outcome) => outcome,
        _ => panic!("no action"),
    };
    assert!(with_queue(|q| q.ended(next.id, outcome)));
    assert!(finish(&mut port, next.id).is_none());
    assert_eq!(with_queue(|q| q.state()), HeadState::Idle);
}

/// Panic recovery, exit and disable: a Running head and the held attach
/// and detach go, and the next request arms at once.
#[test]
fn cancel_all_leaves_the_queue_usable() {
    reset();
    let mut held = HeldCalls::default();
    let q_req = |n| with_queue(|q| q.request(req(n, FileStep::Save, editor()), n));
    let op = q_req(1).unwrap();
    assert!(q_req(2).is_none());
    assert!(with_queue(|q| q.begin(op.id)).is_some());
    held.hold(HeldCall::Attach(7));
    held.hold(HeldCall::Detach);
    assert_eq!(cancel_all(&mut held).len(), 2);
    assert!(held.take().is_empty());
    assert_eq!(with_queue(|q| q.state()), HeadState::Idle);
    assert!(!with_queue(|q| q.ended(op.id, Outcome::Done)), "a late end");
    let next = q_req(3).expect("armed at once");
    assert_eq!(with_queue(|q| q.state()), HeadState::Armed(next.id));
    reset();
}

/// The tab changed between the request and its frame: refuse, act on
/// nothing.
#[test]
fn an_op_whose_editor_is_no_longer_attached_is_refused() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>");
    let mut port = MockPort::new(&mut h);
    port.attached = Some(other_editor());
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, |_| panic!("no action"));
    assert_eq!(
        error_text(&port.status()),
        "not written: the tab changed before Godot's Save ran"
    );
}

// ── Tab switches ────────────────────────────────────────────────────────

/// `:w | bn`: the switch waits behind the save, so the save writes the tab
/// it was typed in, then the switch runs.
#[test]
fn w_bar_bn_saves_then_switches() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w | bn<CR>");
    assert_eq!(h.inline_switches(), 0, "not switched inside the key");
    let mut port = MockPort::new(&mut h);
    let save = port.enqueue().unwrap();
    let switch = turn_and_finish(&mut port, save.id, |port| {
        assert_eq!(port.attached, Some(editor()), "saved before the switch");
        godot_saves(port)
    })
    .unwrap();
    assert_eq!(switch.step, FileStep::Switch);
    let request = switch.request.unwrap();
    assert!(port.h.has_pending_request(request));
    assert!(turn_and_finish(&mut port, switch.id, |_| panic!("no Godot action")).is_none());
    assert_eq!(port.attached, Some(other_editor()));
    assert!(!port.h.has_pending_request(request));
}

/// `:w | bn | w`: the second save takes the tab attached after the switch.
#[test]
fn an_op_behind_a_switch_saves_the_tab_switched_to() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w | bn | w<CR>");
    let mut port = MockPort::new(&mut h);
    let first = port.enqueue().unwrap();
    assert!(!first.retarget);
    let switch = turn_and_finish(&mut port, first.id, godot_saves).unwrap();
    let second = turn_and_finish(&mut port, switch.id, |_| unreachable!()).unwrap();
    assert!(second.retarget);
    turn_and_finish(&mut port, second.id, godot_saves);
    assert!(
        info_text(&port.status()).ends_with("written"),
        "{:?}",
        port.status()
    );
    assert_eq!(with_queue(|q| q.state()), HeadState::Idle);
}

/// `:bn | w` with nothing queued: the switch runs inside the key, and the
/// save takes the tab attached when it runs.
#[test]
fn a_save_after_an_inline_switch_retargets() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":bn | w<CR>");
    assert_eq!(h.inline_switches(), 1);
    let mut port = MockPort::new(&mut h);
    port.attached = Some(other_editor());
    port.disk_holds_buffer();
    let op = port.enqueue().unwrap();
    assert!(op.retarget);
    turn_and_finish(&mut port, op.id, |_| true);
    assert!(info_text(&port.status()).ends_with("written"));
}

/// The new tab attaches a frame or more after the switch: the op behind it
/// waits, at most `MAX_WAITS` frames, then is refused.
#[test]
fn an_op_behind_a_switch_waits_for_the_attach() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":bn | w<CR>");
    let mut port = MockPort::new(&mut h);
    port.route = Err(RouteError::NotCurrent);
    let op = port.enqueue().unwrap();
    for waited in 0..MAX_WAITS {
        let Fire::Run(running) = with_queue(|q| fire(q, op.id, false)) else {
            panic!("armed again after {waited} waits");
        };
        assert!(matches!(prepare(&mut port, &running), Prepared::Wait));
        assert!(with_queue(|q| q.wait(op.id)));
    }
    turn_and_finish(&mut port, op.id, |_| panic!("refused"));
    assert_eq!(
        error_text(&port.status()),
        "not written: this tab is not the current tab of its editor"
    );
}

/// A switch that fails (`E87` past the last buffer) drops the rest of its
/// line.
#[test]
fn a_failed_switch_drops_the_rest_of_its_line() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w | bn | q<CR>");
    let mut port = MockPort::new(&mut h);
    port.switch_to = Err("E87: Cannot go beyond last buffer".to_owned());
    let save = port.enqueue().unwrap();
    let switch = turn_and_finish(&mut port, save.id, godot_saves).unwrap();
    let close = with_queue(|q| q.queued())[0].request.unwrap();
    assert!(turn_and_finish(&mut port, switch.id, |_| unreachable!()).is_none());
    assert!(!port.h.has_pending_request(close));
    assert_eq!(port.attached, Some(editor()), "nothing closed or switched");
}

// ── :q! behind a write ──────────────────────────────────────────────────

/// `:w | q!`, `:w<CR>:q!<CR>` and a mapping of it: the discard runs behind
/// the write, so Godot's Save writes the buffer first and only then does
/// the discard put the written file back and close, as Vim runs a `|` line
/// and a mapping in order (`ex_docmd.c` `do_one_cmd`). The `|` line queues
/// both at once; otherwise vim-core holds the `:q!` until the write is
/// answered, and it is queued then, behind the finishing save.
#[test]
fn a_discard_runs_behind_the_write_before_it() {
    for (keys, one_line) in [
        (":w | q!<CR>", true),
        (":w<CR>:q!<CR>", false),
        ("gW", false),
    ] {
        let mut h = Harness::deferring_files("one\n");
        h.source_between_entries("nnoremap gW :w<CR>:q!<CR>");
        h.feed("ix<Esc>");
        h.feed(keys);
        let mut port = MockPort::new(&mut h);
        let save = port.enqueue().unwrap_or_else(|| panic!("{keys}"));
        assert_eq!(save.step, FileStep::Save, "{keys}");
        let queued = with_queue(|q| q.queued());
        assert_eq!(queued.len(), usize::from(one_line), "{keys}");
        let discard = turn_and_finish(&mut port, save.id, godot_saves)
            .or_else(|| port.enqueue())
            .unwrap_or_else(|| panic!("{keys}: no discard"));
        assert_eq!(discard.step, FileStep::Discard, "{keys}");
        if one_line {
            assert_eq!(discard.id, queued[0].id, "{keys}");
        }
        assert_eq!(
            port.file,
            OwnFile::Disk(Some("xone\n".to_owned())),
            "{keys}: written before the discard"
        );
        let outcome = turn(&mut port, discard.id, |port| {
            port.tree_exited();
            true
        });
        assert_eq!(outcome, Outcome::Closed { activated: true }, "{keys}");
        assert!(finish(&mut port, discard.id).is_none(), "{keys}");
        let calls: Vec<&str> = port.calls.iter().map(|(c, _)| c.as_str()).collect();
        let saved = format!("complete {:?}", save.request.unwrap());
        let at = |call: &str| {
            calls
                .iter()
                .position(|c| *c == call)
                .unwrap_or_else(|| panic!("no {call}: {calls:?}"))
        };
        assert!(
            at(&saved) < at("discard"),
            "{keys}: the write is answered first: {calls:?}"
        );
        assert!(!port.h.has_pending_request(discard.request.unwrap()));
        assert_eq!(with_queue(|q| q.state()), HeadState::Idle, "{keys}");
    }
}

/// `:q!` with nothing queued is answered inside the key, as before.
#[test]
fn a_discard_with_nothing_queued_stays_in_the_key() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:q!<CR>");
    assert!(h.take_file_requests().is_empty());
    assert!(h
        .requests()
        .iter()
        .any(|r| matches!(r, HostRequest::Quit { force: true, .. })));
}

/// A write that fails drops the `:q!` after it: the buffer is kept.
#[test]
fn a_failed_write_keeps_the_buffer_from_the_discard_after_it() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w | q!<CR>");
    let mut port = MockPort::new(&mut h);
    let save = port.enqueue().unwrap();
    let discard = with_queue(|q| q.queued())[0].request.unwrap();
    assert!(turn_and_finish(&mut port, save.id, |_| false).is_none());
    assert!(!port.h.has_pending_request(discard), "cancelled");
    assert!(port.calls.iter().all(|(c, _)| c != "discard"));
    assert!(port.is_modified(), "the edit is still there");
}

/// A discard Godot cannot undo (a built-in script) is refused and closes
/// nothing.
#[test]
fn a_refused_discard_closes_nothing() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w | q!<CR>");
    let mut port = MockPort::new(&mut h);
    port.discard_error = Some(HostError::BuiltInDiscard.to_string());
    let save = port.enqueue().unwrap();
    let discard = turn_and_finish(&mut port, save.id, godot_saves).unwrap();
    turn_and_finish(&mut port, discard.id, |_| panic!("nothing to close"));
    assert_eq!(
        error_text(&port.status()),
        HostError::BuiltInDiscard.to_string()
    );
    assert!(!port.h.has_pending_request(discard.request.unwrap()));
}

/// The name of every `#[func]` in `src`.
fn func_names(src: &str) -> Vec<String> {
    let lines: Vec<&str> = src.lines().collect();
    let mut names = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !line.trim_start().starts_with("#[func") {
            continue;
        }
        let signature = lines[i + 1..]
            .iter()
            .find(|l| {
                let t = l.trim_start();
                !(t.is_empty() || t.starts_with("#[") || t.starts_with("//"))
            })
            .unwrap_or_else(|| panic!("no signature after the #[func] at line {}", i + 1));
        let head = &signature[signature
            .find("fn ")
            .unwrap_or_else(|| panic!("not a signature: {signature}"))
            + 3..];
        names.push(head.split(['(', '<']).next().unwrap_or_default().to_owned());
    }
    names
}

#[test]
fn func_names_reads_wrapped_and_attributed_signatures() {
    let src = "    #[func]\n    pub fn a(&mut self) {}\n\n    #[func]\n    \
               #[inline] // Gd<T>\n    fn b(\n        &mut self,\n    ) {}\n";
    assert_eq!(func_names(src), ["a", "b"]);
}

/// Source ratchet: every `#[func]` of the plugin is listed as gated, with
/// its kind, or ungated, so a new handler has to take a side. The gated
/// ones call `gated` with their kind; the ungated ones never call it.
#[test]
fn plugin_handlers_check_the_flag_they_should() {
    let src = include_str!("../mod.rs");
    let src = src
        .split_once("\n#[cfg(test)]")
        .map_or(src, |(head, _)| head);
    let body = |name: &str| {
        let start = src
            .find(&format!("fn {name}("))
            .unwrap_or_else(|| panic!("{name}"));
        let rest = &src[start..];
        let end = rest[1..].find("\n    fn ").map_or(rest.len(), |e| e + 1);
        &rest[..end]
    };
    let gated_handlers = [
        ("on_text_changed", "Handler::TextPoke"),
        ("on_text_set", "Handler::TextPoke"),
        ("on_caret_changed", "Handler::CaretPoke"),
        ("on_pointer_released", "Handler::CaretPoke"),
        ("on_mapping_timeout", "Handler::MappingTimeout"),
        ("perform_attach", "Handler::Attach"),
        ("perform_detach", "Handler::Detach"),
    ];
    let ungated = [
        // Close frees the editor inside the action; the detach must run.
        "on_attached_editor_tree_exited",
        // Only record a save.
        "on_resource_saved",
        "on_scene_saved",
        // The queue's own end.
        "finish_file_op",
        // Reach the engine only through a gated handler or a deferred
        // attach or detach.
        "on_window_input",
        "on_go_back_requested",
        "on_script_changed",
        "rediscover_and_attach",
        "on_focus_changed",
        "on_window_visibility_changed",
        "on_child_entered_tree",
        "on_wrapper_tree_exited",
        "evict_stale_wrappers",
        "on_floating_window_focused",
        // Enter no engine pass.
        "on_completion_timeout",
        "on_panel_timeout",
        "on_editor_focus_exited",
        "on_scrollbar_changed",
        "on_editor_draw",
        "on_fs_prompt_submitted",
        "on_fs_prompt_gui_input",
        "on_config_saved",
        "on_settings_changed",
        "on_project_settings_changed",
        "on_editor_settings_notified",
        "on_editor_theme_changed",
        "flush_key_notices",
        // Reads counters.
        "debug_undo_counters",
    ];
    let mut funcs = func_names(src);
    funcs.sort();
    let mut listed: Vec<String> = gated_handlers
        .iter()
        .map(|(name, _)| *name)
        .chain(["handle_gui_input"])
        .chain(ungated)
        .map(str::to_owned)
        .collect();
    listed.sort();
    assert_eq!(
        funcs, listed,
        "every #[func] of the plugin is listed as gated or ungated"
    );
    for (name, handler) in gated_handlers {
        assert!(
            body(name).contains(&format!("gated({handler})")),
            "{name} must check gated({handler})"
        );
    }
    for name in ungated {
        assert!(!body(name).contains("gated("), "{name} must not be gated");
    }
    // Key passes go through `key_pass`, which checks `gated(Handler::Key)`.
    assert!(body("handle_gui_input").contains("self.run_key_pass("));
    assert!(body("run_key_pass").contains("Self::recover_controller_from_panic"));
    let input = include_str!("../input.rs");
    let early = &input[input.find("fn early_route(").expect("early_route")..];
    let early = &early[..early.find("\n    }\n").expect("end of early_route")];
    assert!(early.contains("self.run_key_pass("), "{early}");
    assert!(!early.contains("panic_guard("));
    let own = include_str!("../file_ops.rs");
    let pass = &own[own.find("fn key_pass<").expect("key_pass")..];
    let pass = &pass[..pass.find("\n}\n").expect("end of key_pass")];
    assert!(pass.contains("gated(Handler::Key)"));
    let sync = include_str!("../../controller/sync.rs");
    assert!(
        !sync.contains("in_flight"),
        "begin_entry never checks the flag"
    );
}

// ── :e!, :saveall, :savescene, a built-in :w ────────────────────────────

/// `:e!` waits for the queue, then is one undo node: `u` brings the
/// discarded text back.
#[test]
fn e_bang_runs_after_the_pass_as_one_undo_node() {
    let mut h = Harness::deferring_files("one\ntwo");
    h.feed("x:e! %<CR>");
    assert_eq!(h.text(), "ne\ntwo", "nothing reloaded inside the key");
    let mut port = MockPort::new(&mut h);
    port.reload_disk = Some("one\ntwo".to_owned());
    let op = port.enqueue().unwrap();
    assert_eq!(op.step, FileStep::Reload);
    turn_and_finish(&mut port, op.id, |_| unreachable!("no Godot action"));
    assert_eq!(info_text(&port.status()), "\"res://main.gd\" 2L, 7B");
    assert!(!port.is_modified());
    assert_eq!(port.calls[0].0, "reload", "reloaded before the answer");
    port.h.feed("u");
    assert_eq!(port.h.text(), "ne\ntwo");
}

#[test]
fn e_bang_with_an_unreadable_file_changes_nothing() {
    let mut h = Harness::deferring_files("one\ntwo");
    h.feed("x:e! %<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, |_| unreachable!());
    assert_eq!(
        error_text(&port.status()),
        "E484: Can't open file \"res://main.gd\""
    );
    assert_eq!(port.h.text(), "ne\ntwo");
    assert!(port.is_modified());
}

#[test]
fn e_bang_for_a_tab_no_longer_attached_is_refused() {
    let mut h = Harness::deferring_files("one\ntwo");
    h.feed("x:e! %<CR>");
    let mut port = MockPort::new(&mut h);
    port.reload_disk = Some("one\ntwo".to_owned());
    port.attached = Some(other_editor());
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, |_| unreachable!());
    assert!(port.calls.iter().all(|(call, _)| call != "reload"));
    assert!(!port.h.has_pending_request(op.request.unwrap()));
}

/// The clean-buffer rule holds after `:e!`: the buffer equals the file, so
/// a clean `:w` is written; neither the reload nor that `:w` is a save
/// point.
#[test]
fn a_clean_w_after_e_bang_is_confirmed_by_the_disk_text() {
    let mut h = Harness::deferring_files("one\ntwo");
    h.feed("x:e! %<CR>");
    let mut port = MockPort::new(&mut h);
    port.reload_disk = Some("one\ntwo".to_owned());
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, |_| unreachable!());
    port.h.feed(":w<CR>");
    port.disk_before = Some("one\ntwo".to_owned());
    port.file = OwnFile::Disk(Some("one\ntwo".to_owned()));
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, |_| true);
    assert_eq!(
        info_text(&port.status()),
        "\"res://main.gd\" 2L, 7B written"
    );
    port.h.feed("x");
    assert_eq!(port.h.steps_to_save(1), None);
}

#[test]
fn saveall_runs_from_the_queue_with_the_flag_set() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":saveall<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    assert_eq!(op.step, FileStep::SaveScenes);
    let outcome = turn(&mut port, op.id, |_| {
        assert!(gated(Handler::Key), "keys wait while the dialog shows");
        assert!(!gated(Handler::Evidence));
        true
    });
    assert_eq!(outcome, Outcome::Scenes { saved: true });
    finish(&mut port, op.id);
    assert!(!port.h.has_pending_request(op.request.unwrap()));
    assert!(!matches!(port.status(), StatusMessage::Error(_)));
}

#[test]
fn a_failed_savescene_says_so() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":savescene<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    assert_eq!(op.step, FileStep::SaveScene);
    turn_and_finish(&mut port, op.id, |_| false);
    assert_eq!(error_text(&port.status()), "E514: Failed to save scene");
}

fn tab(id: i64, path: &str, saved_version: u32) -> TabMark {
    TabMark {
        editor: InstanceId::from_i64(id),
        path: path.to_owned(),
        saved_version,
    }
}

/// A built-in script's Save saves its scene and every unsaved open script:
/// the message names each file Godot wrote besides the script.
#[test]
fn a_built_in_w_names_every_other_file_godot_wrote() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("x:w<CR>");
    let mut port = MockPort::new(&mut h);
    port.built_in = true;
    port.tabs = vec![tab(2, "res://other.gd", 3), tab(3, "res://b.gd", 5)];
    let op = port.enqueue().unwrap();
    turn_and_finish(&mut port, op.id, |port| {
        port.h.godot_save();
        port.file = OwnFile::BuiltIn {
            scene: "res://main.tscn".to_owned(),
        };
        port.tabs[0].saved_version = 4;
        true
    });
    assert_eq!(
        info_text(&port.status()),
        "\"res://main.gd\" 1L, 3B written; Godot also saved res://main.tscn, res://other.gd"
    );
}

#[test]
fn written_since_names_each_moved_tab_once() {
    let before = [
        tab(2, "res://a.gd", 1),
        tab(3, "res://b.gd", 1),
        tab(4, "res://a.gd", 2),
    ];
    let after = [
        tab(2, "res://a.gd", 2),
        tab(3, "res://b.gd", 1),
        tab(4, "res://a.gd", 3),
        tab(5, "res://new.gd", 1),
    ];
    assert_eq!(written_since(&before, &after), ["res://a.gd"]);
}

// ── Keys held behind a file request ─────────────────────────────────────

fn holds_for_a_file(h: &Harness) -> bool {
    h.engine().key_hold() == Some(vim_core::keymap::KeyHold::FileRequest)
}

/// A key typed while a save is armed waits in vim-core and runs after the
/// save is answered, so the save writes the text from before it.
#[test]
fn a_key_typed_while_an_op_is_armed_runs_after_it() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let save = port.enqueue().unwrap();
    port.h.feed("x");
    assert_eq!(port.h.text(), "xone\n", "the x waits");
    assert!(holds_for_a_file(port.h));
    assert!(turn_and_finish(&mut port, save.id, godot_saves).is_none());
    assert_eq!(port.file, OwnFile::Disk(Some("xone\n".to_owned())));
    assert_eq!(port.h.text(), "one\n", "the x ran after the save");
    assert!(!port.h.engine().holds_keys());
}

/// `:w | bn | w`: three requests, one batch; a typed key waits for the
/// whole line, until the last save is answered.
#[test]
fn a_typed_key_waits_for_every_request_of_the_line() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w | bn | w<CR>");
    h.feed("x");
    let mut port = MockPort::new(&mut h);
    let first = port.enqueue().unwrap();
    let switch = turn_and_finish(&mut port, first.id, godot_saves).unwrap();
    assert!(holds_for_a_file(port.h), "after the first save");
    let second = turn_and_finish(&mut port, switch.id, |_| unreachable!()).unwrap();
    assert!(holds_for_a_file(port.h), "after the switch");
    port.h.leave_buffer();
    assert_eq!(
        port.h.text(),
        "xone\n",
        "the detach keeps keys the retarget holds"
    );
    turn_and_finish(&mut port, second.id, godot_saves);
    assert_eq!(port.h.text(), "one\n", "the x ran after the last save");
}

/// Cancelling the last request that holds keys runs them, as `fail` relies
/// on.
#[test]
fn cancelling_the_last_request_runs_the_held_keys() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":w<CR>x");
    let mut port = MockPort::new(&mut h);
    let save = port.enqueue().unwrap();
    assert_eq!(port.h.text(), "one\n");
    port.cancel(save.request.unwrap());
    assert_eq!(port.h.text(), "ne\n");
    assert!(!port.h.engine().holds_keys());
}

/// An op dropped without an answer (exit, disable, panic recovery, a
/// detach) drops the keys typed behind it once no request holds them, so
/// they cannot run later on the next key.
#[test]
fn a_dropped_op_drops_the_keys_typed_behind_it() {
    let mut h = Harness::deferring_files("one\ntwo\n");
    h.feed("ix<Esc>:w | w<CR>dd");
    let mut port = MockPort::new(&mut h);
    port.enqueue().unwrap();
    let ops = with_queue(FileQueue::cancel_all);
    assert_eq!(ops.len(), 2);
    port.h.remove_file_request(ops[0].request.unwrap());
    assert!(holds_for_a_file(port.h), "the second still holds");
    port.h.remove_file_request(ops[1].request.unwrap());
    assert!(!port.h.engine().has_pending_keys(), "the dd went with it");
    port.h.feed("x");
    assert_eq!(port.h.text(), "one\ntwo\n", "only the new x ran");
}

/// Leaving the buffer with keys left behind a request that was forgotten
/// drops them.
#[test]
fn leaving_the_buffer_drops_keys_no_request_holds() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":w<CR>x");
    let id = h.take_file_requests()[0].request.unwrap();
    assert!(h.engine().has_pending_keys());
    h.leave_buffer();
    assert!(holds_for_a_file(&h), "a pending request keeps its keys");
    h.remove_file_request(id);
    h.leave_buffer();
    assert!(!h.engine().has_pending_keys());
    assert_eq!(h.text(), "one\n");
}

/// An emergency reset while a save waits (panic recovery, a set text
/// outside Normal) drops the held keys and the barrier; the late answer
/// finds nothing pending and the next key runs alone.
#[test]
fn an_emergency_reset_ends_the_hold() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":w<CR>x");
    let id = h.take_file_requests()[0].request.unwrap();
    h.emergency_reset();
    assert!(!h.engine().holds_keys());
    assert!(!h.complete_file_request(&HostResult::Success { id, message: None }));
    h.feed("x");
    assert_eq!(h.text(), "ne\n");
}

/// Visual `<C-w>`: vim-core ends Visual before the window command, so the
/// selection is gone when the command runs (Vim `do_window()`).
#[test]
fn a_visual_window_command_ends_visual_first() {
    for keys in ["vj<C-w>s", "vj<C-w>l"] {
        let mut h = Harness::new("one\ntwo\n");
        h.feed(keys);
        assert!(h.mode().is_normal(), "{keys}");
        assert_eq!(h.selection(), None, "{keys}");
    }
}

/// `ifoo<C-o>:w<CR>` with the tab switched while the save runs: the Insert
/// is back at once, and the detach, held until the save ends, leaves it
/// with its record, so `.` types foo in the next editor.
#[test]
fn a_held_detach_after_ctrl_o_w_keeps_the_insert_for_dot() {
    let mut h = Harness::deferring_files("\tabc\n\tdef\n");
    h.place_caret(0, 1);
    h.feed("ifoo<C-o>:w<CR>");
    {
        let mut port = MockPort::new(&mut h);
        let op = port.enqueue().unwrap();
        turn_and_finish(&mut port, op.id, godot_saves);
    }
    assert_eq!(h.engine().mode(), vim_core::primitives::Mode::Insert);
    h.escape_pipeline();
    assert_eq!(h.engine().mode(), vim_core::primitives::Mode::Normal);
    h.feed("j0.");
    assert_eq!(h.text(), "\tfooabc\nfoo\tdef\n");
    assert_eq!(h.engine().mode(), vim_core::primitives::Mode::Normal);
    reset();
}

/// A detach while Insert `<C-o>` waits for its command ends the Insert it
/// would return to (normal.c `nv_esc()` clears `restart_edit`), so the
/// next editor's first key is a Normal key.
#[test]
fn a_detach_after_ctrl_o_ends_the_insert_it_returns_to() {
    let mut h = Harness::new("\tabc\n\tdef\n");
    h.place_caret(0, 1);
    h.feed("ifoo<C-o>");
    assert!(h.engine().state().return_to().is_some());
    h.escape_pipeline();
    assert_eq!(h.engine().mode(), vim_core::primitives::Mode::Normal);
    assert!(h.engine().state().return_to().is_none());
    h.feed("j0.");
    assert_eq!(h.text(), "\tfooabc\nfoo\tdef\n");
    assert_eq!(h.engine().mode(), vim_core::primitives::Mode::Normal);
}
