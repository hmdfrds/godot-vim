//! Godot types a key a replay hands back (`VimHost::type_key`), so a
//! repeated key lands as the live one did: a printable through a key event
//! pushed into the CodeEdit's viewport, Backspace, Tab and Shift+Tab through
//! the CodeEdit's own `backspace()`, `do_indent()` and `unindent_lines()`.
//! The keys Insert mode does not act on are found by what Godot binds: a
//! [`TextKey`] through the event of its action, a [`LineOp`] through the
//! CodeEdit function its shortcut runs. Any other key is not typed. A key
//! the user assigned is routed to Godot (`route.rs`) and never recorded, so
//! a replay meets one only in a mapping or a register written by hand.
//!
//! The push carries device -2 (`InputEvent::DEVICE_ID_INTERNAL`), for which
//! `Control::_call_gui_input` emits no `gui_input` signal, so the plugin's
//! handler is not entered again while it is bound. `push_input` clears the
//! handled flag, so the outer key is accepted again after every push, never
//! before; a push nothing accepted leaves the flag clear, and the outer key
//! would type too.

use godot::classes::{CodeEdit, InputEventKey, InputMap};
use godot::global::Key as GodotKey;
use godot::obj::{Gd, NewGd, Singleton};
use vim_core::execution::{ExternalEdit, ExternalEditKind, HostTypeOutcome, HostTypeRequest};
use vim_core::keymap::{Key, KeyEvent, Modifiers};
use vim_core::primitives::{Offset, Range};
use vim_core::state::SelectionEnd;

use crate::controller::bindings::{same_key, Combo, LineOp};
use crate::controller::sync::typed_span;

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
    Text(TextKey),
    Line(LineOp),
}

/// A key the CodeEdit types through an action of its own, with no method
/// to call instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextKey {
    BackspaceWord,
    DeleteWord,
    NewLineBelow,
    NewLineAbove,
}

impl TextKey {
    const ALL: [Self; 4] = [
        Self::NewLineAbove,
        Self::NewLineBelow,
        Self::BackspaceWord,
        Self::DeleteWord,
    ];

    const fn action(self) -> &'static str {
        match self {
            Self::BackspaceWord => "ui_text_backspace_word",
            Self::DeleteWord => "ui_text_delete_word",
            Self::NewLineBelow => "ui_text_newline_blank",
            Self::NewLineAbove => "ui_text_newline_above",
        }
    }

    /// `key` as a copy of the event the action is bound to now, with the
    /// keycode or physical keycode Godot compares.
    fn event(self, key: KeyEvent) -> Option<Gd<InputEventKey>> {
        let mut map = InputMap::singleton();
        if !map.has_action(self.action()) {
            return None;
        }
        map.action_get_events(self.action())
            .iter_shared()
            .filter_map(|e| e.try_cast::<InputEventKey>().ok())
            .find(|e| {
                Combo::of_binding(e)
                    .and_then(Combo::key_event)
                    .is_some_and(|bound| same_key(bound, key))
            })
            .map(|e| {
                let mut event = e.duplicate_resource();
                event.set_pressed(true);
                event.set_device(DEVICE_ID_INTERNAL);
                event
            })
    }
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
    /// The whole text.
    fn text(&self) -> String;
    /// What Godot binds `key` to, among what a replay may type again.
    fn bound(&self, key: KeyEvent) -> Option<Stroke>;
    /// Push `key`, bound to `action`; whether it was handled right after.
    fn push_text_key(&mut self, action: TextKey, key: KeyEvent) -> bool;
    fn line_op(&mut self, op: LineOp);
    /// Accept the key being handled and mark it handled.
    fn accept(&mut self);
}

