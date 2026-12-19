//! Main keystroke processing pipeline: the path every key takes from Godot's
//! `gui_input` callback through `VimSession::process_key()` and back out as
//! editor mutations.
//!
//! Key flow:
//! ```text
//! gui_input -> process_cycle
//!   +- begin_entry: catch up with Godot (controller::sync)
//!   +- clear transient messages
//!   +- vimdebug step-mode intercept
//!   +- a pending mapping prefix: the mapping's key, or flushed first
//!   +- completion overlay dispatch (pre-engine)
//!   +- Godot's own completion keys, for a key no overlay row claimed
//!   +- passthrough check
//!   +- pre-processing: import carets, set config
//!   +- session.process_key(key) -> ProcessResult
//!   +- finish_engine_pass: carets, then the completion popup
//!   +- post-processing: deferred actions, pending UI, undo balance
//!   +- IME lifecycle
//!   +- per-keystroke debug logging
//! ```

use godot::classes::display_server::Feature;
use godot::classes::{CodeEdit, DisplayServer};
use godot::prelude::*;
use vim_core::execution::host_api::{DeferredAction, WindowNavAction};
use vim_core::keymap::KeyEvent;

use crate::actions::surface::HostKey;
use crate::bridge::port::TextEditorPort;

use super::completion;
use super::perf;
use super::route;
use super::sync::{Entry, SyncHost};
use super::{ControllerContext, PipelineOutcome};
use crate::bridge::codec::usize_to_i32;
use crate::bridge::godot_host::GodotHost;

pub(super) fn process_cycle_impl(
    session: &mut Entry<'_, GodotHost>,
    ctx: &mut ControllerContext,
    key: KeyEvent,
    editor: &mut Gd<CodeEdit>,
    plan: crate::actions::resolve::OverlayPlan,
    godot: route::GodotFacts,
    begin_entry_us: perf::Microseconds,
) -> PipelineOutcome {
    ctx.transient.operations_this_cycle = 0;
    ctx.key_notice = None;
    ctx.host_typed = None;

    // Messages are one-shot: displayed after the producing keystroke,
    // cleared on the next. Mirrors vim-core's clear_transient().
    session.host_mut().state_mut().globals_mut().clear_message();

    if ctx.transient.vimdebug.is_step_mode() && ctx.transient.pending_step_effects.is_some() {
        process_step_key(session, ctx, key, editor);
        return PipelineOutcome::VimdebugStep;
    }

    let extra_carets = editor.get_caret_count() > 1;
    let route_facts = |session: &Entry<'_, GodotHost>, ctx: &ControllerContext| {
        use vim_core::document::Document;
        use vim_core::execution::VimHost;
        let host = session.host();
        let mut facts = route::RouteFacts::read(
            session.engine(),
            key,
            &ctx.passthrough_keys,
            godot,
            ctx.vim_keys_priority,
            Some((host.text(), host.cursor_offset())),
        );
        facts.extra_carets = extra_carets;
        facts
    };
    let mut facts = route_facts(session, ctx);
    facts.popup = plan.facts.popup();
    facts.query = plan.facts.host_key == HostKey::Query;
    facts.popup_key = !plan.candidates.is_empty()
        || !matches!(plan.facts.host_key, HostKey::None | HostKey::Query);
    let mut decision = route::route_key(&facts);

    if decision == route::Decision::Popup {
        if let Some(outcome) = popup_stage(session, ctx, key, editor, &plan) {
            return outcome;
        }
        // The stage may have flushed a pending prefix: decide on what it left.
        facts = route_facts(session, ctx);
        facts.popup = plan.facts.popup();
        facts.popup_spent = true;
        decision = route::route_key(&facts);
    }
    // A prefix Godot typed waits: the key resolves it, after the pull.
    let mut retracts = false;
    if session.engine().has_host_prefix() {
        let spent = facts.popup_spent;
        let claim = route::resolve_host_prefix(session.engine_mut(), key);
        facts = route_facts(session, ctx);
        facts.popup = plan.facts.popup();
        facts.popup_spent = spent;
        if let Some(claim) = claim {
            facts.claim = claim;
            retracts = claim == vim_core::keymap::KeyClaim::Engine;
        }
        decision = route::route_key(&facts);
        if decision == route::Decision::Popup {
            // Kept as typed, the key is the popup's (1.9.0's flush).
            if let Some(outcome) = popup_stage(session, ctx, key, editor, &plan) {
                return outcome;
            }
            facts.popup_spent = true;
            decision = route::route_key(&facts);
        }
    }
    ctx.key_notice = route::key_notice(&facts).map(|notice| (facts.key, facts.mode, notice));
    let route = match decision {
        route::Decision::Route(route) => route,
        route::Decision::Popup => route::KeyRoute::Engine,
    };
    let route = route::note_prefix(session.engine_mut(), &facts, route);
    let caret = (editor.get_caret_line(), editor.get_caret_column());
    session
        .host_mut()
        .shell_state()
        .trace_mut()
        .push(super::trace::record(&facts, route, caret));
    if matches!(route, route::KeyRoute::Godot | route::KeyRoute::Swallow) {
        // Godot acts on the key, or nothing does: the prefix stays as typed.
        session.engine_mut().commit_host_prefix();
    }
    match route {
        route::KeyRoute::Engine => {}
        route::KeyRoute::Godot | route::KeyRoute::HostTypes(_) => {
            log::debug!(
                "process_cycle: {route:?} key={} mode={}",
                key,
                session.engine().mode()
            );
            if let route::KeyRoute::HostTypes(class) = route {
                ctx.host_typed = Some(class);
                if route::host_key_outlives_popup(key) {
                    use crate::bridge::code_edit_ext::CodeEditExt;
                    if editor.completion_popup_open() {
                        editor.cancel_code_completion();
                    }
                }
            }
            return PipelineOutcome::Passthrough;
        }
        route::KeyRoute::Swallow => {
            log::debug!("process_cycle: swallowed key={key}");
            if !keeps_ime(session.engine().mode()) {
                deactivate_ime(editor);
            }
            return PipelineOutcome::Swallowed;
        }
    }
    let key = route::engine_key(&facts);
    let kept = route::engine_keeps(&facts);

    // Capture pre-processing state for debug summary and IME lifecycle.
    let mode_before = session.engine().mode();
    // Godot's caret has not moved since the route's record read it.
    let cursor_before = caret;
    let total_start = std::time::Instant::now();

    // ── Pre-processing setup ────────────────────────────────────────
    // `begin_entry` set these too; a flushed mapping prefix may have
    // changed the mode since.
    let engine_mode = session.engine().mode();
    let scrolloff = usize_to_i32(session.engine().options().scrolloff());

    // ── Gap 2: Import mouse-added Ctrl+Click carets before process_key ──
    import_godot_carets_into_engine(session);

    session.host_mut().set_scrolloff(scrolloff);
    session.host_mut().set_current_mode(engine_mode);
    session
        .host_mut()
        .set_vimdebug_enabled(ctx.transient.vimdebug.is_enabled());

    // ── Vimdebug: capture provenance before engine process ──────────
    ctx.transient.vimdebug.clear_captures();

    // ── Clipboard sync: pre-populate + register for clipboard=unnamedplus ──
    let opts = session.engine().resolved_options();
    if opts.clipboard_has_unnamedplus() || opts.clipboard_has_unnamed() {
        let text = godot::classes::DisplayServer::singleton()
            .clipboard_get()
            .to_string();
        session.sync_clipboard(&text);
    }

    // ── CORE: session.process_key(key) ──────────────────────────────
    let (counts_before, copies_before) = (perf::counts(), session.whole_text_copies());
    let result = session.process_key(key);
    let passes = perf::counts().passes - counts_before.passes;
    count_drained(
        passes.saturating_sub(1),
        session.whole_text_copies() - copies_before,
    );
    let consumed = result.consumed;
    cancel_popup_behind_a_hold(session, editor);
    if retracts {
        cancel_popup_after_retract(editor);
    }

    ctx.transient.operations_this_cycle = ctx.transient.operations_this_cycle.saturating_add(1);

    finish_engine_pass(session, key.as_char(), result.replayed);

    run_deferred_actions(session, &result.deferred_actions, editor);

    // ── Post-processing: drain pending UI actions from host ─────────
    let pending_actions = session.host_mut().take_pending_ui_actions();
    for action in pending_actions {
        handle_host_pending_ui_action(session, ctx, action, editor);
    }

    // ── Post-processing: ensure undo balanced ───────────────────────
    finish_undo_entry(session);

    let total_elapsed = total_start.elapsed();

    let mode_after = session.engine().mode();
    if keeps_ime(mode_after) {
        if mode_after != mode_before && !keeps_ime(mode_before) {
            activate_ime(editor);
        }
        update_ime_position(editor);
    } else {
        deactivate_ime(editor);
        deactivate_ime_deferred(editor);
    }

    // ── Perf metrics recording ──────────────────────────────────────
    ctx.perf.record(perf::FrameMetrics {
        context_build_us: perf::Microseconds(0),
        engine_process_us: perf::Microseconds(0),
        effects_dispatch_us: perf::Microseconds(0),
        ui_update_us: perf::Microseconds(0),
        total_us: perf::Microseconds(u64::try_from(total_elapsed.as_micros()).unwrap_or(u64::MAX)),
        begin_entry_us,
    });

    // ── Per-keystroke DEBUG summary ──────────────────────────────────
    if log::log_enabled!(target: "key", log::Level::Debug) {
        use std::fmt::Write;
        let mut summary = String::with_capacity(128);
        let _ = write!(summary, "{}  {}  session.process_key", key, mode_before);

        let cursor_after = (editor.get_caret_line(), editor.get_caret_column());
        if cursor_after != cursor_before {
            let _ = write!(
                summary,
                "  cursor={}:{}\u{2192}{}:{}",
                cursor_before.0, cursor_before.1, cursor_after.0, cursor_after.1,
            );
        }

        if mode_after != mode_before {
            let _ = write!(summary, "  mode\u{2192}{}", mode_after);
        }

        let _ = write!(summary, "  {}\u{00b5}s", total_elapsed.as_micros(),);

        log::debug!(target: "key", "{}", summary);
    }

    if consumed || kept {
        PipelineOutcome::EngineConsumed(result)
    } else {
        PipelineOutcome::EngineIgnored(result)
    }
}

