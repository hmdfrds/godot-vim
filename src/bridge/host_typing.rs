//! Godot types a key a replay hands back (`VimHost::type_key`), so a
//! repeated key lands as the live one did: a printable through a key event
//! pushed into the CodeEdit's viewport, Backspace, Tab and Shift+Tab through
//! the CodeEdit's own `backspace()`, `do_indent()` and `unindent_lines()`.
//!
//! The push carries device -2 (`InputEvent::DEVICE_ID_INTERNAL`), for which
//! `Control::_call_gui_input` emits no `gui_input` signal, so the plugin's
//! handler is not entered again while it is bound. `push_input` clears the
//! handled flag, so the outer key is accepted again after every push, never
//! before; a push nothing accepted leaves the flag clear, and the outer key
//! would type too.

use godot::classes::{CodeEdit, InputEventKey};
use godot::global::Key as GodotKey;
use godot::obj::{Gd, NewGd};
use vim_core::execution::{ExternalEdit, ExternalEditKind, HostTypeOutcome, HostTypeRequest};
use vim_core::keymap::{Key, KeyEvent, Modifiers};
use vim_core::primitives::{Offset, Range};
use vim_core::state::SelectionEnd;

/// Where the key that runs the engine came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyStage {
    /// The attached CodeEdit's `gui_input`: Godot types a pushed key there.
    GuiInput,
    /// The plugin's `_input`, before the CodeEdit saw the key.
    Input,
}

/// `InputEvent::DEVICE_ID_INTERNAL`.
const DEVICE_ID_INTERNAL: i32 = -2;

/// What Godot does to type a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stroke {
    Char(char),
    Backspace,
    Indent,
    Unindent,
}

impl Stroke {
    pub(crate) fn of(key: KeyEvent) -> Option<Self> {
        if let Some(c) = key.as_char() {
            return Some(Self::Char(c));
        }
        match (key.key(), key.modifiers()) {
            (Key::Backspace, Modifiers::NONE) => Some(Self::Backspace),
            (Key::Tab, Modifiers::NONE) => Some(Self::Indent),
            (Key::Tab, Modifiers::SHIFT) => Some(Self::Unindent),
            _ => None,
        }
    }
}

/// The editor calls a host typing needs.
pub(crate) trait TypingPort {
    /// Godot can type into it now: focused, editable, no composition open,
    /// one caret.
    fn can_type(&self) -> bool;
    fn line_count(&self) -> i32;
    /// Line `line`, without its line break.
    fn line(&self, line: i32) -> String;
    /// Caret line and column, in chars.
    fn caret(&self) -> (i32, i32);
    /// Select from `origin` to the caret at `caret`.
    fn select(&mut self, origin: (i32, i32), caret: (i32, i32));
    /// Push `c` as a typed key; whether it was handled right after.
    fn push_char(&mut self, c: char) -> bool;
    fn backspace(&mut self);
    fn indent(&mut self);
    fn unindent(&mut self);
    /// Accept the key being handled and mark it handled.
    fn accept(&mut self);
}

