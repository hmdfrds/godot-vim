//! One Godot undo step per engine pass.
//!
//! A replay (a macro, a mapping, `.`) runs key by key, each key its own
//! [`super::dispatch::dispatch`] and its own complex operation, so Godot's
//! undo took it apart. The pass's first change opens one complex operation
//! around all of them, Godot's own typing of replayed keys included, and
//! the end of the engine entry closes it with `start_action(ACTION_NONE)`,
//! so the next edit is a step of its own. Godot counts nested complex
//! operations (`text_edit.cpp` `begin_complex_operation`), so each
//! dispatch's guard inside it joins it.

use crate::bridge::port::TextEditorPort;

/// The pass's complex operation: closed, or open since the pass's first
/// change.
#[derive(Debug, Default)]
pub(crate) struct PassUndo {
    open: bool,
}

impl PassUndo {
    /// Before a change of the pass: open the operation once. Godot's own
    /// action open before the pass is closed first, so the pass never
    /// joins it.
    pub(crate) fn open<E: TextEditorPort + ?Sized>(&mut self, editor: &mut E) {
        if !self.open {
            editor.close_godot_action();
            editor.begin_complex_operation();
            self.open = true;
        }
    }

    /// End of the pass. Only an operation a change opened is closed, so no
    /// empty pair reaches Godot.
    pub(crate) fn close<E: TextEditorPort + ?Sized>(&mut self, editor: &mut E) {
        if std::mem::take(&mut self.open) {
            editor.end_complex_operation();
            editor.close_godot_action();
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }
}

/// [`PassUndo::open`] when the dispatch runs inside an engine entry.
pub(crate) fn open_pass<E: TextEditorPort + ?Sized>(pass: Option<&mut PassUndo>, editor: &mut E) {
    if let Some(pass) = pass {
        pass.open(editor);
    }
}