/// Handle pending UI actions from GodotHost (deferred commands that need
/// controller-level access).
///
/// Actions that the plugin layer handles (OpenMappingDialog, Source)
/// are stored in `transient.pending_ui_action` for the plugin to consume.
/// Actions the controller handles directly (ShowUndoTree, Perf*, Vimdebug)
/// are executed inline.
fn handle_host_pending_ui_action(
    session: &mut vim_core::execution::VimSession<GodotHost>,
    ctx: &mut ControllerContext,
    action: crate::bridge::godot_host::PendingUiAction,
    _editor: &mut Gd<CodeEdit>,
) {
    use crate::bridge::godot_host::PendingUiAction;
    match action {
        PendingUiAction::OpenMappingDialog
        | PendingUiAction::Source(..)
        | PendingUiAction::ShowTooltip { .. }
        // The delay timer is a node on `GodotVimCore`.
        | PendingUiAction::ArmCompletion { .. }
        | PendingUiAction::DisarmCompletion
        // Must be forwarded, not handled here: running an ActionSpec needs
        // `&mut GodotVimCore`, which this scope does not have.
        | PendingUiAction::RunRegistryAction { .. }
        // Same reason: the binding index and the surface forest both live on
        // `GodotVimCore`. Swallowed here, `:panelmap` would print nothing.
        | PendingUiAction::PanelCommand(..) => {
            ctx.transient.pending_ui_actions.push(action);
        }
        PendingUiAction::ShowUndoTree => {
            // The undo tree is now engine-owned. Use `:undotree` which
            // triggers vim-core's Effect::UndoTreeSnapshot, handled by
            // dispatch (formatted by undo_format::format_undo_tree_snapshot).
            crate::effects::messages::handle_show_message(
                session.host_mut().state_mut().globals_mut(),
                "Use :undotree to display the undo tree",
            );
        }
        PendingUiAction::PerfReport => {
            let msg = ctx.perf.format_report(session.host().drift_nodes());
            crate::effects::messages::handle_show_message(
                session.host_mut().state_mut().globals_mut(),
                &msg,
            );
        }
        PendingUiAction::PerfReset => {
            ctx.perf.reset();
            crate::effects::messages::handle_show_message(
                session.host_mut().state_mut().globals_mut(),
                ":perf reset",
            );
        }
        PendingUiAction::PerfGate => {
            let msg = perf::counts().gate();
            crate::effects::messages::handle_show_message(
                session.host_mut().state_mut().globals_mut(),
                &msg,
            );
        }
        PendingUiAction::Vimdebug(cmd) => {
            handle_vimdebug_command(session, ctx, &cmd);
        }
    }
}