/// Type `request` through `port`. `ready` is whether the key that runs the
/// engine is the CodeEdit's own (`KeyStage::GuiInput`); `before` runs once
/// Godot will type, before it does. `line_start` is the byte offset of a
/// line's start in the text before the key.
///
/// Only the lines the key can change are read: the caret's and the
/// selection's, one more on each side (Backspace at column 0 joins the line
/// above), never the whole document.
pub(crate) fn type_key<P: TypingPort + ?Sized>(
    port: &mut P,
    ready: bool,
    request: &HostTypeRequest,
    before: impl FnOnce(&mut P),
    line_start: &dyn Fn(i32) -> usize,
) -> HostTypeOutcome {
    let Some(stroke) = Stroke::of(request.key()) else {
        return HostTypeOutcome::Unsupported;
    };
    if !ready || !port.can_type() {
        return HostTypeOutcome::Unsupported;
    }
    let caret = port.caret();
    let origin = match request {
        HostTypeRequest::Selected { other_end, .. } => Some(move_chars(port, caret, *other_end)),
        _ => None,
    };
    let count_before = port.line_count();
    let low = origin.map_or(caret.0, |o| o.0.min(caret.0));
    let high = origin.map_or(caret.0, |o| o.0.max(caret.0));
    let mut span = ((low - 1).max(0), (high + 1).min(count_before - 1));
    let mut text_before = span_text(port, span.0, span.1);
    before(port);
    if let Some(origin) = origin {
        port.select(origin, caret);
    }
    let handled = match stroke {
        Stroke::Char(c) => port.push_char(c),
        Stroke::Backspace => {
            port.backspace();
            true
        }
        Stroke::Indent => {
            port.indent();
            true
        }
        Stroke::Unindent => {
            port.unindent();
            true
        }
    };
    port.accept();
    if !handled {
        return HostTypeOutcome::Rejected;
    }
    let grown = port.line_count() - count_before;
    let (line, col) = port.caret();
    let mut last_after = span.1 + grown;
    // The caret left the lines read: the lines between are unchanged, so
    // they read the same before and after.
    if line < span.0 {
        let above = span_text(port, line, span.0 - 1);
        text_before = format!("{above}\n{text_before}");
        span.0 = line;
    }
    if line > last_after {
        let below = span_text(port, last_after + 1, line);
        text_before = format!("{text_before}\n{below}");
        last_after = line;
    }
    let text_after = span_text(port, span.0, last_after);
    let caret_after = byte_of(&text_after, line - span.0, col);
    let edit = edit_between(&text_before, &text_after, caret_after);
    HostTypeOutcome::Typed(shifted(&edit, line_start(span.0)))
}

/// Lines `first..=last` joined by line breaks.
fn span_text<P: TypingPort + ?Sized>(port: &P, first: i32, last: i32) -> String {
    let mut text = String::new();
    for line in first..=last {
        if line > first {
            text.push('\n');
        }
        text.push_str(&port.line(line));
    }
    text
}

/// `edit` with its offsets moved `by` bytes on.
fn shifted(edit: &ExternalEdit, by: usize) -> ExternalEdit {
    ExternalEdit::new(
        Range::new(
            Offset::new(edit.deleted().start().get() + by),
            Offset::new(edit.deleted().end().get() + by),
        ),
        edit.inserted().as_str(),
        Offset::new(edit.caret_after().get() + by),
        ExternalEditKind::Typed,
    )
}

/// The one edit that turns `before` into `after`, at char boundaries.
pub(crate) fn edit_between(before: &str, after: &str, caret_after: usize) -> ExternalEdit {
    let prefix: usize = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let max_suffix = before.len().min(after.len()) - prefix;
    let mut suffix = 0;
    for (a, b) in before.chars().rev().zip(after.chars().rev()) {
        if a != b || suffix + a.len_utf8() > max_suffix {
            break;
        }
        suffix += a.len_utf8();
    }
    ExternalEdit::new(
        Range::new(Offset::new(prefix), Offset::new(before.len() - suffix)),
        &after[prefix..after.len() - suffix],
        Offset::new(caret_after),
        ExternalEditKind::Typed,
    )
}

/// Byte offset of the start of `line` in `text`.
#[cfg(test)]
pub(crate) fn line_start(text: &str, line: i32) -> usize {
    byte_of(text, line, 0)
}

/// Byte offset of char column `col` on `line`, clamped as Godot clamps.
fn byte_of(text: &str, line: i32, col: i32) -> usize {
    let line = usize::try_from(line).unwrap_or(0);
    let col = usize::try_from(col).unwrap_or(0);
    let start = text
        .split_inclusive('\n')
        .take(line)
        .map(str::len)
        .sum::<usize>()
        .min(text.len());
    let rest = &text[start..];
    let line_text = rest.split('\n').next().unwrap_or("");
    start
        + line_text
            .char_indices()
            .nth(col)
            .map_or(line_text.len(), |(i, _)| i)
}

