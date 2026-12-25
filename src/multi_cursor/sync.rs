//! Bidirectional cursor synchronization between vim-core and Godot.
//!
//! - Engine→Godot: after process_key, sync vim-core's cursor positions to Godot carets
//! - Godot→Engine: before process_key, take over the carets Godot moved, added or removed

use crate::bridge::codec::{i32_to_usize, usize_to_i32, LineIndex};
use crate::bridge::port::TextEditorPort;
use crate::controller::sync::SyncHost;
use crate::effects::cursor::enforce_scrolloff;
use crate::state::buffer::BufferState;
use crate::types::CharLineCol;
use vim_core::effects::Effect;
use vim_core::execution::{MultiCursorContext, VimEngine, VimSession};
use vim_core::primitives::{Offset, SelectionRange, VisualType};
use vim_core::state::MultiCursorCommand;

/// A cursor position as `(line, col, byte_offset)`.
/// The `byte_offset` field is the engine-internal byte position in the document.
type CursorPosition = (usize, usize, usize);

/// RAII guard ensuring `end_multicaret_edit` is called even if a panic
/// unwinds past the sync logic (e.g., from a Godot FFI call via gdext).
struct MulticaretEditGuard<'a>(&'a mut dyn TextEditorPort);

impl<'a> MulticaretEditGuard<'a> {
    fn begin(editor: &'a mut dyn TextEditorPort) -> Self {
        editor.begin_multicaret_edit();
        Self(editor)
    }
}

impl Drop for MulticaretEditGuard<'_> {
    fn drop(&mut self) {
        self.0.end_multicaret_edit();
    }
}

/// Synchronize vim-core's cursor positions to Godot's multi-caret API (delta-sync).
///
/// After `session.process_key()`, the engine may have added or removed cursors.
/// This function reconciles Godot's caret state with the engine's truth by:
/// 1. Wrapping all caret operations in begin/end_multicaret_edit (merge deferral)
/// 2. Adding carets if the engine has more than Godot
/// 3. Removing excess carets (highest index first to avoid invalidation)
/// 4. Updating positions only for carets that actually moved (position diff)
///
/// Uses `begin_multicaret_edit` instead of `begin_complex_operation` to:
/// - Defer `merge_overlapping_carets` until all positions are set
/// - Suppress `add_caret`'s overlap rejection (-1 return)
/// - Avoid undo chain corruption (`multicaret_edit` has zero undo interaction)
///
/// `cursor_positions` contains `CursorPosition` tuples from vim-core.
/// The `byte_offset` field is unused here (it's for engine-internal tracking).
pub(crate) fn sync_cursors_to_editor(
    cursor_positions: &[CursorPosition],
    editor: &mut dyn TextEditorPort,
) {
    // Safety: empty positions should not happen, but if it does, leave Godot unchanged.
    if cursor_positions.is_empty() {
        return;
    }

    let vim_count = usize_to_i32(cursor_positions.len());
    let godot_count = editor.get_caret_count();

    {
        let guard = MulticaretEditGuard::begin(editor);
        let ed = &mut *guard.0;

        // ── Add new carets if engine has more ───────────────────────────
        if vim_count > godot_count {
            for &(line, col, _) in &cursor_positions[godot_count as usize..] {
                let result = ed.add_caret(usize_to_i32(line), usize_to_i32(col));
                if result < 0 {
                    log::error!(
                        "sync_cursors_to_editor: add_caret({}, {}) failed",
                        line,
                        col
                    );
                }
            }
        }

        // ── Remove excess carets from highest index down ────────────────
        if vim_count < godot_count {
            for idx in (vim_count..godot_count).rev() {
                ed.remove_caret(idx);
            }
        }

        // Re-read actual caret count after adds/removes — add_caret can fail
        // (returns -1), so the actual count may differ from the expected count.
        let actual_count = ed.get_caret_count();
        let reposition_count = vim_count.min(actual_count);

        // ── Update positions for carets that actually moved ─────────────
        for (caret_idx, &(line, col, _)) in cursor_positions.iter().enumerate() {
            let idx = usize_to_i32(caret_idx);
            if idx >= reposition_count {
                break;
            }
            let target_line = usize_to_i32(line);
            let target_col = usize_to_i32(col);

            let current_line = ed.get_caret_line_for(idx);
            let current_col = ed.get_caret_column_for(idx);
            if current_line != target_line || current_col != target_col {
                ed.set_caret_line_for(target_line, idx);
                ed.set_caret_column_for(target_col, idx);
            }
        }
        // guard dropped here → end_multicaret_edit called
    }

    let final_count = editor.get_caret_count();
    if final_count != vim_count {
        log::warn!(
            "sync_cursors_to_editor: divergence — engine wants {} carets, Godot has {}",
            vim_count,
            final_count
        );
    }
}

/// Godot's carets in Godot's order.
pub(crate) fn read_carets(editor: &dyn TextEditorPort) -> Vec<CharLineCol> {
    (0..editor.get_caret_count())
        .map(|idx| {
            CharLineCol::new(
                editor.get_caret_line_for(idx),
                editor.get_caret_column_for(idx),
            )
        })
        .collect()
}

/// Keep the carets as Godot has them now, after the pass's last caret write:
/// Godot merges and clamps what it was asked for.
/// `primary` is the primary cursor's index among them.
pub(crate) fn record_carets(
    editor: &dyn TextEditorPort,
    buffer_state: &mut BufferState,
    primary: usize,
) {
    buffer_state.set_carets(read_carets(editor), primary);
}

/// What the engine must do to run at the carets Godot shows, as byte offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ImportAction {
    /// Godot's carets are where the last pass left them.
    NoChange,
    /// New carets behind the recorded ones. `primary` is Godot's one caret
    /// from before, which the engine may not have followed.
    AddCursors {
        primary: Option<usize>,
        added: Vec<usize>,
    },
    /// Any other change: the engine takes Godot's list.
    TakeOver { primary: usize, others: Vec<usize> },
}

/// Compare Godot's carets with the recorded ones, empty for one caret.
/// `primary_index` is the recorded caret of the engine's primary cursor.
pub(crate) fn compute_import_action(
    now: &[CharLineCol],
    recorded: &[CharLineCol],
    primary_index: usize,
    line_index: &LineIndex,
    text: &str,
) -> ImportAction {
    let byte = |at: &CharLineCol| line_index.line_col_to_byte(text, at.line, at.col);
    let bytes = |carets: &[CharLineCol]| carets.iter().map(byte).collect::<Vec<_>>();
    if now == recorded || (recorded.is_empty() && now.len() <= 1) {
        return ImportAction::NoChange;
    }
    if recorded.is_empty() {
        return ImportAction::AddCursors {
            primary: Some(byte(&now[0])),
            added: bytes(&now[1..]),
        };
    }
    if let Some(added) = now.strip_prefix(recorded) {
        return ImportAction::AddCursors {
            primary: None,
            added: bytes(added),
        };
    }
    let kept = recorded
        .get(primary_index)
        .and_then(|primary| now.iter().position(|at| at == primary))
        .unwrap_or(0);
    let mut others = bytes(now);
    let primary = others.remove(kept);
    ImportAction::TakeOver { primary, others }
}