/// `:perf`'s drained-key counters, for a call that ran `drained` keys from
/// the typeahead and made `copies` whole-text copies.
fn count_drained(drained: u64, copies: u64) {
    if drained > 0 {
        perf::count(|c| {
            c.drained_keys += drained;
            c.drained_copies += copies;
        });
    }
}

/// Handle :vimdebug commands routed from GodotHost.
fn handle_vimdebug_command(
    session: &mut vim_core::execution::VimSession<GodotHost>,
    ctx: &mut ControllerContext,
    cmd: &str,
) {
    use super::vimdebug::VimdebugMode;

    if let Some(arg) = cmd.trim().strip_prefix("vimdebug filetrigger") {
        let msg = crate::host::editor_host::set_trigger_from(arg).map_or_else(
            || format!("E474: Invalid argument: {}", arg.trim()),
            str::to_owned,
        );
        crate::effects::messages::handle_show_message(
            session.host_mut().state_mut().globals_mut(),
            &msg,
        );
        return;
    }
    let (mode, msg) = match cmd.trim() {
        "vimdebug" | "vimdebug on" => {
            if ctx.transient.vimdebug.mode() == VimdebugMode::Off {
                (VimdebugMode::Watch, ":vimdebug ON (watch)")
            } else {
                (VimdebugMode::Off, ":vimdebug OFF")
            }
        }
        "vimdebug off" => (VimdebugMode::Off, ":vimdebug OFF"),
        "vimdebug watch" => (VimdebugMode::Watch, ":vimdebug ON (watch)"),
        "vimdebug step" => (VimdebugMode::Step, ":vimdebug ON (step)"),
        _ => return,
    };
    ctx.transient.vimdebug.set_mode(mode);
    crate::effects::messages::handle_show_message(
        session.host_mut().state_mut().globals_mut(),
        msg,
    );
}

/// Force-resolve a pending mapping after timeout, then drain expanded keys.
/// Runs inside an open entry: the timer's, detach's, or mid-pass for a popup
/// key with a pending Insert prefix.
pub(super) fn resolve_mapping_timeout_impl(
    session: &mut Entry<'_, GodotHost>,
    ctx: &mut ControllerContext,
    editor: &mut Gd<CodeEdit>,
) {
    log::debug!("resolve_mapping_timeout: resolving pending mapping");
    ctx.transient.operations_this_cycle = 0;

    // Gap 2: Import mouse-added carets before processing.
    import_godot_carets_into_engine(session);

    let copies_before = session.whole_text_copies();
    let drained = drain_timeout(session);
    count_drained(
        u64::from(drained),
        session.whole_text_copies() - copies_before,
    );
    ctx.transient.operations_this_cycle =
        ctx.transient.operations_this_cycle.saturating_add(drained);

    // vim-core reports no `replayed` for a drain: a flushed prefix is typing.
    finish_engine_pass(session, None, false);

    // Handle any deferred actions produced during drain.
    let pending_actions = session.host_mut().take_pending_ui_actions();
    for action in pending_actions {
        handle_host_pending_ui_action(session, ctx, action, editor);
    }

    finish_undo_entry(session);
}

/// The window commands of a pass, after `finish_engine_pass` drew its
/// carets and selection (a Visual `<C-w>` ends Visual first).
fn run_deferred_actions(
    session: &mut vim_core::execution::VimSession<GodotHost>,
    actions: &[DeferredAction],
    editor: &mut Gd<CodeEdit>,
) {
    for action in actions {
        match action {
            // vim-core answered `CloseWindow` itself; the Close joins the
            // file-op queue behind any save of the same pass.
            DeferredAction::WindowNav(WindowNavAction::Close) => {
                session.host_mut().queue_close_window();
            }
            DeferredAction::WindowNav(nav) => {
                if let Some(nav_action) = convert_window_nav_action(*nav) {
                    let control: Gd<godot::classes::Control> = editor.clone().upcast();
                    crate::navigation::handle_window_nav_action(&control, nav_action);
                }
            }
            _ => {
                log::warn!("process_cycle: unhandled deferred action {:?}", action);
            }
        }
    }
}

/// The rest of an entry that answered a deferred request: the keys its
/// completion or cancel released ran like a timeout's, window commands
/// included.
pub(super) fn finish_request_pass(
    session: &mut Entry<'_, GodotHost>,
    ctx: &mut ControllerContext,
    editor: &mut Gd<CodeEdit>,
    ran: Option<vim_core::execution::host_api::ProcessResult>,
) {
    finish_engine_pass(session, None, ran.as_ref().is_some_and(|ran| ran.replayed));
    if let Some(ran) = ran {
        run_deferred_actions(session, &ran.deferred_actions, editor);
    }
    let pending_actions = session.host_mut().take_pending_ui_actions();
    for action in pending_actions {
        handle_host_pending_ui_action(session, ctx, action, editor);
    }
    finish_undo_entry(session);
}

/// The engine side of a mapping timeout: resolve, then drain the expanded
/// keys, each through `build_context -> process -> deliver_effects`. Returns
/// how many keys ran.
pub(crate) fn drain_timeout<H: SyncHost>(session: &mut Entry<'_, H>) -> u32 {
    session.engine_mut().resolve_timeout();
    let mut drained = 0u32;
    while session.drain_and_process_one() {
        drained = drained.saturating_add(1);
    }
    unfold_hidden_caret(session);
    drained
}