/// The position `end` chars from `caret`, line breaks counted, read line
/// by line from the caret's.
fn move_chars<P: TypingPort + ?Sized>(
    port: &P,
    caret: (i32, i32),
    end: SelectionEnd,
) -> (i32, i32) {
    let len = |line: i32| i32::try_from(port.line(line).chars().count()).unwrap_or(i32::MAX);
    let (mut line, mut col) = (caret.0, caret.1.min(len(caret.0)));
    match end {
        SelectionEnd::Before(n) => {
            let mut n = i32::try_from(n).unwrap_or(i32::MAX);
            while n > col && line > 0 {
                n -= col + 1;
                line -= 1;
                col = len(line);
            }
            (line, (col - n).max(0))
        }
        SelectionEnd::After(n) => {
            let mut n = i32::try_from(n).unwrap_or(i32::MAX);
            let last = port.line_count() - 1;
            loop {
                let room = len(line) - col;
                if n <= room {
                    return (line, col + n);
                }
                if line >= last {
                    return (line, len(line));
                }
                n -= room + 1;
                line += 1;
                col = 0;
            }
        }
    }
}

/// The attached CodeEdit as a [`TypingPort`].
pub(crate) struct CodeEditTyping<'a>(pub(crate) &'a mut Gd<CodeEdit>);