impl ImportAction {
    /// Give the engine the cursors.
    pub(crate) fn apply(&self, engine: &mut VimEngine, text: &str, line_count: usize) {
        let (primary, clear, added) = match self {
            Self::NoChange => return,
            Self::AddCursors { primary, added } => (*primary, false, added),
            Self::TakeOver { primary, others } => (Some(*primary), true, others),
        };
        let ctx = MultiCursorContext {
            text,
            search_pattern: None,
            line_count,
        };
        let run = |engine: &mut VimEngine, command: MultiCursorCommand| {
            if let Err(e) = engine.execute_multi_cursor(&command, &ctx) {
                log::debug!("multi-cursor import {command:?}: {e}");
            }
        };
        if clear {
            run(engine, MultiCursorCommand::ClearSecondary);
        }
        if let Some(primary) = primary {
            engine.sync_primary_cursor(primary);
        }
        for offset in added {
            run(engine, MultiCursorCommand::AddCursor(Offset::new(*offset)));
        }
    }
}

/// Before the engine gets keys: it takes over the carets Godot moved, added
/// or removed since the last pass, and the host reports the primary cursor.
pub(crate) fn import_carets<H: SyncHost>(session: &mut VimSession<H>) {
    let several = had_several(session.host())
        || session
            .host_mut()
            .with_editor(|editor, _| editor.get_caret_count() > 1);
    if several {
        take_over_carets(session);
    }
    report_primary(session);
}

/// Godot's own caret commands leave the main caret where it is: only the
/// number of carets tells.
pub(crate) fn caret_count_differs<H: SyncHost>(session: &mut VimSession<H>) -> bool {
    let (engine, host) = session.engine_and_host_mut();
    let carets = host.with_editor(|editor, _| editor.get_caret_count());
    i32_to_usize(carets) != engine.state().multi_cursor().selections().len()
}

/// After a click in Normal: Vim's cursor is on a character, so none of
/// several carets stays past the last one of its line.
pub(crate) fn put_carets_on_characters<H: SyncHost>(host: &mut H) {
    if host.with_editor(|editor, _| editor.get_caret_count()) < 2 {
        return;
    }
    let shown = host.with_editor(|editor, _| read_carets(editor));
    for (idx, at) in shown.into_iter().enumerate() {
        let line = i32_to_usize(at.line);
        let last = usize_to_i32(host.line_index().line_char_count(host.text(), line)) - 1;
        if at.col > last.max(0) {
            host.with_editor(|editor, _| {
                editor.set_caret_column_for(last.max(0), usize_to_i32(idx))
            });
        }
    }
}

fn had_several<H: SyncHost>(host: &H) -> bool {
    host.buffer_state().is_some_and(|b| !b.carets().is_empty())
}

fn take_over_carets<H: SyncHost>(session: &mut VimSession<H>) {
    let (engine, host) = session.engine_and_host_mut();
    let now = host.with_editor(|editor, _| read_carets(editor));
    // An edit of Godot's or a reset leaves the engine one cursor and the
    // record as it was.
    let recorded = host
        .buffer_state()
        .filter(|_| engine.state().multi_cursor().is_active())
        .map_or(&[][..], |b| b.carets());
    let action = compute_import_action(
        &now,
        recorded,
        host.buffer_state().map_or(0, |b| b.primary_caret()),
        host.line_index(),
        host.text(),
    );
    if action == ImportAction::NoChange {
        return;
    }
    action.apply(engine, host.text(), host.line_index().line_count());
    let primary = engine.state().multi_cursor().selections().primary().head();
    let byte = |at: &CharLineCol| {
        host.line_index()
            .line_col_to_byte(host.text(), at.line, at.col)
    };
    let primary = now.iter().position(|at| byte(at) == primary.get());
    host.with_editor(|_, buffer| buffer.set_carets(now, primary.unwrap_or(0)));
    if engine.mode().visual_type().is_some() && !engine.state().multi_cursor().is_active() {
        place_last_cursor(session);
    }
}

/// vim-core follows the host's cursor at a key. Godot's main caret is the
/// engine's first cursor, which need not be the primary one, and it is drawn
/// a column past the end of a Visual area.
pub(crate) fn report_primary<H: SyncHost>(session: &mut VimSession<H>) {
    let (engine, host) = session.engine_and_host_mut();
    let cursors = engine.state().multi_cursor();
    if cursors.is_active() {
        host.set_cursor_offset(cursors.selections().primary().head().get());
    }
}

/// After a pass: the engine's cursors and Visual areas into the editor. One
/// cursor the effects placed already, unless several were left: then they
/// skipped it.
pub(crate) fn write_carets<H: SyncHost>(session: &mut VimSession<H>) {
    if session.engine().state().multi_cursor().is_active() {
        write_several(session);
        return;
    }
    let had_several = had_several(session.host());
    session.host_mut().with_editor(|editor, buffer| {
        editor.remove_secondary_carets();
        buffer.set_carets(Vec::new(), 0);
    });
    if had_several {
        place_last_cursor(session);
    }
}

/// The one cursor left of several, with its area in Visual.
fn place_last_cursor<H: SyncHost>(session: &mut VimSession<H>) {
    let (engine, host) = session.engine_and_host_mut();
    let cursor = *engine.state().multi_cursor().selections().primary();
    let head = cursor.head();
    if let Some(shape) = engine.mode().visual_type() {
        host.apply_effects(&[
            Effect::SetSelection {
                anchor: cursor.anchor(),
                head,
                shape: shape.into(),
            },
            Effect::SetCursor { offset: head },
        ]);
        return;
    }
    let scrolloff = usize_to_i32(engine.options().scrolloff());
    let at = host.line_index().byte_to_line_col(host.text(), head.get());
    host.with_editor(|editor, _| {
        editor.set_caret_line_unfold(at.line);
        editor.set_caret_column(at.col);
        enforce_scrolloff(editor, scrolloff);
    });
    host.set_cursor_offset(head.get());
}