/// The end of a key, as `VimSession::process_key` ends it: a caret left
/// on a line a closed fold hides opens that fold. vim-core runs this step
/// after a key and after a request, not after a drain.
fn unfold_hidden_caret<H: SyncHost>(session: &mut Entry<'_, H>) {
    let host = session.host();
    let text = host.text();
    let offset = host.cursor_offset().min(text.len());
    let before = text.get(..offset).unwrap_or(text);
    let line = vim_core::primitives::LineNumber::new(before.matches('\n').count());
    let hidden = host
        .providers()
        .fold
        .is_some_and(|fold| fold.is_folded(line));
    if hidden {
        session
            .host_mut()
            .apply_effects(&[vim_core::effects::Effect::UnfoldLine { line }]);
    }
}

/// The popup stage: the overlay's rows, then Godot's own popup actions.
/// `None` when neither took the key.
fn popup_stage(
    session: &mut Entry<'_, GodotHost>,
    ctx: &mut ControllerContext,
    key: KeyEvent,
    editor: &mut Gd<CodeEdit>,
    plan: &crate::actions::resolve::OverlayPlan,
) -> Option<PipelineOutcome> {
    // A popup key while an Insert mapping prefix is pending: a key that
    // continues the mapping is the mapping's; any other key first flushes
    // the prefix, as its timeout would, so it acts on the popup the flushed
    // text left (`inoremap jk <Esc>`, then `Obj` and Enter accepts for
    // "Obj", never for "Ob" with the `j` appended after).
    let mut popup_key = true;
    if session.engine().has_pending_mapping() {
        if completion::continues_pending_mapping(session.engine(), key) {
            popup_key = false;
        } else if session.engine().has_host_prefix() {
            // Godot typed the prefix already: it stays, typed once.
            session.engine_mut().commit_host_prefix();
        } else {
            resolve_mapping_timeout_impl(session, ctx, editor);
            let mode = session.engine().mode();
            popup_key = mode.is_insert() || mode.is_replace();
        }
    }

    // The overlay fold. The early return still precedes
    // import_godot_carets_into_engine and finish_engine_pass, so the
    // multi-cursor gap neither widens nor moves, and a user mapping of a
    // popup key waits until the popup is closed.
    if popup_key && !plan.candidates.is_empty() {
        let disposition = completion::dispatch_overlay(session, editor, plan);
        let outcome = super::pipeline_outcome::outcome_for(disposition);
        if let Some(outcome) = outcome {
            log::debug!(
                "process_cycle: overlay claimed key={key} -> {}",
                outcome.log_label()
            );
            // Vim's keys stop the delay Godot's keys leave running: a popup
            // closed with Ctrl+E or accepted with Ctrl+Y stays closed.
            ctx.transient
                .pending_ui_actions
                .push(crate::bridge::godot_host::PendingUiAction::DisarmCompletion);
            finish_undo_entry(session);
            return Some(outcome);
        }
    }

    // Godot's own popup keys, for a key no row claimed.
    let host_key = if popup_key {
        plan.facts.host_key
    } else {
        HostKey::None
    };
    let disposition = completion::dispatch_host_key(session, editor, host_key);
    let outcome = super::pipeline_outcome::outcome_for(disposition)?;
    log::debug!(
        "process_cycle: godot completion key={key} -> {}",
        outcome.log_label()
    );
    finish_undo_entry(session);
    Some(outcome)
}

/// A key that leaves the engine holding the next ones (the register of
/// `<C-r>`, a pending operator) ends completion first, as any key that is
/// not a completion key does in Vim (insexpand.c `ins_compl_prep()`). A pending
/// mapping prefix keeps the popup for the key that resolves it.
fn cancel_popup_behind_a_hold(session: &Entry<'_, GodotHost>, editor: &mut Gd<CodeEdit>) {
    use crate::bridge::code_edit_ext::CodeEditExt;
    let hold = session.engine().key_hold();
    if hold.is_some_and(|h| h != vim_core::keymap::KeyHold::PendingMapping)
        && editor.completion_popup_open()
    {
        editor.cancel_code_completion();
    }
}

/// The mapping a prefix Godot typed completed has run: the popup Godot
/// opened for the typed text goes, and so does the one its completion timer
/// would still open for it.
fn cancel_popup_after_retract(editor: &mut Gd<CodeEdit>) {
    use crate::bridge::code_edit_ext::CodeEditExt;
    if editor.completion_popup_open() {
        editor.cancel_code_completion();
    }
}

fn process_step_key(
    session: &mut vim_core::execution::VimSession<GodotHost>,
    ctx: &mut ControllerContext,
    key: KeyEvent,
    editor: &mut Gd<CodeEdit>,
) {
    let scrolloff = usize_to_i32(session.engine().options().scrolloff());
    let editor_id = editor.instance_id();
    let ch = key.as_char();

    match ch {
        Some('n') => {
            if let Some(idx) = ctx.transient.vimdebug.step_next() {
                if let Some(ref effects) = ctx.transient.pending_step_effects {
                    if idx < effects.len() {
                        let effect = effects[idx].clone();
                        apply_step_effect_to_host(session, effect, editor, editor_id, scrolloff);
                    }
                }
            }
            if !ctx.transient.vimdebug.has_pending_steps() {
                ctx.transient.vimdebug.step_quit();
                ctx.transient.pending_step_effects = None;
            }
        }
        Some('p') => {
            ctx.transient.vimdebug.step_prev();
        }
        Some('c') => {
            let remaining = ctx.transient.vimdebug.step_continue();
            let mut all_effects = ctx
                .transient
                .pending_step_effects
                .take()
                .unwrap_or_default();
            let remaining_set: std::collections::HashSet<usize> = remaining.into_iter().collect();
            let to_apply: Vec<vim_core::effects::Effect> = all_effects
                .drain(..)
                .enumerate()
                .filter_map(|(i, e)| remaining_set.contains(&i).then_some(e))
                .collect();
            for effect in to_apply {
                apply_step_effect_to_host(session, effect, editor, editor_id, scrolloff);
            }
            ctx.transient.vimdebug.step_quit();
        }
        Some('q') => {
            ctx.transient.vimdebug.step_quit();
            ctx.transient.pending_step_effects = None;
        }
        _ => {} // Consume all other keys while stepping
    }
    if matches!(ch, Some('n') | Some('c')) {
        session.host_mut().invalidate_cache();
    }
}

