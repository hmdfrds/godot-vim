//! The queue, the runner's steps and the in-flight flag, on vim-core's
//! engine through `Harness` (`MockHost` answers `:w`, `:q` and `:wq`
//! `Deferred` as `GodotHost` does). The Godot action is a closure.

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
        request: HostRequestId::new(n),
        step,
        editor,
    }
}

/// The plugin side of the steps over a `Harness`.
struct MockPort<'h> {
    h: &'h mut Harness,
    attached: Option<InstanceId>,
    route: Result<(), RouteError>,
    completions: usize,
    reports: Vec<String>,
}

impl<'h> MockPort<'h> {
    fn new(h: &'h mut Harness) -> Self {
        Self {
            h,
            attached: Some(editor()),
            route: Ok(()),
            completions: 0,
            reports: Vec::new(),
        }
    }

    /// The deferred requests of the last keys, into the queue, as
    /// `enqueue_file_requests` does. Returns the op armed now, if any.
    fn enqueue(&mut self) -> Option<Op> {
        let mut armed = None;
        for request in self.h.take_file_requests() {
            if let Some(op) = with_queue(|q| q.request(request)) {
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
            self.h.remove_file_request(op.request);
        }
    }

    fn status(&self) -> StatusMessage {
        self.h.status().clone()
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

    fn complete(&mut self, result: &HostResult) -> bool {
        self.completions += 1;
        if self.attached.is_some() {
            self.h.complete_file_request(result)
        } else {
            self.h.remove_file_request(result.id())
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
        })
    }

    fn report(&mut self, error: &str) {
        self.reports.push(error.to_owned());
    }
}

/// One runner turn: fire, prepare, act, end. Returns the outcome.
fn turn(port: &mut MockPort<'_>, id: u64, act: impl FnOnce(&mut MockPort<'_>) -> bool) -> Outcome {
    let Fire::Run(op) = with_queue(|q| fire(q, id, false)) else {
        panic!("op {id} is not armed: {:?}", with_queue(|q| q.state()));
    };
    let outcome = match prepare(port, &op) {
        Prepared::Act(()) => run(&op, (), |()| act(port)),
        Prepared::Done(outcome) => outcome,
    };
    assert!(with_queue(|q| q.ended(id, outcome.clone())));
    assert_eq!(with_queue(|q| q.state()), HeadState::Finishing(id));
    assert!(!in_flight(), "the flag is clear while Finishing");
    outcome
}