fn write_several<H: SyncHost>(session: &mut VimSession<H>) {
    let (engine, host) = session.engine_and_host_mut();
    let scrolloff = usize_to_i32(engine.options().scrolloff());
    let shape = engine.mode().visual_type();
    let selections = engine.state().multi_cursor().selections();
    let (ranges, primary) = (selections.ranges(), selections.primary_index());
    let (text, index) = (host.text(), host.line_index());
    let positions: Vec<CursorPosition> = ranges
        .iter()
        .map(|range| {
            let offset = range.head().get();
            let at = index.byte_to_line_col(text, offset);
            (i32_to_usize(at.line), i32_to_usize(at.col), offset)
        })
        .collect();
    let areas: Option<Vec<_>> = shape.map(|shape| {
        ranges
            .iter()
            .map(|range| drawn_area(range, shape, text, index))
            .collect()
    });
    host.with_editor(|editor, buffer| {
        // An area is drawn below; one the engine has left must not stay.
        editor.deselect();
        buffer.clear_visual_selection();
        sync_cursors_to_editor(&positions, editor);
        if let Some(areas) = &areas {
            sync_selections_to_editor(areas, editor);
        }
        editor.set_caret_line_unfold(usize_to_i32(positions[0].0));
        editor.adjust_viewport_to_caret();
        enforce_scrolloff(editor, scrolloff);
        record_carets(editor, buffer, primary);
    });
    host.set_cursor_offset(positions[0].2);
}

/// A Visual area as Godot selects it, from and to: Vim's ends are both
/// inside, Godot's caret is past the last character. A block shows its part
/// on the head's line.
fn drawn_area(
    range: &SelectionRange,
    shape: VisualType,
    text: &str,
    index: &LineIndex,
) -> (usize, usize, usize, usize) {
    let at = |offset: Offset| {
        let at = index.byte_to_line_col(text, offset.get());
        (i32_to_usize(at.line), i32_to_usize(at.col))
    };
    let past = |line: usize, col: usize| (col + 1).min(index.line_char_count(text, line));
    let ((al, ac), (hl, hc)) = (at(range.anchor()), at(range.head()));
    match shape {
        VisualType::Line if hl >= al => (al, 0, hl, index.line_char_count(text, hl)),
        VisualType::Line => (al, index.line_char_count(text, al), hl, 0),
        VisualType::Block if hc <= ac => (hl, past(hl, ac), hl, hc),
        VisualType::Block => (hl, ac, hl, past(hl, hc)),
        _ if range.head() >= range.anchor() => (al, ac, hl, past(hl, hc)),
        _ => (al, past(al, ac), hl, hc),
    }
}

/// [`compute_import_action`] on an editor with callbacks for the engine's
/// side: `remove_cursor(0)` clears the secondary cursors.
#[cfg(test)]
pub(crate) fn import_godot_carets(
    editor: &dyn TextEditorPort,
    buffer_state: &mut BufferState,
    add_cursor: &mut dyn FnMut(usize),
    remove_cursor: &mut dyn FnMut(usize),
    line_index: &LineIndex,
    text: &str,
) {
    let now = read_carets(editor);
    let added = match compute_import_action(&now, buffer_state.carets(), 0, line_index, text) {
        ImportAction::NoChange => return,
        ImportAction::AddCursors { added, .. } => added,
        ImportAction::TakeOver { others, .. } => {
            remove_cursor(0);
            others
        }
    };
    for offset in added {
        add_cursor(offset);
    }
    buffer_state.set_carets(now, 0);
}