/// Apply a single deferred pass-2 effect in step mode.
fn apply_step_effect_to_host(
    session: &mut vim_core::execution::VimSession<GodotHost>,
    effect: vim_core::effects::Effect,
    editor: &mut Gd<CodeEdit>,
    editor_id: InstanceId,
    scrolloff: i32,
) {
    use vim_core::effects::Effect;

    let text = crate::bridge::code_edit_ext::read_text(editor).to_string();
    let li = crate::bridge::codec::LineIndex::new(&text);
    let doc = crate::bridge::codec::DocumentView::new(&text, &li);

    let (_, host) = session.engine_and_host_mut();
    let highlight_yank_ms = host.highlight_yank_duration_ms();
    let (state, pending_ui_actions) = host.state_and_pending_ui_actions_mut();

    match effect {
        Effect::SetSelection {
            anchor,
            head,
            shape,
        } => {
            let mut port = crate::bridge::port_impl::CodeEditPort(editor, pending_ui_actions);
            crate::effects::cursor::handle_set_selection(
                &mut port,
                &doc,
                anchor.get(),
                head.get(),
                shape,
                scrolloff,
            );
            let head_pos = doc.line_index.byte_to_line_col(doc.text, head.get());
            let anchor_pos = doc.line_index.byte_to_line_col(doc.text, anchor.get());
            state
                .buffer(editor_id)
                .update_visual_selection(anchor, head, head_pos, anchor_pos);
        }
        Effect::ClearSelection => {
            let mut port = crate::bridge::port_impl::CodeEditPort(editor, pending_ui_actions);
            crate::effects::cursor::handle_clear_selection(&mut port);
            state.buffer(editor_id).clear_visual_selection();
        }
        other => {
            let mut compound_actions = Vec::new();
            {
                let mut port = crate::bridge::port_impl::CodeEditPort(editor, pending_ui_actions);
                let env = crate::effects::dispatch::DispatchEnv {
                    doc: &doc,
                    scrolloff,
                    top_line: port.get_first_visible_line(),
                    highlight_yank_duration_ms: highlight_yank_ms,
                    editor_id,
                };
                crate::effects::dispatch::dispatch_pass2_effect(
                    other,
                    &mut port,
                    state,
                    &env,
                    &mut compound_actions,
                    &mut crate::bridge::clipboard::GodotClipboard,
                );
            }
        }
    }
}

/// Convert a VimSession [`WindowNavAction`] to the godot-vim effect-layer
/// [`crate::effects::WindowNavAction`] for the navigation module.
///
/// Returns `None` for actions not supported in the Godot editor, logging a
/// warning so they are visible in the log output.
pub(super) fn convert_window_nav_action(
    nav: WindowNavAction,
) -> Option<crate::effects::WindowNavAction> {
    use crate::effects::WindowNavAction as GodotNav;
    match nav {
        WindowNavAction::MoveLeft => Some(GodotNav::MoveLeft),
        WindowNavAction::MoveRight => Some(GodotNav::MoveRight),
        WindowNavAction::MoveUp => Some(GodotNav::MoveUp),
        WindowNavAction::MoveDown => Some(GodotNav::MoveDown),
        WindowNavAction::CycleNext => Some(GodotNav::CycleNext),
        WindowNavAction::CyclePrev => Some(GodotNav::CyclePrev),
        WindowNavAction::Close => Some(GodotNav::CloseTab),
        WindowNavAction::RotateDown => Some(GodotNav::CycleNext),
        WindowNavAction::RotateUp => Some(GodotNav::CyclePrev),
        unsupported => {
            log::warn!("Ctrl-W {:?}: not supported in Godot editor", unsupported);
            None
        }
    }
}

/// Normalize a non-Latin [`KeyEvent`] to its Latin equivalent for mapping/passthrough lookup.
///
/// If the event carries a `latin_key` (e.g. the physical `j` key on a Cyrillic layout), a new
/// [`KeyEvent`] is returned with that Latin key and the original modifiers intact.  If there is
/// no Latin override the event is returned unchanged.
pub(super) fn normalize_key_for_mapping(key: KeyEvent) -> KeyEvent {
    if let Some(latin) = key.latin_key() {
        KeyEvent::new(latin, key.modifiers())
    } else {
        key
    }
}

/// The modes that type text, where the OS IME is on: Insert, Replace and
/// the command line.
pub(crate) fn keeps_ime(mode: vim_core::primitives::Mode) -> bool {
    mode.is_insert() || mode.is_replace() || mode.is_command_line()
}

/// Whether the display server has an IME to switch, as TextEdit asks before
/// it calls one. The Android one has none and warns on every call.
fn ime_supported() -> bool {
    DisplayServer::singleton().has_feature(Feature::IME)
}

/// Activate IME for text input modes (Insert/Replace).
///
/// Cancels any in-progress composition first, then enables the OS IME so that
/// CJK and other complex input methods work while the user is typing.
/// Targets the editor's actual window (not MAIN_WINDOW_ID) so floating
/// script editors get correct IME activation on Windows.
fn activate_ime(editor: &mut Gd<CodeEdit>) {
    editor.cancel_ime();
    if !ime_supported() {
        return;
    }
    let window_id = editor
        .get_window()
        .map(|w| w.get_window_id())
        .unwrap_or(DisplayServer::MAIN_WINDOW_ID);
    DisplayServer::singleton()
        .window_set_ime_active_ex(true)
        .window_id(window_id)
        .done();
    update_ime_position(editor);
    log::trace!("IME activated for insert mode (window_id={})", window_id);
}

/// Deactivate IME when leaving text input modes.
///
/// Cancels any in-progress composition and disables the OS IME so that Normal
/// mode keystrokes are not intercepted by the input method.
/// Targets the editor's actual window for floating script editor support.
fn deactivate_ime(editor: &mut Gd<CodeEdit>) {
    editor.cancel_ime();
    if !ime_supported() {
        return;
    }
    let window_id = editor
        .get_window()
        .map(|w| w.get_window_id())
        .unwrap_or(DisplayServer::MAIN_WINDOW_ID);
    DisplayServer::singleton()
        .window_set_ime_active_ex(false)
        .window_id(window_id)
        .done();
    log::trace!("IME deactivated (window_id={})", window_id);
}