/// Type `request` through `port`. `ready` is whether the key that runs the
/// engine is the CodeEdit's own (`KeyStage::GuiInput`); `before` runs once
/// Godot will type, before it does. `line_start` is the byte offset of a
/// line's start in the text before the key.
///
/// For a character, Backspace and Tab only the lines the key can change are
/// read: the caret's and the selection's, one more on each side (Backspace
/// at column 0 joins the line above), never the whole document. The other
/// keys are rare and change neighbours, so the whole text is compared.
pub(crate) fn type_key<P: TypingPort + ?Sized>(
    port: &mut P,
    ready: bool,
    request: &HostTypeRequest,
    before: impl FnOnce(&mut P),
    line_start: &dyn Fn(i32) -> usize,
) -> HostTypeOutcome {
    if !ready || !port.can_type() {
        return HostTypeOutcome::Unsupported;
    }
    let Some(stroke) = Stroke::of(request.key()).or_else(|| port.bound(request.key())) else {
        return HostTypeOutcome::Unsupported;
    };
    let caret = port.caret();
    let origin = match request {
        HostTypeRequest::Selected { other_end, .. } => Some(move_chars(port, caret, *other_end)),
        _ => None,
    };
    if matches!(stroke, Stroke::Text(_) | Stroke::Line(_)) {
        let text_before = port.text();
        before(port);
        if !run(port, stroke, request.key(), origin, caret) {
            return HostTypeOutcome::Rejected;
        }
        let text_after = port.text();
        let (line, col) = port.caret();
        return HostTypeOutcome::Typed(edit_of(
            stroke,
            (&text_before, byte_of(&text_before, caret.0, caret.1)),
            (&text_after, byte_of(&text_after, line, col)),
        ));
    }
    let count_before = port.line_count();
    let low = origin.map_or(caret.0, |o| o.0.min(caret.0));
    let high = origin.map_or(caret.0, |o| o.0.max(caret.0));
    let mut span = ((low - 1).max(0), (high + 1).min(count_before - 1));
    let mut text_before = span_text(port, span.0, span.1);
    // Nothing to delete: a complex operation around no change would join
    // Godot's next undo to the step before (`end_complex_operation`).
    if stroke != Stroke::Backspace || origin.is_some() || caret != (0, 0) {
        before(port);
    }
    if !run(port, stroke, request.key(), origin, caret) {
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
    let edit = edit_of(
        stroke,
        (
            &text_before,
            byte_of(&text_before, caret.0 - span.0, caret.1),
        ),
        (&text_after, byte_of(&text_after, line - span.0, col)),
    );
    HostTypeOutcome::Typed(shifted(&edit, line_start(span.0)))
}

/// Type `stroke`, over the selection from `origin` if any, and accept the
/// key being handled. Whether Godot took it.
fn run<P: TypingPort + ?Sized>(
    port: &mut P,
    stroke: Stroke,
    key: KeyEvent,
    origin: Option<(i32, i32)>,
    caret: (i32, i32),
) -> bool {
    if let Some(origin) = origin {
        port.select(origin, caret);
    }
    let mut handled = true;
    match stroke {
        Stroke::Char(c) => handled = port.push_char(c),
        Stroke::Backspace => port.backspace(),
        Stroke::Indent => port.indent(),
        Stroke::Unindent => port.unindent(),
        Stroke::Text(action) => handled = port.push_text_key(action, key),
        Stroke::Line(op) => port.line_op(op),
    }
    port.accept();
    handled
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

/// The edit `stroke` made, from the text and caret before to those after. A
/// key types and deletes at the caret, which places the edit among equal
/// characters; a line command and Shift+Tab change text away from it.
fn edit_of(stroke: Stroke, before: (&str, usize), after: (&str, usize)) -> ExternalEdit {
    let ((old, from), (new, to)) = (before, after);
    if matches!(stroke, Stroke::Line(_) | Stroke::Unindent) {
        return edit_between(old, new, to);
    }
    let (start, old_end, new_end) = if old == new {
        (from, from, from)
    } else {
        typed_span(old, new, to)
    };
    ExternalEdit::new(
        Range::new(Offset::new(start), Offset::new(old_end)),
        &new[start..new_end],
        Offset::new(to),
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

/// The attached CodeEdit as a [`TypingPort`], with the keys of the script
/// editor's line operations.
pub(crate) struct CodeEditTyping<'a>(
    pub(crate) &'a mut Gd<CodeEdit>,
    pub(crate) &'a [(KeyEvent, LineOp)],
);

impl CodeEditTyping<'_> {
    fn push(&mut self, event: &Gd<InputEventKey>) -> bool {
        let Some(mut viewport) = self.0.get_viewport() else {
            return false;
        };
        viewport.push_input_ex(event).in_local_coords(true).done();
        viewport.is_input_handled()
    }
}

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
        let mut event = InputEventKey::new_gd();
        event.set_keycode(GodotKey::NONE);
        event.set_unicode(u32::from(c));
        event.set_pressed(true);
        event.set_device(DEVICE_ID_INTERNAL);
        self.push(&event)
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

    fn text(&self) -> String {
        super::code_edit_ext::read_text(self.0).to_string()
    }

    fn bound(&self, key: KeyEvent) -> Option<Stroke> {
        // The line operations run at the `_input` stage, before the
        // CodeEdit's own actions.
        self.1
            .iter()
            .find(|(bound, _)| same_key(*bound, key))
            .map(|(_, op)| Stroke::Line(*op))
            .or_else(|| {
                TextKey::ALL
                    .into_iter()
                    .find(|action| action.event(key).is_some())
                    .map(Stroke::Text)
            })
    }

    fn push_text_key(&mut self, action: TextKey, key: KeyEvent) -> bool {
        let Some(event) = action.event(key) else {
            return false;
        };
        // `InputMap::_find_event` compares devices, so the action takes the
        // internal one for this push only. An action bound for all devices
        // takes it as it is.
        let matches = event.is_action_ex(action.action()).exact_match(true).done();
        let mut map = InputMap::singleton();
        if !matches {
            map.action_add_event(action.action(), &event);
        }
        let handled = self.push(&event);
        if !matches {
            map.action_erase_event(action.action(), &event);
        }
        handled
    }

    fn line_op(&mut self, op: LineOp) {
        match op {
            LineOp::MoveUp => self.0.move_lines_up(),
            LineOp::MoveDown => self.0.move_lines_down(),
            LineOp::Delete => self.0.delete_lines(),
            LineOp::DuplicateSelection => self.0.duplicate_selection(),
            LineOp::DuplicateLines => self.0.duplicate_lines(),
        }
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
    use crate::bridge::port::TextEditorPort;
    use crate::testing::GodotTypes;
    use crate::testing::MockTextEdit;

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
        fn text(&self) -> String {
            self.lines.join("\n")
        }
        fn bound(&self, _: KeyEvent) -> Option<Stroke> {
            None
        }
        fn push_text_key(&mut self, _: TextKey, _: KeyEvent) -> bool {
            unreachable!("nothing is bound")
        }
        fn line_op(&mut self, _: LineOp) {
            unreachable!("nothing is bound")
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

    fn named(notation: &str) -> KeyEvent {
        let keys = vim_core::execution::parse_keys_from_string(notation);
        assert_eq!(keys.len(), 1, "{notation}");
        keys[0]
    }

    fn godot(text: &str) -> MockTextEdit {
        MockTextEdit::new(text).with_godot_types(GodotTypes::gdscript(false, 4))
    }

    fn type_bound(ed: &mut MockTextEdit, request: &HostTypeRequest) -> HostTypeOutcome {
        type_key(ed, true, request, |_| {}, &|_| {
            unreachable!("the whole text is compared")
        })
    }

    /// The keys Insert mode does not act on, on `ab cd` between two lines.
    #[test]
    fn a_bound_key_is_typed_as_godot_does() {
        for (key, at, text, caret) in [
            ("<C-BS>", (1, 5), "one\nab \ntwo", (1, 3)),
            ("<C-BS>", (1, 0), "oneab cd\ntwo", (0, 3)),
            ("<C-Del>", (1, 0), "one\n cd\ntwo", (1, 0)),
            ("<C-Del>", (1, 5), "one\nab cdtwo", (1, 5)),
            ("<C-CR>", (1, 1), "one\nab cd\n\ntwo", (2, 0)),
            ("<C-S-CR>", (1, 1), "one\n\nab cd\ntwo", (1, 0)),
            ("<A-Up>", (1, 1), "ab cd\none\ntwo", (0, 1)),
            ("<A-Up>", (0, 1), "one\nab cd\ntwo", (0, 1)),
            ("<A-Down>", (1, 1), "one\ntwo\nab cd", (2, 1)),
            ("<A-Down>", (2, 1), "one\nab cd\ntwo", (2, 1)),
            ("<C-S-k>", (1, 1), "one\ntwo", (1, 1)),
            ("<C-S-k>", (2, 1), "one\nab cd", (1, 5)),
            ("<C-S-d>", (1, 1), "one\nab cd\nab cd\ntwo", (2, 1)),
            ("<C-A-Down>", (1, 1), "one\nab cd\nab cd\ntwo", (2, 1)),
        ] {
            let mut ed = godot("one\nab cd\ntwo");
            TextEditorPort::set_caret_line(&mut ed, at.0);
            TextEditorPort::set_caret_column(&mut ed, at.1);
            let outcome = type_bound(&mut ed, &HostTypeRequest::Key(named(key)));
            assert!(
                matches!(outcome, HostTypeOutcome::Typed(_)),
                "{key}: {outcome:?}"
            );
            assert_eq!(ed.get_text(), text, "{key} at {at:?}");
            assert_eq!(TypingPort::caret(&ed), caret, "{key} at {at:?}");
        }
    }

    /// Whatever lines the key changes, the reported edit makes the text
    /// Godot made, and its caret is Godot's.
    #[test]
    fn a_bound_keys_edit_is_the_one_godot_made() {
        let texts = [
            "",
            "a",
            "a\na\na\na",
            "ab\n\tab\n\n\tab:\nab ab\n",
            "x = [1]\nx = [1]\n\nif x:\n\tx\n\tx",
        ];
        let keys = [
            "<C-BS>",
            "<C-Del>",
            "<C-CR>",
            "<C-S-CR>",
            "<A-Up>",
            "<A-Down>",
            "<C-S-k>",
            "<C-S-d>",
            "<C-A-Down>",
        ];
        let mut runs = 0;
        for text in texts {
            let len = text.len();
            for (at, n, key) in (0..=len)
                .flat_map(|at| (0..=len).map(move |n| (at, n)))
                .flat_map(|(at, n)| keys.map(|key| (at, n, key)))
            {
                let before = &text[..at];
                let line = before.matches('\n').count() as i32;
                let col = (at - before.rfind('\n').map_or(0, |i| i + 1)) as i32;
                let n = n as u32;
                for request in [
                    HostTypeRequest::Selected {
                        other_end: SelectionEnd::Before(n),
                        key: named(key),
                    },
                    HostTypeRequest::Selected {
                        other_end: SelectionEnd::After(n),
                        key: named(key),
                    },
                ] {
                    let mut ed = godot(text);
                    TextEditorPort::set_caret_line(&mut ed, line);
                    TextEditorPort::set_caret_column(&mut ed, col);
                    let HostTypeOutcome::Typed(edit) = type_bound(&mut ed, &request) else {
                        panic!("{request:?}");
                    };
                    let mut made = text.to_owned();
                    let range = edit.deleted().start().get()..edit.deleted().end().get();
                    made.replace_range(range, edit.inserted().as_str());
                    let after = ed.get_text();
                    assert_eq!(made, after, "{request:?} at {at} of {text:?}");
                    let (line, col) = TypingPort::caret(&ed);
                    assert_eq!(edit.caret_after().get(), byte_of(&after, line, col));
                    runs += 1;
                }
            }
        }
        assert!(runs > 10_000, "{runs}");
    }

    /// A key that is not typing is never typed again: the replay stops and
    /// Godot is not touched.
    #[test]
    fn a_key_that_is_not_typing_is_unsupported() {
        for (kind, keys) in [
            (
                "clipboard",
                &["<C-x>", "<C-c>", "<C-v>", "<S-Insert>", "<S-Del>"][..],
            ),
            ("undo", &["<C-z>"]),
            ("redo", &["<C-S-z>", "<C-y>"]),
            (
                "a dialog",
                &["<C-f>", "<C-r>", "<C-l>", "<C-S-f>", "<C-S-o>"],
            ),
            ("another script", &["<C-w>", "<A-Left>", "<C-S-Tab>"]),
            ("save and run", &["<C-s>", "<F5>", "<F6>"]),
            ("a caret key", &["<C-S-Up>", "<Insert>", "<C-S-Left>"]),
        ] {
            for key in keys {
                for request in [
                    HostTypeRequest::Key(named(key)),
                    HostTypeRequest::Selected {
                        other_end: SelectionEnd::Before(1),
                        key: named(key),
                    },
                ] {
                    let mut ed = godot("foo bar");
                    TextEditorPort::set_caret_column(&mut ed, 3);
                    let outcome = type_key(
                        &mut ed,
                        true,
                        &request,
                        |_| panic!("{kind}: an undo step opened"),
                        &|_| 0,
                    );
                    assert_eq!(outcome, HostTypeOutcome::Unsupported, "{kind}: {key}");
                    assert_eq!(ed.get_text(), "foo bar");
                    assert!(!ed.has_selection(), "{kind}: {key}");
                }
            }
        }
    }

    #[test]
    fn a_bound_key_nothing_handled_is_rejected() {
        let mut ed = godot("foo bar");
        ed.pushes_handled = Some(0);
        let outcome = type_bound(&mut ed, &HostTypeRequest::Key(named("<C-Del>")));
        assert_eq!(outcome, HostTypeOutcome::Rejected);
        assert_eq!(ed.get_text(), "foo bar");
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

    /// A character typed next to an equal one, and one typed over a closer:
    /// the edit is at the caret.
    #[test]
    fn a_key_among_equal_characters_is_typed_at_the_caret() {
        for (text, col, c, edit) in [
            ("a = 1", 0, 'a', (0, 0, "a", 1)),
            ("aaa", 1, 'a', (1, 1, "a", 2)),
            ("  x", 0, ' ', (0, 0, " ", 1)),
            ("éé", 1, 'é', (2, 2, "é", 4)),
            ("((", 0, '(', (0, 0, "()", 1)),
        ] {
            let mut ed = FakeEditor::new(text, (0, col));
            let (start, end, inserted, caret) = edit;
            assert_eq!(
                typed(type_in(&mut ed, true, &key(c), |_| {})),
                (start, end, inserted.into(), caret),
                "{c:?} in {text:?}"
            );
        }
        let step = |old, from, to| {
            let edit = edit_of(Stroke::Char(')'), (old, from), (old, to));
            typed(HostTypeOutcome::Typed(edit))
        };
        assert_eq!(step("f(x) # )", 3, 4), (3, 3, String::new(), 4));
    }

    #[test]
    fn backspace_among_equal_characters_deletes_before_the_caret() {
        let mut ed = FakeEditor::new("aaa", (0, 2));
        let request = HostTypeRequest::Key(KeyEvent::new(Key::Backspace, Modifiers::NONE));
        assert_eq!(
            typed(type_in(&mut ed, true, &request, |_| {})),
            (1, 2, String::new(), 1)
        );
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
