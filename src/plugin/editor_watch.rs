//! The watch on Godot's completion popup, run inside Godot's own calls on
//! the attached CodeEdit.
//!
//! `code_completion_requested` is emitted inside Godot's typing and its
//! completion timer, while `handle_gui_input` may hold the plugin. A slot
//! bound to the plugin would fail to bind there, so the slot is a Rust
//! callable linked to the editor that touches only the thread-local state
//! below, as `file_ops` keeps its queue.
//!
//! No slot watches `lines_edited_from`: the pull compares Godot's text
//! with the cache and takes the edit's span and caret from that
//! (`controller/sync.rs` `text_step`), and an IME preedit leaves the
//! version it checks unchanged, so line ranges would decide nothing.

use std::cell::RefCell;

use godot::classes::CodeEdit;
use godot::prelude::*;

const SIG_CODE_COMPLETION_REQUESTED: &str = "code_completion_requested";

#[derive(Default)]
struct WatchState {
    /// Godot's popup is not wanted now: Normal, Visual, or a key the
    /// engine holds.
    cancel: bool,
    /// The user asked for the popup with this key.
    user_query: bool,
    /// Popups the watch cancelled.
    cancels: u64,
    slot: Option<(InstanceId, Callable)>,
}

thread_local! {
    static STATE: RefCell<WatchState> = RefCell::default();
}

/// The `code_completion_requested` slot's decision: `true` cancels the
/// popup Godot is opening. A user query lets one through.
fn completion_requested() -> bool {
    STATE.with_borrow_mut(|s| {
        let asked = std::mem::take(&mut s.user_query);
        let cancel = s.cancel && !asked;
        if cancel {
            s.cancels += 1;
        }
        cancel
    })
}

/// Whether a popup Godot opens now is cancelled.
pub(super) fn set_cancel(cancel: bool) {
    STATE.with_borrow_mut(|s| s.cancel = cancel);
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
    // Through Godot's own `connect`: gdext's wrapper keeps every Rust
    // callable for a hot reload this library does not allow (`reloadable =
    // false`) and warns about each one at exit. `detach` disconnects it.
    let signal = SIG_CODE_COMPLETION_REQUESTED;
    let err = editor.call("connect", &[signal.to_variant(), completion.to_variant()]);
    if err.try_to::<i64>().ok() != Some(0) {
        log::warn!("editor_watch: could not connect {signal}: {err}");
    }
    STATE.with_borrow_mut(|s| s.slot = Some((editor.instance_id(), completion)));
}

/// Disconnect the watch from the editor it was connected to.
pub(super) fn detach() {
    let Some((id, completion)) = STATE.with_borrow_mut(|s| {
        s.user_query = false;
        s.slot.take()
    }) else {
        return;
    };
    let Ok(mut editor) = Gd::<CodeEdit>::try_from_instance_id(id) else {
        return;
    };
    if editor.is_connected(SIG_CODE_COMPLETION_REQUESTED, &completion) {
        editor.disconnect(SIG_CODE_COMPLETION_REQUESTED, &completion);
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
        assert!(!completion_requested(), "Insert keeps Godot's popup");
        assert_eq!(cancels(), 1);
    }

    /// Ctrl+Space in Normal opens Godot's popup: the query lets that one
    /// through, and only that one.
    #[test]
    fn a_user_query_lets_one_popup_through() {
        reset();
        set_cancel(true);
        mark_user_query();
        assert!(!completion_requested());
        assert!(completion_requested(), "the mark is used up");
        mark_user_query();
        clear_user_query();
        assert!(completion_requested(), "a mark lasts one key");
    }
}