/// Schedule IME deactivation to run AFTER the current frame's draw phase.
///
/// Godot's TextEdit unconditionally calls `window_set_ime_active(true)` during
/// `NOTIFICATION_DRAW` (via `_update_ime_window_position`). The immediate
/// `deactivate_ime` call runs during the input phase — before draw — so TextEdit
/// re-enables IME before the next frame's input arrives. This deferred call
/// runs after draw, ensuring `im_active=false` survives into the next frame.
fn deactivate_ime_deferred(editor: &Gd<CodeEdit>) {
    if !ime_supported() {
        return;
    }
    let window_id = editor
        .get_window()
        .map(|w| w.get_window_id())
        .unwrap_or(DisplayServer::MAIN_WINDOW_ID);
    DisplayServer::singleton().call_deferred(
        "window_set_ime_active",
        &[false.to_variant(), window_id.to_variant()],
    );
}

/// Update the IME candidate window position to track the text cursor.
///
/// Called after IME activation and after every keystroke in insert-like
/// modes so the CJK candidate window stays next to the caret in real time.
/// Uses `get_caret_draw_pos` (editor-local) + `get_global_position`
/// (window-relative) for correct positioning in both docked and floating
/// script editors.
fn update_ime_position(editor: &Gd<CodeEdit>) {
    if !ime_supported() {
        return;
    }
    let caret_pos = editor.get_caret_draw_pos();
    let global_pos = editor.get_global_position();
    let ime_pos = Vector2i::new(
        (global_pos.x + caret_pos.x) as i32,
        (global_pos.y + caret_pos.y) as i32,
    );
    let window_id = editor
        .get_window()
        .map(|w| w.get_window_id())
        .unwrap_or(DisplayServer::MAIN_WINDOW_ID);
    DisplayServer::singleton()
        .window_set_ime_position_ex(ime_pos)
        .window_id(window_id)
        .done();
    log::trace!(
        "IME position updated to ({}, {}) window_id={}",
        ime_pos.x,
        ime_pos.y,
        window_id
    );
}

// ═══════════════════════════════════════════════════════════════════════════════
// Multi-cursor pipeline helpers
// ═══════════════════════════════════════════════════════════════════════════════

/// Gap 2: Import mouse-added Ctrl+Click carets from Godot into vim-core.
///
/// Called before `process_key` so the engine sees any carets the user added
/// via mouse interaction since the last keystroke.
///
/// Delegates to `compute_import_action` (in `multi_cursor::sync`) for the
/// algorithm, making that function the single source of truth for the
/// Godot→Engine import decision logic.
fn import_godot_carets_into_engine(session: &mut vim_core::execution::VimSession<GodotHost>) {
    use crate::multi_cursor::sync::{compute_import_action, ImportAction};
    use vim_core::execution::MultiCursorContext;
    use vim_core::primitives::Offset;
    use vim_core::state::MultiCursorCommand;

    let editor_id = session.host().editor().instance_id();
    let last_count = session
        .host()
        .state()
        .buffer_ref(editor_id)
        .map_or(1, |b| b.last_caret_count());

    // Fast path: if caret count hasn't changed, skip the text allocation entirely.
    let current_count = session.host().editor().get_caret_count() as usize;
    if current_count == last_count {
        return;
    }

    // Only allocate text/line_index now that we know an import is needed.
    let text = session.host().text_cache().to_owned();
    let line_index = session.host().line_index().clone();

    // Compute the import action using the shared algorithm.
    // Scope the mutable editor borrow so it's released before engine access.
    let action = {
        let (editor, _state, pending_ui_actions) = session.host_mut().editor_and_state_mut();
        let port = crate::bridge::port_impl::CodeEditPort(editor, pending_ui_actions);
        compute_import_action(&port, last_count, &line_index, &text)
    };

    match action {
        ImportAction::NoChange => return,
        ImportAction::AddCursors(offsets) => {
            let line_count = line_index.line_count();
            let host_cursor = {
                use vim_core::execution::VimHost;
                session.host().cursor_offset()
            };
            let (engine, _host) = session.engine_and_host_mut();
            // Fix the stale primary cursor before adding secondaries.
            // The keybinding path bypasses process_key, so the engine's
            // primary is wherever the last command left it — not where
            // Godot's caret actually is. sync_primary_cursor fixes this.
            engine.sync_primary_cursor(host_cursor);
            let ctx = MultiCursorContext {
                text: &text,
                search_pattern: None,
                line_count,
            };
            for offset in &offsets {
                if let Err(e) = engine.execute_multi_cursor(
                    &MultiCursorCommand::AddCursor(Offset::new(*offset)),
                    &ctx,
                ) {
                    log::debug!("multi-cursor import AddCursor: {e}");
                }
            }
        }
        ImportAction::FullResync(new_secondary_offsets) => {
            let line_count = line_index.line_count();
            let host_cursor = {
                use vim_core::execution::VimHost;
                session.host().cursor_offset()
            };
            let (engine, _host) = session.engine_and_host_mut();
            engine.sync_primary_cursor(host_cursor);
            let ctx = MultiCursorContext {
                text: &text,
                search_pattern: None,
                line_count,
            };
            if let Err(e) = engine.execute_multi_cursor(&MultiCursorCommand::ClearSecondary, &ctx) {
                log::debug!("multi-cursor import ClearSecondary: {e}");
            }
            for offset in &new_secondary_offsets {
                if let Err(e) = engine.execute_multi_cursor(
                    &MultiCursorCommand::AddCursor(Offset::new(*offset)),
                    &ctx,
                ) {
                    log::debug!("multi-cursor import AddCursor: {e}");
                }
            }
        }
    }

    // Update buffer state's last_caret_count.
    let current_count = session.host().editor().get_caret_count() as usize;
    let buf = session.host_mut().state_mut().buffer(editor_id);
    buf.set_last_caret_count(current_count);
}