/// Godot's Save on a modified buffer: it tags the saved version.
fn godot_saves(port: &mut MockPort<'_>) -> bool {
    port.h.godot_save();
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

// ── The queue ───────────────────────────────────────────────────────────

#[test]
fn ops_run_in_request_order() {
    let mut q = FileQueue::default();
    let first = q.request(req(1, FileStep::Save, editor())).unwrap();
    assert!(q.request(req(2, FileStep::Close, editor())).is_none());
    assert!(q.request(req(3, FileStep::Save, other_editor())).is_none());
    let mut order = vec![first.request];
    let mut id = first.id;
    while let Some(op) = {
        q.begin(id);
        q.ended(id, Outcome::Ran { activated: true });
        q.end(id, None)
    } {
        order.push(op.request);
        id = op.id;
    }
    assert_eq!(
        order,
        [1, 2, 3].map(HostRequestId::new),
        "first in, first out"
    );
    assert_eq!(q.state(), HeadState::Idle);
}

#[test]
fn a_detach_cancels_only_the_queued_ops_of_its_editor() {
    let mut q = FileQueue::default();
    let head = q.request(req(1, FileStep::Close, editor())).unwrap();
    q.request(req(2, FileStep::Save, editor()));
    q.request(req(3, FileStep::Save, other_editor()));
    q.request(req(4, FileStep::Close, editor()));
    q.begin(head.id);
    let gone: Vec<_> = q
        .cancel_queued_for(editor())
        .into_iter()
        .map(|op| op.request)
        .collect();
    assert_eq!(gone, [2, 4].map(HostRequestId::new));
    assert_eq!(
        q.state(),
        HeadState::Running(head.id),
        "the op whose action caused the detach stays"
    );
    assert_eq!(q.queued_len(), 1);
    assert!(q.pending_for(other_editor()));
}

/// A second `:w` while the first op is Armed, and another while it is
/// Finishing: each waits for the first op's `finish_file_op`.
#[test]
fn requests_while_armed_or_finishing_run_after_the_head() {
    let mut q = FileQueue::default();
    let first = q.request(req(1, FileStep::Save, editor())).unwrap();
    assert!(
        q.request(req(2, FileStep::Save, editor())).is_none(),
        "Armed"
    );
    assert_eq!(q.state(), HeadState::Armed(first.id));
    q.begin(first.id);
    q.ended(first.id, Outcome::Ran { activated: true });
    assert!(
        q.request(req(3, FileStep::Save, editor())).is_none(),
        "Finishing"
    );
    assert_eq!(q.state(), HeadState::Finishing(first.id));
    let second = q.end(first.id, None).unwrap();
    assert_eq!(second.request, HostRequestId::new(2));
    assert_eq!(q.state(), HeadState::Armed(second.id));
    assert_eq!(q.queued_len(), 1);
}

/// Godot's progress dialog runs `Main::iteration` inside an action, which
/// emits `process_frame` again: a runner firing then does nothing.
#[test]
fn a_runner_from_a_nested_frame_does_not_act() {
    let mut q = FileQueue::default();
    let op = q.request(req(1, FileStep::Save, editor())).unwrap();
    assert!(matches!(fire(&mut q, op.id, false), Fire::Run(_)));
    assert_eq!(fire(&mut q, op.id, false), Fire::Stale);
    assert_eq!(fire(&mut q, op.id + 1, false), Fire::Stale);
    assert_eq!(q.state(), HeadState::Running(op.id));
}

/// A runner that fires while a key pass holds the plugin waits a frame.
#[test]
fn a_runner_inside_a_key_pass_rearms() {
    let mut q = FileQueue::default();
    let op = q.request(req(1, FileStep::Save, editor())).unwrap();
    assert_eq!(fire(&mut q, op.id, true), Fire::Rearm);
    assert_eq!(q.state(), HeadState::Armed(op.id));
    assert!(matches!(fire(&mut q, op.id, false), Fire::Run(_)));
    assert_eq!(fire(&mut q, op.id, true), Fire::Stale);
}

#[test]
fn an_op_ends_once() {
    let mut q = FileQueue::default();
    let op = q.request(req(1, FileStep::Save, editor())).unwrap();
    assert!(q.end(op.id, None).is_none() && q.state() == HeadState::Armed(op.id));
    q.begin(op.id);
    assert!(!q.ended(op.id + 1, Outcome::Ran { activated: true }));
    q.ended(op.id, Outcome::Ran { activated: true });
    assert!(q.finishing(op.id).is_some());
    q.end(op.id, None);
    assert!(q.finishing(op.id).is_none());
    assert!(!q.ended(op.id, Outcome::Ran { activated: true }));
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
    let op = Op {
        id: 1,
        generation: 0,
        request: HostRequestId::new(1),
        step: FileStep::Save,
        editor: editor(),
        message: None,
        evidence: Vec::new(),
    };
    assert!(gated_kinds.iter().all(|&h| !gated(h)));
    run(&op, (), |()| {
        assert!(in_flight());
        for h in gated_kinds {
            assert!(gated(h), "{h:?}");
        }
        assert!(!gated(Handler::Evidence));
        true
    });
    assert!(gated_kinds.iter().all(|&h| !gated(h)));
    let unwound = std::panic::catch_unwind(|| run(&op, (), |()| panic!("action")));
    assert!(unwound.is_err());
    assert!(!in_flight(), "cleared on unwind");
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
}

// ── Steps on the engine ─────────────────────────────────────────────────

#[test]
fn w_is_answered_in_finish_with_the_written_message() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    assert!(
        port.h.has_pending_request(op.request),
        "Deferred, not answered"
    );
    turn(&mut port, op.id, godot_saves);
    assert!(port.h.has_pending_request(op.request));
    assert!(finish(&mut port, op.id).is_none());
    assert_eq!(port.completions, 1);
    assert!(!port.h.has_pending_request(op.request));
    assert_eq!(
        info_text(&port.status()),
        "\"res://main.gd\" 1L, 5B written"
    );
    assert!(finish(&mut port, op.id).is_none(), "ends once");
    assert_eq!(port.completions, 1);
    assert_eq!(with_queue(|q| q.state()), HeadState::Idle);
}

#[test]
fn a_menu_call_returning_false_fails_the_op() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    assert_eq!(
        turn(&mut port, op.id, |_| false),
        Outcome::Ran { activated: false }
    );
    finish(&mut port, op.id);
    assert_eq!(
        error_text(&port.status()),
        "not written: Godot's Save did not run"
    );
    assert!(!port.h.has_pending_request(op.request));
}

#[test]
fn a_save_godot_skipped_is_not_written() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    turn(&mut port, op.id, |_| true);
    finish(&mut port, op.id);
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
            "not written: no File menu of Godot's saves this editor from here",
        ),
    ] {
        let mut h = Harness::deferring_files("one\n");
        h.feed("ix<Esc>:w<CR>");
        let mut port = MockPort::new(&mut h);
        port.route = Err(error);
        let op = port.enqueue().unwrap();
        turn(&mut port, op.id, |_| panic!("no action on a refusal"));
        finish(&mut port, op.id);
        assert_eq!(error_text(&port.status()), want);
        with_queue(FileQueue::cancel_all);
    }
}

/// `:q` on a clean buffer: answered before the action, one completion, no
/// message, and nothing left in the queue or the engine.
#[test]
fn q_is_answered_before_its_close_and_leaves_the_queue_empty() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":q<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    let outcome = turn(&mut port, op.id, |port| {
        assert!(
            !port.h.has_pending_request(op.request),
            "answered before Godot frees the editor"
        );
        port.tree_exited();
        true
    });
    assert_eq!(
        outcome,
        Outcome::Answered {
            closing: true,
            activated: true
        }
    );
    assert!(finish(&mut port, op.id).is_none());
    assert_eq!(port.completions, 1);
    assert_eq!(port.status(), StatusMessage::None);
    assert_eq!(
        with_queue(|q| (q.state(), q.queued_len())),
        (HeadState::Idle, 0)
    );
}