impl TypingPort for CodeEditTyping<'_> {
    fn can_type(&self) -> bool {
        let editor = &*self.0;
        editor.is_instance_valid()
            && editor.has_focus()
            && editor.is_editable()
            && !editor.has_ime_text()
            && editor.get_caret_count() == 1
            && editor.get_viewport().is_some()
    }

    fn line_count(&self) -> i32 {
        self.0.get_line_count()
    }

    fn line(&self, line: i32) -> String {
        self.0.get_line(line).to_string()
    }

    fn caret(&self) -> (i32, i32) {
        (self.0.get_caret_line(), self.0.get_caret_column())
    }

    fn select(&mut self, origin: (i32, i32), caret: (i32, i32)) {
        self.0.select(origin.0, origin.1, caret.0, caret.1);
    }

    fn push_char(&mut self, c: char) -> bool {
        let Some(mut viewport) = self.0.get_viewport() else {
            return false;
        };
        let mut event = InputEventKey::new_gd();
        event.set_keycode(GodotKey::NONE);
        event.set_unicode(u32::from(c));
        event.set_pressed(true);
        event.set_device(DEVICE_ID_INTERNAL);
        viewport.push_input_ex(&event).in_local_coords(true).done();
        viewport.is_input_handled()
    }

    fn backspace(&mut self) {
        self.0.backspace();
    }

    fn indent(&mut self) {
        self.0.do_indent();
    }

    fn unindent(&mut self) {
        self.0.unindent_lines();
    }

    fn accept(&mut self) {
        self.0.accept_event();
        if let Some(mut viewport) = self.0.get_viewport() {
            viewport.set_input_as_handled();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Godot's typing in miniature: `(` adds its closer, Backspace between
    /// a pair removes both, Tab inserts a Tab.
    struct FakeEditor {
        lines: Vec<String>,
        caret: (i32, i32),
        selection: Option<(i32, i32)>,
        ready: bool,
        handles: bool,
        calls: Vec<&'static str>,
        reads: std::cell::Cell<usize>,
    }

    impl FakeEditor {
        fn new(text: &str, caret: (i32, i32)) -> Self {
            Self {
                lines: text.split('\n').map(str::to_owned).collect(),
                caret,
                selection: None,
                ready: true,
                handles: true,
                calls: Vec::new(),
                reads: std::cell::Cell::new(0),
            }
        }

        fn cur(&mut self) -> &mut String {
            &mut self.lines[self.caret.0 as usize]
        }

        fn byte(&self, col: i32) -> usize {
            let line = &self.lines[self.caret.0 as usize];
            line.char_indices()
                .nth(col as usize)
                .map_or(line.len(), |(i, _)| i)
        }

        fn text(&self) -> String {
            self.lines.join("\n")
        }

        fn take_selection(&mut self) {
            if let Some(origin) = self.selection.take() {
                assert_eq!(origin.0, self.caret.0, "one-line selections only");
                let (from, to) = (origin.1.min(self.caret.1), origin.1.max(self.caret.1));
                let (a, b) = (self.byte(from), self.byte(to));
                self.cur().replace_range(a..b, "");
                self.caret.1 = from;
            }
        }
    }

    impl TypingPort for FakeEditor {
        fn can_type(&self) -> bool {
            self.ready
        }
        fn line_count(&self) -> i32 {
            self.lines.len() as i32
        }
        fn line(&self, line: i32) -> String {
            self.reads.set(self.reads.get() + 1);
            self.lines[line as usize].clone()
        }
        fn caret(&self) -> (i32, i32) {
            self.caret
        }
        fn select(&mut self, origin: (i32, i32), caret: (i32, i32)) {
            self.selection = Some(origin);
            self.caret = caret;
        }
        fn push_char(&mut self, c: char) -> bool {
            self.calls.push("push");
            if !self.handles {
                return false;
            }
            self.take_selection();
            let at = self.byte(self.caret.1);
            let typed = if c == '(' {
                "()".to_owned()
            } else {
                c.to_string()
            };
            self.cur().insert_str(at, &typed);
            self.caret.1 += 1;
            true
        }
        fn backspace(&mut self) {
            self.calls.push("backspace");
            if self.selection.is_some() {
                self.take_selection();
                return;
            }
            let col = self.caret.1;
            if col == 0 {
                return;
            }
            let (a, b) = (self.byte(col - 1), self.byte(col));
            let pair = self.cur()[a..].starts_with("()");
            let end = if pair { b + 1 } else { b };
            self.cur().replace_range(a..end, "");
            self.caret.1 -= 1;
        }
        fn indent(&mut self) {
            self.calls.push("indent");
            let at = self.byte(self.caret.1);
            self.cur().insert(at, '\t');
            self.caret.1 += 1;
        }
        fn unindent(&mut self) {
            self.calls.push("unindent");
        }
        fn accept(&mut self) {
            self.calls.push("accept");
        }
    }

    /// `type_key` with the line starts of the text before the key.
    fn type_in(
        ed: &mut FakeEditor,
        ready: bool,
        request: &HostTypeRequest,
        before: impl FnOnce(&mut FakeEditor),
    ) -> HostTypeOutcome {
        let text = ed.text();
        type_key(ed, ready, request, before, &|line| line_start(&text, line))
    }

    fn typed(edit: HostTypeOutcome) -> (usize, usize, String, usize) {
        let HostTypeOutcome::Typed(edit) = edit else {
            panic!("not typed: {edit:?}");
        };
        (
            edit.deleted().start().get(),
            edit.deleted().end().get(),
            edit.inserted().to_string(),
            edit.caret_after().get(),
        )
    }

    fn key(c: char) -> HostTypeRequest {
        HostTypeRequest::Key(KeyEvent::char(c))
    }

    #[test]
    fn a_char_is_typed_with_godots_own_pair() {
        let mut ed = FakeEditor::new("\tprint", (0, 6));
        let mut opened = 0;
        let outcome = type_in(&mut ed, true, &key('('), |_| opened += 1);
        assert_eq!(typed(outcome), (6, 6, "()".into(), 7));
        assert_eq!(ed.text(), "\tprint()");
        assert_eq!(opened, 1);
        assert_eq!(ed.calls, ["push", "accept"], "accepted after the push");
    }

    #[test]
    fn backspace_is_godots_backspace() {
        let mut ed = FakeEditor::new("\tfoo()", (0, 5));
        let request = HostTypeRequest::Key(KeyEvent::new(Key::Backspace, Modifiers::NONE));
        let outcome = type_in(&mut ed, true, &request, |_| {});
        assert_eq!(typed(outcome), (4, 6, String::new(), 4));
        assert_eq!(ed.text(), "\tfoo");
        assert_eq!(ed.calls, ["backspace", "accept"]);
    }

    #[test]
    fn tab_and_shift_tab_are_godots_indent() {
        let mut ed = FakeEditor::new("ab", (0, 2));
        let tab = HostTypeRequest::Key(KeyEvent::new(Key::Tab, Modifiers::NONE));
        assert_eq!(
            typed(type_in(&mut ed, true, &tab, |_| {})),
            (2, 2, "\t".into(), 3)
        );
        let stab = HostTypeRequest::Key(KeyEvent::new(Key::Tab, Modifiers::SHIFT));
        let _ = type_in(&mut ed, true, &stab, |_| {});
        assert_eq!(ed.calls.last(), Some(&"accept"));
        assert!(ed.calls.contains(&"unindent"));
    }

    #[test]
    fn a_selected_key_types_over_the_selection() {
        let mut ed = FakeEditor::new("foo bar", (0, 7));
        let request = HostTypeRequest::Selected {
            other_end: SelectionEnd::Before(3),
            key: KeyEvent::char('x'),
        };
        assert_eq!(
            typed(type_in(&mut ed, true, &request, |_| {})),
            (4, 7, "x".into(), 5)
        );
        assert_eq!(ed.text(), "foo x");
    }

    /// Not from the CodeEdit's `gui_input`, or Godot cannot type now (an
    /// extra caret, no focus, read-only, a composition open): the engine
    /// types the key, and Godot is not touched.
    #[test]
    fn unsupported_leaves_godot_alone() {
        for (ready, can_type) in [(false, true), (true, false)] {
            let mut ed = FakeEditor::new("x", (0, 1));
            ed.ready = can_type;
            let mut opened = false;
            let outcome = type_in(&mut ed, ready, &key('('), |_| opened = true);
            assert_eq!(outcome, HostTypeOutcome::Unsupported);
            assert!(!opened);
            assert!(ed.calls.is_empty());
            assert_eq!(ed.text(), "x");
        }
        let mut ed = FakeEditor::new("x", (0, 1));
        let enter = HostTypeRequest::Key(KeyEvent::enter());
        assert_eq!(
            type_in(&mut ed, true, &enter, |_| {}),
            HostTypeOutcome::Unsupported
        );
    }

    /// A push nothing took: the outer key is still accepted, the replay
    /// stops.
    #[test]
    fn a_push_nothing_handled_is_rejected() {
        let mut ed = FakeEditor::new("x", (0, 1));
        ed.handles = false;
        assert_eq!(
            type_in(&mut ed, true, &key('a'), |_| {}),
            HostTypeOutcome::Rejected
        );
        assert_eq!(ed.calls, ["push", "accept"]);
    }

    #[test]
    fn the_edit_is_at_char_boundaries() {
        let edit = edit_between("é", "éé", 4);
        assert_eq!(edit.deleted(), Range::new(Offset::new(2), Offset::new(2)));
        assert_eq!(edit.inserted().as_str(), "é");
        let edit = edit_between("aa", "a", 1);
        assert_eq!(edit.deleted(), Range::new(Offset::new(1), Offset::new(2)));
        assert_eq!(edit.inserted().as_str(), "");
        let edit = edit_between("a\nb", "a\n\tb", 3);
        assert_eq!(edit.deleted(), Range::new(Offset::new(2), Offset::new(2)));
        assert_eq!(edit.inserted().as_str(), "\t");
    }

    /// A key deep in a long script reads the lines around the caret only,
    /// and its edit is at the document's offsets.
    #[test]
    fn a_key_reads_only_the_lines_it_can_change() {
        let text: Vec<String> = (0..200).map(|i| format!("line {i}")).collect();
        let text = text.join("\n");
        let mut ed = FakeEditor::new(&text, (100, 4));
        let at = line_start(&text, 100) + 4;
        assert_eq!(
            typed(type_in(&mut ed, true, &key('x'), |_| {})),
            (at, at, "x".into(), at + 1)
        );
        assert!(ed.reads.get() <= 8, "{} lines read", ed.reads.get());
        let mut ed = FakeEditor::new(&text, (100, 4));
        let request = HostTypeRequest::Selected {
            other_end: SelectionEnd::Before(2),
            key: KeyEvent::char('y'),
        };
        let start = line_start(&text, 100) + 2;
        assert_eq!(
            typed(type_in(&mut ed, true, &request, |_| {})),
            (start, start + 2, "y".into(), start + 1)
        );
        assert_eq!(
            move_chars(&ed, (100, 4), SelectionEnd::Before(6)),
            (99, 6),
            "an end in the line above"
        );
    }

    #[test]
    fn a_selection_end_counts_line_breaks() {
        assert_eq!(
            move_chars(
                &FakeEditor::new("ab\ncd", (0, 0)),
                (1, 1),
                SelectionEnd::Before(3)
            ),
            (0, 1)
        );
        assert_eq!(
            move_chars(
                &FakeEditor::new("ab\ncd", (0, 0)),
                (0, 1),
                SelectionEnd::After(3)
            ),
            (1, 1)
        );
        assert_eq!(
            move_chars(
                &FakeEditor::new("ab", (0, 0)),
                (0, 1),
                SelectionEnd::After(9)
            ),
            (0, 2)
        );
    }
}