/// The last write of an engine pass into the CodeEdit: the engine's carets,
/// then the completion popup derived from them. `typed` is the character key
/// that started the pass, if it was one; `replayed` is vim-core's
/// `ProcessResult::replayed` for it.
pub(crate) fn finish_engine_pass(
    session: &mut vim_core::execution::VimSession<GodotHost>,
    typed: Option<char>,
    replayed: bool,
) {
    sync_multi_cursors_to_godot(session);
    let mode = session.engine().mode();
    session
        .host_mut()
        .follow_completion(mode.is_insert() || mode.is_replace(), typed, replayed);
}

/// Normal mode with nothing left to leave: the Insert an Insert `<C-o>`
/// returns to is still pending in Normal (its command may wait for a save),
/// and Esc ends it (normal.c `nv_esc()` clears `restart_edit`).
pub(crate) fn left_to_normal(engine: &vim_core::execution::VimEngine) -> bool {
    engine.mode().is_normal() && engine.state().return_to().is_none()
}

/// The host's undo bookkeeping at the end of an engine entry, balanced by
/// the engine's own open group.
pub(crate) fn finish_undo_entry(session: &mut vim_core::execution::VimSession<GodotHost>) {
    let (engine, host) = session.engine_and_host_mut();
    let undolevels = engine.options().undolevels();
    let tree = engine.undo_tree_mut();
    host.finish_undo_entry(tree.has_pending_group(), tree, undolevels);
}