/// `:w` then `:q` before the save ran: E37 waits for the Close, which then
/// finds the buffer saved.
#[test]
fn q_behind_a_pending_save_is_not_e37() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>:q<CR>");
    let mut port = MockPort::new(&mut h);
    let save = port.enqueue().unwrap();
    assert_eq!(with_queue(|q| q.queued_len()), 1, "the :q is queued");
    turn(&mut port, save.id, godot_saves);
    let close = finish(&mut port, save.id).unwrap();
    assert_eq!(close.step, FileStep::Close);
    turn(&mut port, close.id, |port| {
        port.tree_exited();
        true
    });
    finish(&mut port, close.id);
    assert!(!port.h.has_pending_request(close.request));
    assert_eq!(with_queue(|q| q.state()), HeadState::Idle);
}

/// The same with the save refused: the Close decides E37 when it runs,
/// once, and closes nothing.
#[test]
fn q_behind_a_failed_save_gives_one_e37_and_closes_nothing() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>:q<CR>");
    let mut port = MockPort::new(&mut h);
    let save = port.enqueue().unwrap();
    turn(&mut port, save.id, |_| false);
    let close = finish(&mut port, save.id).unwrap();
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

/// `:wq`, with `tree_exited` during the Close: the Save is confirmed, the
/// Close answers with the written message before acting, and the detach
/// inside the action answers nothing again.
#[test]
fn wq_with_tree_exited_during_the_close() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:wq<CR>");
    let mut port = MockPort::new(&mut h);
    let save = port.enqueue().unwrap();
    assert_eq!(save.step, FileStep::SaveThenClose);
    turn(&mut port, save.id, godot_saves);
    let close = finish(&mut port, save.id).expect("the Close comes next");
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
    assert!(!port.h.has_pending_request(save.request));
    assert_eq!(with_queue(|q| q.state()), HeadState::Idle);
}

#[test]
fn a_close_godot_did_not_run_is_reported() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":q<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    turn(&mut port, op.id, |_| false);
    finish(&mut port, op.id);
    assert_eq!(port.reports, ["not closed: Godot's Close did not run"]);
}

/// Keys typed between `:q` and its frame left Visual mode on: the detach
/// the Close causes still runs the Esc pipeline.
#[test]
fn a_detach_during_a_close_runs_the_esc_pipeline() {
    let mut h = Harness::deferring_files("one two\n");
    h.feed(":q<CR>v");
    assert!(h.mode().is_visual());
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    turn(&mut port, op.id, |port| {
        port.tree_exited();
        true
    });
    assert!(port.h.mode().is_normal());
}

/// Ops queued behind a Close of the same editor go with its detach.
#[test]
fn ops_behind_a_close_go_with_its_detach() {
    let mut h = Harness::deferring_files("one\n");
    h.feed(":q<CR>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let close = port.enqueue().unwrap();
    let behind = with_queue(|q| q.queued.front().cloned()).unwrap();
    assert!(port.h.has_pending_request(behind.request));
    turn(&mut port, close.id, |port| {
        port.tree_exited();
        true
    });
    assert!(
        !port.h.has_pending_request(behind.request),
        "cancelled silently"
    );
    assert!(finish(&mut port, close.id).is_none());
}

/// Panic recovery while an op is Finishing: the queue is cancelled, and
/// the late `finish_file_op` and runner do nothing.
#[test]
fn panic_recovery_while_finishing() {
    let mut h = Harness::deferring_files("one\n");
    h.feed("ix<Esc>:w<CR>:w<CR>");
    let mut port = MockPort::new(&mut h);
    let op = port.enqueue().unwrap();
    turn(&mut port, op.id, godot_saves);
    let cancelled = with_queue(FileQueue::cancel_all);
    assert_eq!(cancelled.len(), 2);
    for c in &cancelled {
        port.h.remove_file_request(c.request);
    }
    assert!(finish(&mut port, op.id).is_none());
    assert_eq!(port.completions, 0);
    assert_eq!(with_queue(|q| fire(q, op.id, false)), Fire::Stale);
    assert_eq!(with_queue(|q| q.state()), HeadState::Idle);
    assert!(!pending_for(editor()));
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
    turn(&mut port, op.id, |_| panic!("no action"));
    finish(&mut port, op.id);
    assert_eq!(
        error_text(&port.status()),
        "not written: the tab changed before Godot's Save ran"
    );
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
        ("handle_gui_input", "Handler::Key"),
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
    ];
    let mut funcs = func_names(src);
    funcs.sort();
    let mut listed: Vec<String> = gated_handlers
        .iter()
        .map(|(name, _)| *name)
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
    let sync = include_str!("../../controller/sync.rs");
    assert!(
        !sync.contains("in_flight"),
        "begin_entry never checks the flag"
    );
}
