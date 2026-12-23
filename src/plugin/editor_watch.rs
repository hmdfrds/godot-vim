//! The watch on Godot's completion popup and the OS IME, run inside Godot's
//! own calls on the attached CodeEdit.
//!
//! `code_completion_requested` is emitted inside Godot's typing and its
//! completion timer, and `draw` inside any redraw, while `handle_gui_input`
//! may hold the plugin. A slot bound to the plugin would fail to bind there,
//! so each slot is a Rust callable linked to the editor that touches only
//! the thread-local state below, as `file_ops` keeps its queue.
//!
//! No slot watches `lines_edited_from`: the pull compares Godot's text
//! with the cache and takes the edit's span and caret from that
//! (`controller/sync.rs` `text_step`), and an IME preedit leaves the
//! version it checks unchanged, so line ranges would decide nothing.

use std::cell::RefCell;

use godot::classes::display_server::Feature;
use godot::classes::{CodeEdit, DisplayServer};
use godot::prelude::*;

const SIG_CODE_COMPLETION_REQUESTED: &str = "code_completion_requested";
const SIG_DRAW: &str = "draw";

#[derive(Default)]
struct WatchState {
    /// Godot's popup is not wanted now: Normal, Visual, or a key the
    /// engine holds.
    cancel: bool,
    /// The user asked for the popup with this key.
    user_query: bool,
    /// godot-vim is asking for the popup itself (`own_request`).
    own: bool,
    /// Godot typed a key since the popup was last unwanted: its completion
    /// timer, which starts only for its own typing, belongs to this insert.
    typed_since: bool,
    /// Popups the watch cancelled.
    cancels: u64,
    /// The watch let a popup through since the last [`take_let_through`].
    let_through: bool,
    /// The OS IME stays off: outside Insert, Replace and the command line.
    ime_off: bool,
    /// The editor and its slots, by signal.
    slots: Option<(InstanceId, Vec<(&'static str, Callable)>)>,
}

thread_local! {
    static STATE: RefCell<WatchState> = RefCell::default();
}

/// The `code_completion_requested` slot's decision: `true` cancels the
/// popup Godot is opening. A user query lets one through.
fn completion_requested() -> bool {
    STATE.with_borrow_mut(|s| {
        let asked = std::mem::take(&mut s.user_query) || s.own;
        let cancel = (s.cancel || !s.typed_since) && !asked;
        if cancel {
            s.cancels += 1;
        } else {
            s.let_through = true;
        }
        cancel
    })
}

/// Whether a popup was let through since the last call. Godot accepts a
/// row the user clicks with no key and closes the popup before its
/// deferred `text_changed` (`code_edit.cpp` `confirm_code_completion`), so
/// no entry sees the popup open: the pull asks this instead.
pub(crate) fn take_let_through() -> bool {
    STATE.with_borrow_mut(|s| std::mem::take(&mut s.let_through))
}

/// Whether a popup Godot opens now is cancelled. A timer Godot started
/// before the popup was unwanted (`pri<Esc>a` inside its delay) stays
/// cancelled until Godot types again.
pub(super) fn set_cancel(cancel: bool) {
    STATE.with_borrow_mut(|s| {
        s.cancel = cancel;
        s.typed_since &= !cancel;
    });
}

/// Whether the OS IME is kept off. TextEdit turns it on in every draw while
/// focused (`text_edit.cpp` `_update_ime_window_position`), the caret blink
/// included, and a preedit over a Visual selection deletes the selection.
pub(super) fn set_ime_off(off: bool) {
    STATE.with_borrow_mut(|s| s.ime_off = off);
}

fn ime_off() -> bool {
    STATE.with_borrow(|s| s.ime_off)
}

/// Godot typed a key for Insert mode.
pub(super) fn note_typed() {
    STATE.with_borrow_mut(|s| s.typed_since = true);
}

/// A mapping or a replay edited the text: a completion timer Godot started
/// for the keys before it (the prefix the mapping took back) is cancelled
/// until Godot types again.
pub(crate) fn forget_typed() {
    STATE.with_borrow_mut(|s| s.typed_since = false);
}

/// Run `request`, a popup request godot-vim makes itself, which the watch
/// lets through.
pub(crate) fn own_request<R>(request: impl FnOnce() -> R) -> R {
    let was = STATE.with_borrow_mut(|s| std::mem::replace(&mut s.own, true));
    let result = request();
    STATE.with_borrow_mut(|s| s.own = was);
    result
}

/// The key being routed asks for the popup (Ctrl+Space, or the key the
/// user set for Godot's query).
pub(super) fn mark_user_query() {
    STATE.with_borrow_mut(|s| s.user_query = true);
}

/// A new key: a query mark is good for the key that set it only.
pub(super) fn clear_user_query() {
    STATE.with_borrow_mut(|s| s.user_query = false);
}

/// Turn the OS IME off for `editor`'s window, after TextEdit's draw turned
/// it on. The `draw` signal follows `NOTIFICATION_DRAW` (canvas_item.cpp
/// `_redraw_callback`). TextEdit turns it on in every draw while focused,
/// under the same three conditions checked here (text_edit.cpp
/// `_update_ime_window_position`), and no display server skips a repeated
/// call, so the call is needed after each draw, never a repeat.
fn keep_ime_off(editor: &Gd<CodeEdit>) {
    if !editor.has_focus() {
        return;
    }
    let mut display = DisplayServer::singleton();
    if !display.has_feature(Feature::IME) {
        return;
    }
    let Some(window) = editor.get_window() else {
        return;
    };
    display
        .window_set_ime_active_ex(false)
        .window_id(window.get_window_id())
        .done();
}

/// Connect the watch to `editor`, immediate.
pub(super) fn attach(editor: &mut Gd<CodeEdit>) {
    detach();
    let mut cancelled = editor.clone();
    let completion = Callable::from_linked_fn("editor_watch_completion", editor, move |_| {
        if completion_requested() {
            log::debug!("editor_watch: Godot's popup cancelled, not asked for");
            cancelled.cancel_code_completion();
        }
        Variant::nil()
    });
    let drawn = editor.clone();
    let draw = Callable::from_linked_fn("editor_watch_draw", editor, move |_| {
        if ime_off() {
            keep_ime_off(&drawn);
        }
        Variant::nil()
    });
    let slots = vec![
        (SIG_CODE_COMPLETION_REQUESTED, completion),
        (SIG_DRAW, draw),
    ];
    for (signal, slot) in &slots {
        // Through Godot's own `connect`: gdext's wrapper keeps every Rust
        // callable for a hot reload this library does not allow
        // (`reloadable = false`) and warns about each one at exit. `detach`
        // disconnects them.
        let err = editor.call("connect", &[signal.to_variant(), slot.to_variant()]);
        if err.try_to::<i64>().ok() != Some(0) {
            log::warn!("editor_watch: could not connect {signal}: {err}");
        }
    }
    STATE.with_borrow_mut(|s| s.slots = Some((editor.instance_id(), slots)));
}

/// Disconnect the watch from the editor it was connected to.
pub(super) fn detach() {
    let Some((id, slots)) = STATE.with_borrow_mut(|s| {
        s.user_query = false;
        s.let_through = false;
        s.slots.take()
    }) else {
        return;
    };
    let Ok(mut editor) = Gd::<CodeEdit>::try_from_instance_id(id) else {
        return;
    };
    for (signal, slot) in &slots {
        if editor.is_connected(*signal, slot) {
            editor.disconnect(*signal, slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reset() {
        STATE.with_borrow_mut(|s| *s = WatchState::default());
    }

    fn cancels() -> u64 {
        STATE.with_borrow(|s| s.cancels)
    }

    /// Normal mode, or a key the engine holds: the popup Godot opens late
    /// (its timer after a fast `foo<Esc>`) is cancelled.
    #[test]
    fn a_popup_nobody_asked_for_is_cancelled() {
        reset();
        set_cancel(true);
        assert!(completion_requested());
        assert_eq!(cancels(), 1);
        set_cancel(false);
        note_typed();
        assert!(!completion_requested(), "Insert keeps Godot's popup");
        assert_eq!(cancels(), 1);
        assert!(take_let_through());
        assert!(!take_let_through(), "taken once");
    }

    /// `pri<Esc>a` inside Godot's delay: the timer pri started fires back in
    /// Insert, and its popup is cancelled until Godot types again.
    #[test]
    fn a_timer_from_before_the_esc_opens_no_popup() {
        reset();
        set_cancel(false);
        note_typed();
        set_cancel(true);
        set_cancel(false);
        assert!(completion_requested());
        note_typed();
        assert!(!completion_requested());
    }

    /// `inoremap ;i pri`: Godot's timer for the `;` fires after the mapping
    /// put `pri` in its place.
    #[test]
    fn a_timer_from_before_a_mapping_opens_no_popup() {
        reset();
        set_cancel(false);
        note_typed();
        forget_typed();
        assert!(completion_requested());
        note_typed();
        assert!(!completion_requested());
    }

    /// godot-vim's own requests (its delay timer, the follow after engine
    /// edits, Ctrl+N) are let through, and only while they run.
    #[test]
    fn godot_vims_own_requests_are_let_through() {
        reset();
        set_cancel(false);
        assert!(!own_request(completion_requested));
        set_cancel(true);
        assert!(!own_request(completion_requested), "Ctrl+N in a held state");
        assert!(completion_requested(), "only inside the request");
    }

    /// Ctrl+Space in Normal opens Godot's popup: the query lets that one
    /// through, and only that one.
    #[test]
    fn a_user_query_lets_one_popup_through() {
        reset();
        set_cancel(true);
        mark_user_query();
        assert!(!completion_requested());
        note_typed();
        assert!(completion_requested(), "the mark is used up");
        mark_user_query();
        clear_user_query();
        assert!(completion_requested(), "a mark lasts one key");
    }
}