/// Gaps 1 & 5: Sync multi-cursor positions (and visual selections) to Godot
/// after process_key completes.
///
/// Only activates when cursor_count > 1 (multi-cursor is active). When only
/// one cursor exists, the normal single-cursor path handles positioning.
fn sync_multi_cursors_to_godot(session: &mut vim_core::execution::VimSession<GodotHost>) {
    let cursor_count = session.engine().state().multi_cursor().selections().len();

    // Single cursor: dispatch placed the primary, except on the pass that
    // leaves multi-cursor, where it skipped SetCursor (handled below).
    if cursor_count <= 1 {
        let editor_id = session.host().editor().instance_id();
        let was_multi = session
            .host()
            .state()
            .buffer_ref(editor_id)
            .is_some_and(|b| b.last_caret_count() > 1);

        // MC→single transition: dispatch may have skipped SetCursor effects
        // (it used Godot's stale pre-command cursor_count > 1). Reposition the
        // primary from the engine's authoritative selection state.
        let transition_pos = if was_multi {
            let selections = session.engine().state().multi_cursor().selections();
            let text = session.host().text_cache();
            let line_index = session.host().line_index();
            let offset = selections.primary().head().get();
            let lc = line_index.byte_to_line_col(text, offset);
            let scrolloff = usize_to_i32(session.engine().options().scrolloff());
            Some((lc.line, lc.col, scrolloff))
        } else {
            None
        };

        let host = session.host_mut();
        let (editor, state, pending_ui_actions) = host.editor_and_state_mut();
        let mut port = crate::bridge::port_impl::CodeEditPort(editor, pending_ui_actions);
        port.remove_secondary_carets();

        if let Some((line, col, scrolloff)) = transition_pos {
            port.set_caret_line_unfold(line);
            port.set_caret_column(col);
            crate::effects::cursor::enforce_scrolloff(&mut port, scrolloff);
        }

        let buf = state.buffer(editor_id);
        buf.set_last_caret_count(1);
        return;
    }

    // Collect all data from immutable borrows into owned vecs before mutating.
    let (positions, visual_selections, editor_id, scrolloff) = {
        let selections = session.engine().state().multi_cursor().selections();
        let text = session.host().text_cache();
        let line_index = session.host().line_index();
        let mode = session.engine().mode();
        let eid = session.host().editor().instance_id();
        let scrolloff = usize_to_i32(session.engine().options().scrolloff());

        let positions: Vec<(usize, usize, usize)> = selections
            .ranges()
            .iter()
            .map(|r| {
                let offset = r.head().get();
                let lc = line_index.byte_to_line_col(text, offset);
                (lc.line as usize, lc.col as usize, offset)
            })
            .collect();

        // Gap 5: Compute per-cursor visual selections in Godot-ready coordinates.
        // Converts Vim-inclusive selections to Godot-exclusive [from, to) format
        // with +1 on the far end, matching handle_set_selection in cursor.rs.
        let visual_selections: Option<Vec<(usize, usize, usize, usize)>> =
            if let Some(vt) = mode.visual_type() {
                use vim_core::primitives::VisualType;
                Some(
                    selections
                        .ranges()
                        .iter()
                        .map(|r| {
                            let anchor_offset = r.anchor().get();
                            let head_offset = r.head().get();
                            let anchor_lc = line_index.byte_to_line_col(text, anchor_offset);
                            let head_lc = line_index.byte_to_line_col(text, head_offset);
                            let (al, ac) = (anchor_lc.line as usize, anchor_lc.col as usize);
                            let (hl, hc) = (head_lc.line as usize, head_lc.col as usize);

                            match vt {
                                VisualType::Char => {
                                    if head_offset >= anchor_offset {
                                        let line_len = line_index.line_char_count(text, hl);
                                        (al, ac, hl, (hc + 1).min(line_len))
                                    } else {
                                        let line_len = line_index.line_char_count(text, al);
                                        (al, (ac + 1).min(line_len), hl, hc)
                                    }
                                }
                                VisualType::Line => {
                                    let top = al.min(hl);
                                    let bot = al.max(hl);
                                    let bot_len = line_index.line_char_count(text, bot);
                                    if hl >= al {
                                        (top, 0, bot, bot_len)
                                    } else {
                                        (bot, bot_len, top, 0)
                                    }
                                }
                                VisualType::Block => {
                                    let min_col = ac.min(hc);
                                    let max_col = ac.max(hc);
                                    let line_len = line_index.line_char_count(text, hl);
                                    if hc <= ac {
                                        (hl, (max_col + 1).min(line_len), hl, min_col)
                                    } else {
                                        (hl, min_col, hl, (max_col + 1).min(line_len))
                                    }
                                }
                                _ => {
                                    if head_offset >= anchor_offset {
                                        let line_len = line_index.line_char_count(text, hl);
                                        (al, ac, hl, (hc + 1).min(line_len))
                                    } else {
                                        let line_len = line_index.line_char_count(text, al);
                                        (al, (ac + 1).min(line_len), hl, hc)
                                    }
                                }
                            }
                        })
                        .collect(),
                )
            } else {
                None
            };

        (positions, visual_selections, eid, scrolloff)
    };

    // Mutably borrow host to sync — use split borrow helper.
    let host = session.host_mut();
    let (editor, state, pending_ui_actions) = host.editor_and_state_mut();
    let mut port = crate::bridge::port_impl::CodeEditPort(editor, pending_ui_actions);
    let buffer_state = state.buffer(editor_id);

    // Gap 1: Sync cursor positions to editor.
    crate::multi_cursor::sync::sync_cursors_to_editor(&positions, &mut port, buffer_state);

    // Gap 5: Sync visual selections if applicable.
    if let Some(ref sels) = visual_selections {
        crate::multi_cursor::sync::sync_selections_to_editor(sels, &mut port);
    }

    if !positions.is_empty() {
        let primary_line = positions[0].0 as i32;
        port.set_caret_line_unfold(primary_line);
        port.adjust_viewport_to_caret();
        crate::effects::cursor::enforce_scrolloff(&mut port, scrolloff);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vim_core::keymap::{Key, KeyEvent, Modifiers};

    #[test]
    fn the_ime_is_on_only_where_text_is_typed() {
        use vim_core::primitives::{Mode, VisualType};
        let rows = [
            (Mode::Normal, false),
            (Mode::Visual(VisualType::Char), false),
            (Mode::Visual(VisualType::Line), false),
            (Mode::Visual(VisualType::Block), false),
            (Mode::Select(VisualType::Char), false),
            (Mode::Insert, true),
            (Mode::Replace, true),
            (Mode::VirtualReplace, true),
            (Mode::CommandLine, true),
        ];
        for (mode, want) in rows {
            assert_eq!(keeps_ime(mode), want, "{mode:?}");
        }
    }

    #[test]
    fn normalize_with_latin_key_returns_latin() {
        let cyrillic_event =
            KeyEvent::new(Key::Char('\u{043E}'), Modifiers::ALT).with_latin(Key::Char('j'));
        let normalized = normalize_key_for_mapping(cyrillic_event);
        assert_eq!(normalized.key(), Key::Char('j'));
        assert_eq!(normalized.modifiers(), Modifiers::ALT);
    }

    #[test]
    fn normalize_without_latin_key_returns_original() {
        let ascii_event = KeyEvent::new(Key::Char('j'), Modifiers::ALT);
        let normalized = normalize_key_for_mapping(ascii_event);
        assert_eq!(normalized.key(), Key::Char('j'));
        assert_eq!(normalized.modifiers(), Modifiers::ALT);
    }

    #[test]
    fn normalize_preserves_ctrl_modifier() {
        let event = KeyEvent::new(Key::Char('\u{043E}'), Modifiers::CTRL | Modifiers::ALT)
            .with_latin(Key::Char('j'));
        let normalized = normalize_key_for_mapping(event);
        assert_eq!(normalized.key(), Key::Char('j'));
        assert_eq!(normalized.modifiers(), Modifiers::CTRL | Modifiers::ALT);
    }

    #[test]
    fn normalize_no_modifiers() {
        let event =
            KeyEvent::new(Key::Char('\u{043E}'), Modifiers::NONE).with_latin(Key::Char('j'));
        let normalized = normalize_key_for_mapping(event);
        assert_eq!(normalized.key(), Key::Char('j'));
        assert_eq!(normalized.modifiers(), Modifiers::NONE);
    }

    #[test]
    fn normalize_special_key_unchanged() {
        let event = KeyEvent::new(Key::Escape, Modifiers::NONE);
        let normalized = normalize_key_for_mapping(event);
        assert_eq!(normalized.key(), Key::Escape);
    }
}

#[cfg(test)]
const HANDLED_VISUAL_TYPES: &[vim_core::primitives::VisualType] = &[
    vim_core::primitives::VisualType::Char,
    vim_core::primitives::VisualType::Line,
    vim_core::primitives::VisualType::Block,
];

#[cfg(test)]
mod visual_type_coverage_tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn visual_type_dispatch_covers_all_variants() {
        let handled: HashSet<_> = HANDLED_VISUAL_TYPES.iter().copied().collect();
        let all: HashSet<_> = vim_core::primitives::VisualType::ALL
            .iter()
            .copied()
            .collect();
        let missing: Vec<_> = all.difference(&handled).collect();
        assert!(
            missing.is_empty(),
            "Unhandled VisualType variants: {:?}",
            missing
        );
    }

    #[test]
    fn handled_visual_types_has_no_duplicates() {
        let mut seen = HashSet::new();
        for kind in HANDLED_VISUAL_TYPES {
            assert!(
                seen.insert(kind),
                "Duplicate in HANDLED_VISUAL_TYPES: {:?}",
                kind
            );
        }
    }
}

#[cfg(test)]
const HANDLED_DEFERRED_ACTIONS: &[vim_core::execution::host_api::DeferredActionKind] =
    &[vim_core::execution::host_api::DeferredActionKind::WindowNav];

#[cfg(test)]
mod deferred_action_coverage_tests {
    use super::*;
    use std::collections::HashSet;
    use vim_core::execution::host_api::DeferredActionKind;

    #[test]
    fn deferred_action_dispatch_covers_all_variants() {
        let handled: HashSet<_> = HANDLED_DEFERRED_ACTIONS.iter().copied().collect();
        let all: HashSet<_> = DeferredActionKind::ALL.iter().copied().collect();
        let missing: Vec<_> = all.difference(&handled).collect();
        assert!(
            missing.is_empty(),
            "Unhandled DeferredActionKind variants: {:?}",
            missing
        );
    }

    #[test]
    fn handled_deferred_actions_has_no_duplicates() {
        let mut seen = HashSet::new();
        for kind in HANDLED_DEFERRED_ACTIONS {
            assert!(
                seen.insert(kind),
                "Duplicate in HANDLED_DEFERRED_ACTIONS: {:?}",
                kind
            );
        }
    }
}