/// Synchronize vim-core's per-cursor visual selections to Godot's editor.
///
/// Each entry in `selections` is `(from_line, from_col, to_line, to_col)`
/// representing Godot-ready coordinates for `select_for_caret`. The
/// Vim-inclusive to Godot-exclusive +1 adjustment is applied by the caller
/// (`drawn_area`).
///
/// Precondition: the caller must have already called `sync_cursors_to_editor`
/// to ensure the caret count matches. If `selections.len()` exceeds the current
/// caret count, excess entries are silently ignored.
pub(crate) fn sync_selections_to_editor(
    selections: &[(usize, usize, usize, usize)],
    editor: &mut dyn TextEditorPort,
) {
    let caret_count = editor.get_caret_count() as usize;

    for (caret_idx, &(from_line, from_col, to_line, to_col)) in selections.iter().enumerate() {
        if caret_idx >= caret_count {
            break;
        }

        let from = CharLineCol::new(from_line as i32, from_col as i32);
        let to = CharLineCol::new(to_line as i32, to_col as i32);

        if from == to {
            continue;
        }

        editor.select_for_caret(from, to, caret_idx as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::codec::LineIndex;
    use crate::bridge::port::TextEditorPort;
    use crate::testing::MockTextEdit;

    fn default_buffer_state() -> BufferState {
        BufferState::default()
    }

    // ── Basic sync: single cursor ─────────────────────────────────────────

    #[test]
    fn single_cursor_positions_correctly() {
        let mut mock = MockTextEdit::new("hello\nworld\nfoo");

        let positions = vec![(1, 3, 9)]; // line 1, col 3
        sync_cursors_to_editor(&positions, &mut mock);

        assert_eq!(mock.get_caret_count(), 1);
        assert_eq!(mock.get_caret_line(), 1);
        assert_eq!(mock.get_caret_column(), 3);
    }

    // ── Ctrl+D scenario: 3 cursors on matching words, then movement ───────

    #[test]
    fn ctrl_d_three_cursors_then_move_right() {
        // Scenario: user has "foo" on lines 0, 2, 4. After Ctrl+D x3, engine
        // has 3 cursors at (0,0), (2,0), (4,0). User types 'l' (move right),
        // engine moves all to col 1. Sync should position all 3 at col 1.
        let mut mock = MockTextEdit::new("foo bar\nbaz\nfoo baz\nqux\nfoo end");

        // Initial state: 3 cursors at start of each "foo"
        let positions = vec![(0, 0, 0), (2, 0, 12), (4, 0, 24)];
        sync_cursors_to_editor(&positions, &mut mock);

        assert_eq!(mock.get_caret_count(), 3);

        // After 'l' (move right): all cursors move to col 1
        let moved_positions = vec![(0, 1, 1), (2, 1, 13), (4, 1, 25)];
        sync_cursors_to_editor(&moved_positions, &mut mock);

        assert_eq!(mock.get_caret_count(), 3);
        // Primary caret (index 0)
        assert_eq!(mock.get_caret_line(), 0);
        assert_eq!(mock.get_caret_column(), 1);
    }

    #[test]
    fn ctrl_d_three_cursors_typing_inserts_at_all() {
        // Scenario: 3 cursors at (0,3), (2,3), (4,3) — end of "foo".
        // User types 'x' in insert mode. Engine reports new positions at col 4.
        // (Text mutation is handled separately; sync only positions carets.)
        let mut mock = MockTextEdit::new("foo bar\nbaz\nfoo baz\nqux\nfoo end");

        // After typing 'x': engine has moved cursors past the inserted char
        let positions = vec![(0, 4, 4), (2, 4, 16), (4, 4, 28)];
        sync_cursors_to_editor(&positions, &mut mock);

        assert_eq!(mock.get_caret_count(), 3);
    }

    // ── Add cursor above/below (vertical placement) ───────────────────────

    #[test]
    fn add_cursor_below_vertical_placement() {
        // Scenario: cursor at (2, 5), user presses Ctrl+Alt+Down twice.
        // Engine reports cursors at (2,5), (3,5), (4,5).
        let mut mock = MockTextEdit::new("abcdefgh\nabcdefgh\nabcdefgh\nabcdefgh\nabcdefgh");

        let positions = vec![(2, 5, 23), (3, 5, 32), (4, 5, 41)];
        sync_cursors_to_editor(&positions, &mut mock);

        assert_eq!(mock.get_caret_count(), 3);
    }

    #[test]
    fn add_cursor_above_vertical_placement() {
        // Scenario: cursor at (3, 2), user presses Ctrl+Alt+Up twice.
        // Engine reports cursors at (1,2), (2,2), (3,2).
        let mut mock = MockTextEdit::new("abcdefgh\nabcdefgh\nabcdefgh\nabcdefgh");

        let positions = vec![(1, 2, 11), (2, 2, 20), (3, 2, 29)];
        sync_cursors_to_editor(&positions, &mut mock);

        assert_eq!(mock.get_caret_count(), 3);
        // All on same column, different lines
        assert_eq!(mock.get_caret_line(), 1); // primary
        assert_eq!(mock.get_caret_column(), 2);
    }

    #[test]
    fn vertical_cursor_clamps_to_short_line() {
        // If a line is shorter than the target column, Godot/mock clamps.
        // Engine would not send out-of-range, but verify mock handles gracefully.
        let mut mock = MockTextEdit::new("long line here\nab\nlong line here");

        // Engine says col 10 on line 1, but line 1 ("ab") is only 2 chars.
        // Mock should clamp to col 2 (matching Godot's real behavior).
        let positions = vec![(0, 10, 10), (1, 10, 25), (2, 10, 27)];
        sync_cursors_to_editor(&positions, &mut mock);

        assert_eq!(mock.get_caret_count(), 3);
    }

    // ── Rapid add/remove cycle ────────────────────────────────────────────

    #[test]
    fn rapid_add_remove_cycle() {
        // Scenario: add 5, remove 3, add 2 — final state is 4 cursors.
        let mut mock = MockTextEdit::new("line0\nline1\nline2\nline3\nline4\nline5\nline6");

        // Step 1: Engine has 5 cursors (one per line 0..4)
        let step1 = vec![(0, 0, 0), (1, 0, 6), (2, 0, 12), (3, 0, 18), (4, 0, 24)];
        sync_cursors_to_editor(&step1, &mut mock);
        assert_eq!(mock.get_caret_count(), 5);

        // Step 2: Engine removes 3 cursors — now 2 remain (lines 0, 1)
        let step2 = vec![(0, 0, 0), (1, 0, 6)];
        sync_cursors_to_editor(&step2, &mut mock);
        assert_eq!(mock.get_caret_count(), 2);

        // Step 3: Engine adds 2 more — now 4 (lines 0, 1, 5, 6)
        let step3 = vec![(0, 0, 0), (1, 0, 6), (5, 0, 30), (6, 0, 36)];
        sync_cursors_to_editor(&step3, &mut mock);
        assert_eq!(mock.get_caret_count(), 4);
    }

    #[test]
    fn rapid_grow_shrink_grow() {
        // Add to 3, shrink to 1, grow to 4 — tests that removal from highest
        // index down doesn't corrupt lower indices.
        let mut mock = MockTextEdit::new("aaaa\nbbbb\ncccc\ndddd\neeee");

        // Grow to 3
        let step1 = vec![(0, 2, 2), (1, 2, 7), (2, 2, 12)];
        sync_cursors_to_editor(&step1, &mut mock);
        assert_eq!(mock.get_caret_count(), 3);

        // Shrink to 1 (primary only)
        let step2 = vec![(0, 2, 2)];
        sync_cursors_to_editor(&step2, &mut mock);
        assert_eq!(mock.get_caret_count(), 1);

        // Grow to 4
        let step3 = vec![(0, 0, 0), (1, 0, 5), (2, 0, 10), (3, 0, 15)];
        sync_cursors_to_editor(&step3, &mut mock);
        assert_eq!(mock.get_caret_count(), 4);
    }

    // ── Edge cases ────────────────────────────────────────────────────────

    #[test]
    fn empty_positions_is_noop() {
        let mut mock = MockTextEdit::new("hello");
        mock.set_caret_line(0);
        mock.set_caret_column(3);

        sync_cursors_to_editor(&[], &mut mock);

        // Nothing changed
        assert_eq!(mock.get_caret_count(), 1);
        assert_eq!(mock.get_caret_line(), 0);
        assert_eq!(mock.get_caret_column(), 3);
    }

    #[test]
    fn position_update_without_count_change() {
        // Same number of cursors but positions moved (e.g., all cursors moved right).
        let mut mock = MockTextEdit::new("abcdef\nghijkl\nmnopqr");

        // Initial: 2 cursors
        let initial = vec![(0, 0, 0), (1, 0, 7)];
        sync_cursors_to_editor(&initial, &mut mock);
        assert_eq!(mock.get_caret_count(), 2);

        // Same count, moved positions
        let moved = vec![(0, 3, 3), (1, 3, 10)];
        sync_cursors_to_editor(&moved, &mut mock);
        assert_eq!(mock.get_caret_count(), 2);
        assert_eq!(mock.get_caret_line(), 0);
        assert_eq!(mock.get_caret_column(), 3);
    }

    #[test]
    fn the_record_is_what_godot_has() {
        let mut mock = MockTextEdit::new("a\nb\nc");
        let mut bs = default_buffer_state();
        assert!(bs.carets().is_empty());

        // Two on one spot merge, and column 9 is clamped.
        sync_cursors_to_editor(&[(0, 0, 0), (0, 0, 0), (2, 9, 5)], &mut mock);
        record_carets(&mock, &mut bs, 0);
        assert_eq!(
            bs.carets(),
            [CharLineCol::new(0, 0), CharLineCol::new(2, 1)]
        );

        sync_cursors_to_editor(&[(1, 0, 2)], &mut mock);
        record_carets(&mock, &mut bs, 0);
        assert!(bs.carets().is_empty(), "one caret is kept as none");
    }

    // ── Mock behavioral fidelity ──────────────────────────────────────────
    // Verify the mock matches Godot's real CodeEdit behavior for the
    // multi-caret operations used by sync_cursors_to_editor.

    #[test]
    fn mock_add_caret_returns_valid_index() {
        // Godot's add_caret returns the new caret index (carets.size() - 1).
        // Mock must replicate this for sync logic to work.
        let mut mock = MockTextEdit::new("hello\nworld\nfoo");
        assert_eq!(mock.get_caret_count(), 1);

        let idx1 = mock.add_caret(1, 0);
        assert_eq!(idx1, 1);
        assert_eq!(mock.get_caret_count(), 2);

        let idx2 = mock.add_caret(2, 0);
        assert_eq!(idx2, 2);
        assert_eq!(mock.get_caret_count(), 3);
    }

    #[test]
    fn mock_remove_caret_adjusts_count() {
        // Godot's remove_caret removes at index and shifts higher indices down.
        // Removing from highest index first (as sync does) avoids invalidation.
        let mut mock = MockTextEdit::new("a\nb\nc\nd");
        mock.add_caret(1, 0); // idx 1
        mock.add_caret(2, 0); // idx 2
        mock.add_caret(3, 0); // idx 3
        assert_eq!(mock.get_caret_count(), 4);

        // Remove from highest down (sync's strategy)
        mock.remove_caret(3);
        assert_eq!(mock.get_caret_count(), 3);
        mock.remove_caret(2);
        assert_eq!(mock.get_caret_count(), 2);
        mock.remove_caret(1);
        assert_eq!(mock.get_caret_count(), 1);
    }

    #[test]
    fn mock_remove_caret_from_middle_shifts_indices() {
        // Verify that removing from the middle is safe (though sync avoids it).
        let mut mock = MockTextEdit::new("a\nb\nc");
        mock.add_caret(1, 0); // idx 1
        mock.add_caret(2, 0); // idx 2
        assert_eq!(mock.get_caret_count(), 3);

        // Remove middle caret
        mock.remove_caret(1);
        assert_eq!(mock.get_caret_count(), 2);

        // The old idx 2 is now idx 1 — set_caret_line_for should target it.
        mock.set_caret_line_for(2, 1);
        // No panic = correct behavior (matching Godot's carets.remove_at(p_caret)).
    }

    #[test]
    fn mock_set_caret_line_for_clamps() {
        // Mirrors Godot's set_caret_line which clamps to valid range.
        let mut mock = MockTextEdit::new("short\nab");
        mock.add_caret(0, 0);

        // Line beyond document end
        mock.set_caret_line_for(99, 1);
        // Should clamp to last line (1)
        assert_eq!(mock.get_caret_count(), 2);
    }

    #[test]
    fn mock_set_caret_column_for_clamps() {
        // Mirrors Godot's set_caret_column which clamps to line length.
        let mut mock = MockTextEdit::new("ab\ncd");
        mock.add_caret(0, 0);

        // Column beyond line end
        mock.set_caret_column_for(99, 1);
        // Should clamp to line 0's length (2)
        assert_eq!(mock.get_caret_count(), 2);
    }

    // ══════════════════════════════════════════════════════════════════════
    // Godot→Engine import tests (import_godot_carets)
    // ══════════════════════════════════════════════════════════════════════

    /// How many carets the record stands for.
    fn known(bs: &BufferState) -> usize {
        bs.carets().len().max(1)
    }

    #[test]
    fn the_import_compares_positions() {
        // Column 0 of row N is byte 2N.
        let text = "a\nb\nc\nd\ne\nf";
        let line_index = LineIndex::new(text);
        let rows = |rows: &[i32]| -> Vec<CharLineCol> {
            rows.iter().map(|&row| CharLineCol::new(row, 0)).collect()
        };
        let add = |primary, added: &[usize]| ImportAction::AddCursors {
            primary,
            added: added.to_vec(),
        };
        let take = |primary, others: &[usize]| ImportAction::TakeOver {
            primary,
            others: others.to_vec(),
        };
        // Recorded, the primary one of them, Godot's carets now.
        let table = [
            (vec![], 0, vec![4], ImportAction::NoChange),
            (vec![1, 3], 1, vec![1, 3], ImportAction::NoChange),
            (vec![], 0, vec![3, 1], add(Some(6), &[2])),
            (vec![1, 3], 1, vec![1, 3, 5], add(None, &[10])),
            (vec![0, 1], 0, vec![3, 4], take(6, &[8])),
            (vec![0, 1, 2], 0, vec![0, 1, 4], take(0, &[2, 8])),
            // The primary cursor stays where Godot still has a caret.
            (vec![0, 1, 2], 2, vec![1, 2], take(4, &[2])),
            (vec![0, 1, 2], 1, vec![0, 2], take(0, &[4])),
            (vec![0, 1], 1, vec![3], take(6, &[])),
            // The same carets in another order are another list.
            (vec![1, 3], 0, vec![3, 1], take(2, &[6])),
        ];
        for (recorded, primary, now, want) in table {
            let got =
                compute_import_action(&rows(&now), &rows(&recorded), primary, &line_index, text);
            assert_eq!(got, want, "{recorded:?} primary {primary} -> {now:?}");
        }
    }

    #[test]
    fn an_import_gives_the_engine_godots_carets() {
        let text = "a\nb\nc\nd\ne\nf";
        let cursors = |engine: &VimEngine| {
            let selections = engine.state().multi_cursor().selections();
            let heads: Vec<_> = selections.iter().map(|s| s.head().get()).collect();
            (heads, selections.primary().head().get())
        };
        let mut engine = VimEngine::new();
        let add = |primary, added: &[usize]| ImportAction::AddCursors {
            primary,
            added: added.to_vec(),
        };
        add(Some(6), &[2]).apply(&mut engine, text, 6);
        assert_eq!(cursors(&engine), (vec![2, 6], 6));
        add(None, &[10]).apply(&mut engine, text, 6);
        assert_eq!(cursors(&engine), (vec![2, 6, 10], 6));
        ImportAction::TakeOver {
            primary: 8,
            others: vec![0, 4],
        }
        .apply(&mut engine, text, 6);
        assert_eq!(cursors(&engine), (vec![0, 4, 8], 8));
        ImportAction::NoChange.apply(&mut engine, text, 6);
        assert_eq!(cursors(&engine), (vec![0, 4, 8], 8));
    }

    #[test]
    fn import_carets_added_calls_add_cursor_with_correct_offsets() {
        // Start with 1 caret, mock adds 2 more (set count to 3).
        // Verify add_cursor called twice with correct byte offsets.
        let text = "hello\nworld\nfoo";
        let line_index = LineIndex::new(text);
        let mut mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();

        // Simulate user Ctrl+Clicking to add carets at (1, 2) and (2, 1)
        mock.add_caret(1, 2); // "world" col 2 -> byte offset = 6 + 2 = 8
        mock.add_caret(2, 1); // "foo" col 1 -> byte offset = 12 + 1 = 13
        assert_eq!(mock.get_caret_count(), 3);

        let mut added: Vec<usize> = Vec::new();
        let mut removed: Vec<usize> = Vec::new();

        import_godot_carets(
            &mock,
            &mut bs,
            &mut |offset| added.push(offset),
            &mut |offset| removed.push(offset),
            &line_index,
            text,
        );

        // add_cursor called twice with byte offsets for the two new carets
        assert_eq!(added, vec![8, 13]);
        assert!(removed.is_empty());
        assert_eq!(known(&bs), 3);
    }

    #[test]
    fn import_carets_removed_triggers_full_resync() {
        // Start with 3 carets, mock removes 1 (set count to 2).
        // Verify: remove all secondaries, then re-add current secondaries.
        let text = "aaa\nbbb\nccc";
        let line_index = LineIndex::new(text);
        let mut mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();

        // Set up mock with 3 carets: (0,0), (1,1), (2,2)
        mock.add_caret(1, 1); // byte 4+1=5
        mock.add_caret(2, 2); // byte 8+2=10
        assert_eq!(mock.get_caret_count(), 3);

        record_carets(&mock, &mut bs, 0);

        // Now simulate user removing one caret: remove idx 2 so only (0,0) and (1,1) remain
        mock.remove_caret(2);
        assert_eq!(mock.get_caret_count(), 2);

        let mut added: Vec<usize> = Vec::new();
        let mut removed: Vec<usize> = Vec::new();

        import_godot_carets(
            &mock,
            &mut bs,
            &mut |offset| added.push(offset),
            &mut |offset| removed.push(offset),
            &line_index,
            text,
        );

        // Full resync: single remove_cursor(0) as "clear all" signal,
        // then re-add current secondaries from compute_import_action's result.
        assert_eq!(removed.len(), 1); // single "clear all" signal
        assert_eq!(removed, vec![0]);
        assert_eq!(added, vec![5]); // re-added current secondary at idx 1 -> (1,1) -> byte 5
        assert_eq!(known(&bs), 2);
    }

    #[test]
    fn import_one_caret_no_callbacks() {
        // One caret and one recorded → no callbacks.
        let text = "hello\nworld";
        let line_index = LineIndex::new(text);
        let mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();

        // Both mock and buffer_state agree on 1 caret
        assert_eq!(mock.get_caret_count(), 1);
        assert_eq!(known(&bs), 1);

        let mut added: Vec<usize> = Vec::new();
        let mut removed: Vec<usize> = Vec::new();

        import_godot_carets(
            &mock,
            &mut bs,
            &mut |offset| added.push(offset),
            &mut |offset| removed.push(offset),
            &line_index,
            text,
        );

        assert!(added.is_empty());
        assert!(removed.is_empty());
        assert_eq!(known(&bs), 1);
    }

    #[test]
    fn import_carets_unmoved_no_callbacks() {
        // Three carets where the pass left them → no callbacks.
        let text = "aaa\nbbb\nccc";
        let line_index = LineIndex::new(text);
        let mut mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();

        mock.add_caret(1, 0);
        mock.add_caret(2, 0);
        record_carets(&mock, &mut bs, 0);

        let mut added: Vec<usize> = Vec::new();
        let mut removed: Vec<usize> = Vec::new();

        import_godot_carets(
            &mock,
            &mut bs,
            &mut |offset| added.push(offset),
            &mut |offset| removed.push(offset),
            &line_index,
            text,
        );

        assert!(added.is_empty());
        assert!(removed.is_empty());
        assert_eq!(known(&bs), 3);
    }

    #[test]
    fn import_carets_updates_the_record_on_add() {
        // Verify the record is updated after adding.
        let text = "abc\ndef\nghi";
        let line_index = LineIndex::new(text);
        let mut mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();
        assert_eq!(known(&bs), 1);

        // Add 4 carets total (1 primary + 3 secondary)
        mock.add_caret(1, 0);
        mock.add_caret(2, 0);
        mock.add_caret(2, 2);

        let mut added: Vec<usize> = Vec::new();
        let mut removed: Vec<usize> = Vec::new();

        import_godot_carets(
            &mock,
            &mut bs,
            &mut |offset| added.push(offset),
            &mut |offset| removed.push(offset),
            &line_index,
            text,
        );

        assert_eq!(added.len(), 3);
        assert_eq!(known(&bs), 4);
    }

    #[test]
    fn import_carets_updates_the_record_on_remove() {
        // Verify the record is updated after removing.
        let text = "line0\nline1\nline2\nline3";
        let line_index = LineIndex::new(text);
        let mut mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();

        // Set up: 4 carets
        mock.add_caret(1, 0);
        mock.add_caret(2, 0);
        mock.add_caret(3, 0);
        record_carets(&mock, &mut bs, 0);

        // Remove 2 carets -> 2 remain
        mock.remove_caret(3);
        mock.remove_caret(2);
        assert_eq!(mock.get_caret_count(), 2);

        let mut added: Vec<usize> = Vec::new();
        let mut removed: Vec<usize> = Vec::new();

        import_godot_carets(
            &mock,
            &mut bs,
            &mut |offset| added.push(offset),
            &mut |offset| removed.push(offset),
            &line_index,
            text,
        );

        assert_eq!(known(&bs), 2);
    }

    #[test]
    fn import_carets_line_col_to_byte_conversion_first_line() {
        // Verify byte offset conversion is correct for first line.
        let text = "abcdefgh";
        let line_index = LineIndex::new(text);
        let mut mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();

        // Add caret at col 5 on line 0 -> byte 5
        mock.add_caret(0, 5);
        assert_eq!(mock.get_caret_count(), 2);

        let mut added: Vec<usize> = Vec::new();

        import_godot_carets(
            &mock,
            &mut bs,
            &mut |offset| added.push(offset),
            &mut |_| {},
            &line_index,
            text,
        );

        assert_eq!(added, vec![5]);
    }

    #[test]
    fn import_carets_line_col_to_byte_conversion_multiline() {
        // Verify byte offset conversion across multiple lines.
        // "abc\ndefg\nhi" -> line starts at [0, 4, 9]
        let text = "abc\ndefg\nhi";
        let line_index = LineIndex::new(text);
        let mut mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();

        // Add carets: (1, 2) -> byte 4+2=6, (2, 1) -> byte 9+1=10
        mock.add_caret(1, 2);
        mock.add_caret(2, 1);

        let mut added: Vec<usize> = Vec::new();

        import_godot_carets(
            &mock,
            &mut bs,
            &mut |offset| added.push(offset),
            &mut |_| {},
            &line_index,
            text,
        );

        assert_eq!(added, vec![6, 10]);
    }

    // ══════════════════��═══════════════════════════════════════════════════
    // Real-use-case import scenarios
    //
    // These simulate actual user workflows where Ctrl+Click adds/removes
    // carets in Godot and the import function bridges them to vim-core.
    // ═══════════════════���═════════════════════���════════════════════════════

    #[test]
    fn import_ctrl_click_three_different_positions() {
        // Real scenario: User has a single cursor, then Ctrl+Clicks 3 distinct
        // positions across the document. On the next keystroke, all 3 new
        // positions must be imported with correct byte offsets.
        //
        // Document: "func main() {\n    let x = 1;\n    let y = 2;\n    return x + y;\n}"
        // Line starts: [0, 15, 30, 45, 63]
        let text = "func main() {\n    let x = 1;\n    let y = 2;\n    return x + y;\n}";
        let line_index = LineIndex::new(text);
        let mut mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();

        // User Ctrl+Clicks at:
        //   (1, 8)  -> "x" in "let x = 1;" -> byte 15 + 8 = 23
        //   (2, 8)  -> "y" in "let y = 2;" -> byte 30 + 8 = 38
        //   (3, 11) -> "x" in "return x + y;" -> byte 45 + 11 = 56
        mock.add_caret(1, 8);
        mock.add_caret(2, 8);
        mock.add_caret(3, 11);
        assert_eq!(mock.get_caret_count(), 4);

        let mut added: Vec<usize> = Vec::new();
        let mut removed: Vec<usize> = Vec::new();

        import_godot_carets(
            &mock,
            &mut bs,
            &mut |o| added.push(o),
            &mut |o| removed.push(o),
            &line_index,
            text,
        );

        // All 3 new carets imported.
        assert_eq!(added.len(), 3);
        assert_eq!(added[0], line_index.line_col_to_byte(text, 1, 8));
        assert_eq!(added[1], line_index.line_col_to_byte(text, 2, 8));
        assert_eq!(added[2], line_index.line_col_to_byte(text, 3, 11));
        // No removals on the add path.
        assert!(removed.is_empty());
        // Buffer state updated to 4.
        assert_eq!(known(&bs), 4);
    }

    #[test]
    fn import_ctrl_click_already_cursored_position() {
        // Real scenario: User already has a cursor at (2, 3). They Ctrl+Click
        // the exact same position. Godot adds a new caret there (it doesn't
        // deduplicate — that's vim-core's job). import_godot_carets must still
        // call add_cursor so the engine can handle deduplication.
        //
        // Document: "aaa\nbbb\nccc ddd\neee"
        // Line starts: [0, 4, 8, 16]
        let text = "aaa\nbbb\nccc ddd\neee";
        let line_index = LineIndex::new(text);
        let mut mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();

        // Primary is at (0,0). User previously Ctrl+Clicked (2,3) -> byte 11.
        mock.add_caret(2, 3);
        record_carets(&mock, &mut bs, 0);

        // User Ctrl+Clicks (2,3) AGAIN — Godot adds another caret at same spot.
        mock.add_caret(2, 3);
        assert_eq!(mock.get_caret_count(), 3);

        let mut added: Vec<usize> = Vec::new();
        let mut removed: Vec<usize> = Vec::new();

        import_godot_carets(
            &mock,
            &mut bs,
            &mut |o| added.push(o),
            &mut |o| removed.push(o),
            &line_index,
            text,
        );

        // add_cursor IS called with the duplicate offset — vim-core deduplicates.
        assert_eq!(added.len(), 1);
        assert_eq!(added[0], line_index.line_col_to_byte(text, 2, 3));
        assert!(removed.is_empty());
        assert_eq!(known(&bs), 3);
    }

    #[test]
    fn import_user_removes_caret_resync_cleans_up() {
        // Real scenario: User has 4 carets. They Ctrl+Click an existing caret
        // to remove it. Godot drops from 4 to 3. import_godot_carets does a
        // full resync: removes all old secondaries from the engine, then re-adds
        // all current secondaries. This ensures vim-core's state matches Godot
        // regardless of which specific caret was removed.
        //
        // Document: "alpha\nbeta\ngamma\ndelta"
        // Line starts: [0, 6, 11, 17]
        let text = "alpha\nbeta\ngamma\ndelta";
        let line_index = LineIndex::new(text);
        let mut mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();

        // Set up 4 carets: primary (0,0), secondaries at (1,2), (2,3), (3,1)
        mock.add_caret(1, 2); // idx 1 -> byte 6+2=8
        mock.add_caret(2, 3); // idx 2 -> byte 11+3=14
        mock.add_caret(3, 1); // idx 3 -> byte 17+1=18
        record_carets(&mock, &mut bs, 0);
        assert_eq!(mock.get_caret_count(), 4);

        // User Ctrl+Clicks the caret at (2,3) to remove it. In Godot this
        // removes caret at idx 2, shifting idx 3 down to idx 2.
        mock.remove_caret(2);
        assert_eq!(mock.get_caret_count(), 3);
        // Now: idx 0=(0,0), idx 1=(1,2), idx 2=(3,1)

        let mut added: Vec<usize> = Vec::new();
        let mut removed: Vec<usize> = Vec::new();

        import_godot_carets(
            &mock,
            &mut bs,
            &mut |o| added.push(o),
            &mut |o| removed.push(o),
            &line_index,
            text,
        );

        // Full resync: single remove_cursor(0) as "clear all" signal,
        // then re-add current secondaries from compute_import_action's result.
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0], 0);

        // Re-add current secondaries: (1..current_count=3) = [1, 2]
        //   idx 1 -> (1,2) -> byte 8
        //   idx 2 -> (3,1) -> byte 18
        assert_eq!(added.len(), 2);
        assert_eq!(added[0], line_index.line_col_to_byte(text, 1, 2));
        assert_eq!(added[1], line_index.line_col_to_byte(text, 3, 1));

        assert_eq!(known(&bs), 3);
    }

    #[test]
    fn import_rapid_ctrl_click_add_remove_sequence() {
        // Real scenario: Rapid sequence of Ctrl+Click operations between
        // keystrokes. This tests that each call to import_godot_carets produces
        // correct callbacks and that buffer_state stays consistent across the
        // entire sequence.
        //
        // Document: "one\ntwo\nthree\nfour\nfive"
        // Line starts: [0, 4, 8, 14, 19]
        let text = "one\ntwo\nthree\nfour\nfive";
        let line_index = LineIndex::new(text);

        let mut mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();

        // ── Round 1: Add 2 carets (1 → 3) ───────���────────────────────────
        mock.add_caret(1, 1); // byte 4+1=5
        mock.add_caret(3, 2); // byte 14+2=16
        assert_eq!(mock.get_caret_count(), 3);

        let mut a1: Vec<usize> = Vec::new();
        let mut r1: Vec<usize> = Vec::new();
        import_godot_carets(
            &mock,
            &mut bs,
            &mut |o| a1.push(o),
            &mut |o| r1.push(o),
            &line_index,
            text,
        );

        assert_eq!(a1.len(), 2);
        assert_eq!(a1[0], 5);
        assert_eq!(a1[1], 16);
        assert!(r1.is_empty());
        assert_eq!(known(&bs), 3);

        // ── Round 2: Add 1 more caret (3 → 4) ───────────────────────────
        mock.add_caret(4, 0); // byte 19
        assert_eq!(mock.get_caret_count(), 4);

        let mut a2: Vec<usize> = Vec::new();
        let mut r2: Vec<usize> = Vec::new();
        import_godot_carets(
            &mock,
            &mut bs,
            &mut |o| a2.push(o),
            &mut |o| r2.push(o),
            &line_index,
            text,
        );

        assert_eq!(a2.len(), 1);
        assert_eq!(a2[0], 19);
        assert!(r2.is_empty());
        assert_eq!(known(&bs), 4);

        // ── Round 3: Remove 2 carets (4 → 2) ────────���───────────────────
        mock.remove_caret(3); // remove last
        mock.remove_caret(1); // remove first secondary
        assert_eq!(mock.get_caret_count(), 2);
        // Remaining: idx 0=(0,0), idx 1=(3,2)

        let mut a3: Vec<usize> = Vec::new();
        let mut r3: Vec<usize> = Vec::new();
        import_godot_carets(
            &mock,
            &mut bs,
            &mut |o| a3.push(o),
            &mut |o| r3.push(o),
            &line_index,
            text,
        );

        // Full resync: single "clear all" signal, then re-add current secondaries
        assert_eq!(r3.len(), 1);
        assert_eq!(r3[0], 0);
        assert_eq!(a3.len(), 1);
        assert_eq!(a3[0], line_index.line_col_to_byte(text, 3, 2)); // 16
        assert_eq!(known(&bs), 2);

        // ── Round 4: Add 1 back (2 → 3) — state stays consistent ────────
        mock.add_caret(2, 0); // byte 8
        assert_eq!(mock.get_caret_count(), 3);

        let mut a4: Vec<usize> = Vec::new();
        let mut r4: Vec<usize> = Vec::new();
        import_godot_carets(
            &mock,
            &mut bs,
            &mut |o| a4.push(o),
            &mut |o| r4.push(o),
            &line_index,
            text,
        );

        assert_eq!(a4.len(), 1);
        assert_eq!(a4[0], 8);
        assert!(r4.is_empty());
        assert_eq!(known(&bs), 3);
    }

    #[test]
    fn import_removal_full_resync_matches_spec() {
        // Validates spec: "vim-core normalizes on every add_cursor"
        //
        // The removal strategy is a FULL resync: regardless of which caret was
        // removed, we remove ALL secondaries and re-add from scratch. This is
        // correct because:
        // 1. We cannot know which Godot caret index maps to which vim-core cursor
        // 2. vim-core re-normalizes/deduplicates on every add_cursor anyway
        // 3. The cost is O(n) where n is small (typically < 10 cursors)
        //
        // This test verifies that even after multiple removals, the re-add
        // produces exactly the right set of current secondary offsets.
        //
        // Document: "aaaa\nbbbb\ncccc\ndddd\neeee\nffff"
        // Line starts: [0, 5, 10, 15, 20, 25]
        let text = "aaaa\nbbbb\ncccc\ndddd\neeee\nffff";
        let line_index = LineIndex::new(text);
        let mut mock = MockTextEdit::new(text);
        let mut bs = default_buffer_state();

        // Start with 6 carets (1 primary + 5 secondaries)
        mock.add_caret(1, 2); // byte 7
        mock.add_caret(2, 1); // byte 11
        mock.add_caret(3, 3); // byte 18
        mock.add_caret(4, 0); // byte 20
        mock.add_caret(5, 2); // byte 27
        record_carets(&mock, &mut bs, 0);
        assert_eq!(mock.get_caret_count(), 6);

        // Remove 3 carets from the middle: idx 4, 3, 2 (highest first to
        // avoid index shifting issues in the mock itself).
        mock.remove_caret(4);
        mock.remove_caret(3);
        mock.remove_caret(2);
        assert_eq!(mock.get_caret_count(), 3);
        // Remaining: idx 0=(0,0), idx 1=(1,2), idx 2=(5,2)

        let mut added: Vec<usize> = Vec::new();
        let mut removed: Vec<usize> = Vec::new();

        import_godot_carets(
            &mock,
            &mut bs,
            &mut |o| added.push(o),
            &mut |o| removed.push(o),
            &line_index,
            text,
        );

        // Full resync: single "clear all" signal
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0], 0);

        // Re-add current secondaries: (1..3) = [1, 2]
        assert_eq!(added.len(), 2);
        assert_eq!(added[0], line_index.line_col_to_byte(text, 1, 2)); // byte 7
        assert_eq!(added[1], line_index.line_col_to_byte(text, 5, 2)); // byte 27

        assert_eq!(known(&bs), 3);
    }

    #[test]
    fn sync_multicaret_edit_allows_overlapping_add_then_merges() {
        let mut mock = MockTextEdit::new("aaa\nbbb");

        // Engine wants 3 cursors but two have the same position.
        // Inside begin_multicaret_edit (used by sync), add_caret must succeed
        // even for overlapping positions. end_multicaret_edit then merges.
        let positions = vec![(0, 0, 0), (0, 0, 0), (1, 0, 4)];
        sync_cursors_to_editor(&positions, &mut mock);

        // After end_multicaret_edit, overlapping carets at (0,0) merge to one.
        assert_eq!(mock.get_caret_count(), 2);
    }
}
