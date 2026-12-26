//! What Vim shows when the pointer or Godot changes the selection or the
//! caret: a drag enters Visual once with the shape Godot selected, a click
//! out of Visual leaves it the way Esc does (so `gv` works), Godot's own
//! selections stay Godot's, and Godot's undo leaves no selection behind.
//!
//! Every function here runs inside an open [`Entry`], after its `pull`.

use unicode_segmentation::UnicodeSegmentation;
use vim_core::commands::helpers::curswant_of;
use vim_core::effects::Effect;
use vim_core::primitives::changeset::{Assoc, ChangeSet};
use vim_core::primitives::{Offset, SelectionShape};

use super::sync::{Entry, GodotSelection, SelectionMode, SyncHost, SyncPort};
use crate::bridge::codec::{self, LineIndex};
use crate::multi_cursor::sync::{import_carets, put_carets_on_characters, report_primary};
use crate::state::sync::{GestureState, PointerGesture};

/// A left-button event, as `gui_input` sees it before TextEdit does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PointerEvent {
    Press,
    /// Motion with the left button held.
    Motion,
    Release,
}

/// A mouse event as Godot delivers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RawPointer {
    Button { left: bool, pressed: bool },
    Motion { left_held: bool },
}

/// Only the left button makes a gesture: the wheel, right and middle
/// buttons, and motion with the button up are ignored.
pub(crate) fn classify(raw: RawPointer) -> Option<PointerEvent> {
    match raw {
        RawPointer::Button { left: false, .. } | RawPointer::Motion { left_held: false } => None,
        RawPointer::Button { pressed: true, .. } => Some(PointerEvent::Press),
        RawPointer::Button { pressed: false, .. } => Some(PointerEvent::Release),
        RawPointer::Motion { left_held: true } => Some(PointerEvent::Motion),
    }
}

/// Where a caret step runs from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    /// The deferred `caret_changed` of a caret godot-vim did not move.
    Caret,
    /// The start of a key's entry.
    Key,
    /// Deferred from the release, after TextEdit handled it.
    Release,
}

/// Feed one pointer event to the gesture. `mode` is Godot's selection mode
/// now; it is ignored at the press. Returns `true` when the press opens a
/// gesture in Visual, which clicks out of it.
pub(crate) fn record_pointer(
    gesture: &mut PointerGesture,
    event: PointerEvent,
    mode: SelectionMode,
    in_visual: bool,
) -> bool {
    match event {
        PointerEvent::Press => {
            *gesture = PointerGesture::pressed();
            in_visual
        }
        PointerEvent::Motion => {
            if gesture.is_held() {
                gesture.state = GestureState::Dragging;
                gesture.record(mode);
            }
            false
        }
        PointerEvent::Release => {
            if gesture.is_held() {
                gesture.record(mode);
                gesture.state = GestureState::Released;
            }
            false
        }
    }
}

/// A Godot selection as Visual mode's shape and inclusive byte ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VisualExtents {
    pub(crate) shape: SelectionShape,
    pub(crate) anchor: usize,
    pub(crate) head: usize,
}

/// `mode` is the gesture's recorded selection mode. Godot's selection end is
/// exclusive, so a forward selection's Vim end is the grapheme before the
/// caret, and a backward one keeps its anchor at the origin. A LINE selection drops the line
/// of its later end only when that end is at column 0 past the other end:
/// Godot ends a downward line drag at the start of the next line, an upward
/// one at the end of the origin line, and the last line at its own end.
pub(crate) fn visual_extents(
    text: &str,
    selection: &GodotSelection,
    mode: Option<SelectionMode>,
) -> VisualExtents {
    let index = LineIndex::new(text);
    let byte = |(line, col): (i32, i32)| index.line_col_to_byte(text, line, col);
    let forward = selection.origin <= selection.caret;
    if mode == Some(SelectionMode::Line) {
        let (first, last) = if forward {
            (selection.origin, selection.caret)
        } else {
            (selection.caret, selection.origin)
        };
        let last_line = if last.1 == 0 && last.0 > first.0 {
            last.0 - 1
        } else {
            last.0
        };
        let (anchor, head) = if forward {
            (first.0, last_line)
        } else {
            (last_line, first.0)
        };
        return VisualExtents {
            shape: SelectionShape::Line,
            anchor: byte((anchor, 0)),
            head: byte((head, 0)),
        };
    }
    let (origin, caret) = (byte(selection.origin), byte(selection.caret));
    let head = if forward && origin != caret {
        previous_grapheme(text, caret)
    } else {
        caret
    };
    let anchor = origin;
    VisualExtents {
        shape: SelectionShape::Char,
        anchor,
        head,
    }
}

fn previous_grapheme(text: &str, byte: usize) -> usize {
    text.get(..byte)
        .and_then(|head| head.graphemes(true).next_back())
        .map_or(byte, |g| byte - g.len())
}

/// The caret step: the view after a caret change godot-vim did not make.
/// Returns `true` when the engine or the editor changed.
pub(crate) fn caret_step<H: SyncHost>(entry: &mut Entry<'_, H>, route: Route) -> bool {
    let gesture = entry.host_mut().host_sync().gesture;
    let run = match route {
        Route::Caret => true,
        // A held button is not a view change: a key typed during it must
        // not resolve a pending mapping prefix or reset `curswant`.
        Route::Key | Route::Release => gesture.state == GestureState::Released,
    };
    if !run {
        return false;
    }
    if gesture.state == GestureState::Released {
        entry.host_mut().host_sync().gesture = PointerGesture::default();
    }
    if entry.engine().mode().is_command_line() {
        return false;
    }
    if entry.engine().has_host_prefix() {
        // The caret Godot moved by typing the prefix, which this entry's
        // pull took: the mapping still waits.
        let typed = entry
            .pulled
            .edit
            .is_some_and(|e| e.class == super::sync::EditClass::GodotTyping);
        if typed && !gesture.is_open() && entry.host().port().selection().is_none() {
            return false;
        }
        entry.engine_mut().commit_host_prefix();
    }
    resolve_prefix(entry);
    if gesture.is_open() {
        gesture_step(entry, gesture)
    } else {
        host_step(entry)
    }
}

/// A gesture never outlives the button: a press seen at attach, or one
/// whose release went to another control, ends with no caret step.
pub(crate) fn close_lost_gesture<H: SyncHost>(entry: &mut Entry<'_, H>) {
    let held = entry.host().port().left_button_held();
    let gesture = &mut entry.host_mut().host_sync().gesture;
    if gesture.is_held() && !held {
        *gesture = PointerGesture::default();
    }
}

/// A pointer gesture is open: its selection is Visual's.
fn gesture_step<H: SyncHost>(entry: &mut Entry<'_, H>, mut gesture: PointerGesture) -> bool {
    // A line-number click selects in LINE mode at the press, before any
    // motion or release records it (`code_edit.cpp@4.7:3350-3357`), and on
    // an empty line Visual's drawing leaves no selection for the release.
    if let Some(live) = entry.host().port().selection() {
        gesture.record(live.mode);
    }
    let mut changed = false;
    if entry.engine().mode().is_visual_or_select() && !gesture.entered_visual {
        // The press could not click out (a host request was pending).
        if !click_out(entry) {
            return false;
        }
        changed = true;
    }
    let mode = entry.engine().mode();
    let live = entry.host().port().selection().map(|s| (s.origin, s.caret));
    // Godot 4.5 extends a pointer drag from the selection's current origin
    // (`text_edit.cpp` `_update_selection_mode_pointer`), which may be the
    // one godot-vim drew; 4.6 keeps its own.
    let seen = match (live, gesture.drawn, gesture.seen) {
        (Some(_), Some(_), seen) if live == gesture.drawn => seen,
        (Some(live), Some(drawn), Some(seen)) if live.0 == drawn.0 => Some((seen.0, live.1)),
        _ => live,
    };
    let selection = seen.map(|(origin, caret)| GodotSelection {
        origin,
        caret,
        mode: SelectionMode::None,
    });
    let changed = if let Some(current) = mode.visual_type().map(SelectionShape::from) {
        let extents = match selection {
            Some(selection) => visual_extents(entry.host().text(), &selection, gesture.mode),
            // The drag came back to its origin and Godot dropped the
            // selection: Vim keeps one character at the cursor.
            None => {
                let caret = caret_byte(entry);
                VisualExtents {
                    shape: current,
                    anchor: caret,
                    head: caret,
                }
            }
        };
        if extents.shape == current {
            render(entry, extents);
        } else {
            enter_visual(entry, extents);
        }
        true
    } else {
        match selection {
            Some(selection) if !gesture.entered_visual => {
                import_carets(entry);
                let extents = visual_extents(entry.host().text(), &selection, gesture.mode);
                enter_visual(entry, extents);
                true
            }
            // Visual was left during this gesture: it is entered once.
            Some(_) => changed,
            None => adopt_caret(entry) || changed,
        }
    };
    let entered = entry.engine().mode().is_visual_or_select();
    let drawn = entry.host().port().selection().map(|s| (s.origin, s.caret));
    let open = &mut entry.host_mut().host_sync().gesture;
    if open.is_open() {
        open.mode = gesture.mode;
        open.entered_visual |= entered;
        open.seen = seen;
        open.drawn = drawn;
    }
    changed
}

/// No gesture: Godot moved the caret or selected on its own.
fn host_step<H: SyncHost>(entry: &mut Entry<'_, H>) -> bool {
    let mode = entry.engine().mode();
    let selection = entry.host().port().selection();
    if mode.is_visual_or_select() {
        return match selection {
            None => {
                if !click_out(entry) {
                    return false;
                }
                adopt_caret(entry);
                true
            }
            Some(selection) => match current_extents(entry) {
                Some(current) => {
                    let extents = follow_host(entry, current, &selection);
                    render(entry, extents);
                    true
                }
                // Several areas, and Godot left one selection.
                None => {
                    import_carets(entry);
                    if entry.engine().state().multi_cursor().is_active() {
                        return false;
                    }
                    let extents = visual_extents(entry.host().text(), &selection, None);
                    enter_visual(entry, extents);
                    true
                }
            },
        };
    }
    match selection {
        // The pull told the engine already, by the key: a second report
        // would end the macro's record of a Shift move.
        _ if entry.pulled.caret_key => false,
        // Insert keeps it for the key that types over it.
        Some(_) if mode.is_insert() || mode.is_replace() => adopt_caret(entry),
        Some(selection) => keep_host_selection(entry, selection),
        None => adopt_caret(entry),
    }
}

/// Leave Visual as Esc does, without the Esc being typed: it is never
/// remapped or recorded, and vim-core's own exit writes `gv`, `'<` and `'>`
/// with no jumplist entry. A pending mapping prefix is resolved first, the
/// way its timeout would. Returns `false`, changing nothing, while a host
/// request is pending: the drain would drop what the request returns.
pub(crate) fn click_out<H: SyncHost>(entry: &mut Entry<'_, H>) -> bool {
    resolve_prefix(entry);
    if !entry.engine().mode().is_visual_or_select() {
        return true;
    }
    let pending = entry.pending_request_count();
    if pending > 0 {
        log::debug!("click out of Visual waits: {pending} host request(s) pending");
        return false;
    }
    entry.engine_mut().feed_keys("<Esc>", false);
    loop {
        report_primary(entry);
        if !entry.drain_and_process_one() {
            break;
        }
    }
    debug_assert_eq!(
        entry.pending_request_count(),
        pending,
        "the click out's drain raised a host request"
    );
    true
}

fn resolve_prefix<H: SyncHost>(entry: &mut Entry<'_, H>) {
    if entry.engine().has_pending_mapping() {
        report_primary(entry);
        let _ = entry.process_timeout();
    }
}

/// Godot's undo or redo outside Insert, after Visual was left: nothing
/// selected, one caret, at the start of the selection Godot restored or
/// where Godot put the caret.
pub(crate) fn after_godot_undo<H: SyncHost>(
    entry: &mut Entry<'_, H>,
    selection: Option<GodotSelection>,
    caret: (i32, i32),
) {
    let start = selection.map_or(caret, |s| s.origin.min(s.caret));
    let port = entry.host_mut().port_mut();
    port.deselect();
    port.remove_secondary_carets();
    port.set_caret(start);
    adopt_caret(entry);
}

/// Godot, or something else in the editor, changed the text: a caret that
/// moved with it (a connected signal's new function, a trailing space
/// trimmed on save) is a caret move like any other.
pub(crate) fn after_godot_edit<H: SyncHost>(entry: &mut Entry<'_, H>, before: (i32, i32)) {
    if entry.engine().mode().is_normal()
        && entry.host().port().selection().is_none()
        && entry.host().port().caret() != before
        && !entry.engine().state().multi_cursor().is_active()
    {
        adopt_caret(entry);
    }
}

/// Visual's extents and shape before a host edit, to follow it.
pub(crate) fn visual_before_edit<H: SyncHost>(
    entry: &mut Entry<'_, H>,
) -> Option<(usize, usize, SelectionShape)> {
    let shape = entry.engine().mode().visual_type()?;
    if entry.engine().state().multi_cursor().is_active() {
        return None;
    }
    let range = entry.host().selection()?;
    Some((range.anchor().get(), range.head().get(), shape.into()))
}

/// Tell vim-core the selection an edit about to be reported finds, for `gv`
/// after its undo. vim-core keeps those of several cursors itself.
pub(crate) fn tell_selection_before_edit<H: SyncHost>(entry: &mut Entry<'_, H>) {
    if !entry.engine().mode().is_visual_or_select()
        || entry.engine().state().multi_cursor().is_active()
    {
        return;
    }
    if let Some(selection) = entry.host().selection() {
        entry.engine_mut().set_selection_before_edit(selection);
    }
}

/// Move Visual's extents through a host edit and show them again.
pub(crate) fn remap_visual<H: SyncHost>(
    entry: &mut Entry<'_, H>,
    (anchor, head, shape): (usize, usize, SelectionShape),
    old: &str,
) {
    if !entry.engine().mode().is_visual_or_select() {
        return;
    }
    let new = entry.host().text();
    let prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = old.as_bytes()[prefix..]
        .iter()
        .rev()
        .zip(new.as_bytes()[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let changes = ChangeSet::from_edit_len(
        old.len(),
        prefix,
        old.len() - prefix - suffix,
        new.len() - prefix - suffix,
    );
    let map = |offset: usize| {
        let mapped = changes
            .map_offset(Offset::new(offset), Assoc::BeforeSticky)
            .get()
            .min(new.len());
        (0..=mapped)
            .rev()
            .find(|&b| new.is_char_boundary(b))
            .unwrap_or(0)
    };
    let mut extents = VisualExtents {
        shape,
        anchor: map(anchor),
        head: map(head),
    };
    if let Some(selection) = entry.host().port().selection() {
        extents = follow_host(entry, extents, &selection);
    }
    render(entry, extents);
}

/// Visual and a selection Godot changed itself with no gesture open (Find
/// Next, Move Line Up, Select All): Visual takes Godot's selection in its
/// own shape. Godot's selection as godot-vim drew it changes nothing.
fn follow_host<H: SyncHost>(
    entry: &Entry<'_, H>,
    current: VisualExtents,
    selection: &GodotSelection,
) -> VisualExtents {
    let text = entry.host().text();
    if drawn_selection(text, current) == Some((selection.origin, selection.caret)) {
        return current;
    }
    followed_extents(text, selection, current.shape).unwrap_or(current)
}

/// Godot's selection for `extents`, as `effects::cursor::handle_set_selection`
/// draws it. `None` for a block, which Godot cannot show.
fn drawn_selection(text: &str, extents: VisualExtents) -> Option<((i32, i32), (i32, i32))> {
    let index = LineIndex::new(text);
    let at = |byte: usize| {
        let lc = index.byte_to_line_col(text, byte);
        (lc.line, lc.col)
    };
    let len =
        |line: i32| codec::usize_to_i32(index.line_char_count(text, codec::i32_to_usize(line)));
    let (anchor, head) = (at(extents.anchor), at(extents.head));
    match extents.shape {
        SelectionShape::Char if extents.head >= extents.anchor => {
            Some((anchor, (head.0, (head.1 + 1).min(len(head.0)))))
        }
        SelectionShape::Char => Some(((anchor.0, (anchor.1 + 1).min(len(anchor.0))), head)),
        SelectionShape::Line => {
            let (top, bottom) = (anchor.0.min(head.0), anchor.0.max(head.0));
            let (top, bottom) = ((top, 0), (bottom, len(bottom)));
            Some(if head.0 >= anchor.0 {
                (top, bottom)
            } else {
                (bottom, top)
            })
        }
        _ => None,
    }
}

/// Godot's selection as Visual extents of `shape`: V-LINE takes its lines,
/// V-BLOCK is never read back.
fn followed_extents(
    text: &str,
    selection: &GodotSelection,
    shape: SelectionShape,
) -> Option<VisualExtents> {
    let index = LineIndex::new(text);
    let byte = |(line, col): (i32, i32)| index.line_col_to_byte(text, line, col);
    let (anchor, head) = match shape {
        SelectionShape::Line => (byte((selection.origin.0, 0)), byte((selection.caret.0, 0))),
        SelectionShape::Char if selection.origin <= selection.caret => {
            let (origin, caret) = (byte(selection.origin), byte(selection.caret));
            let head = if origin == caret {
                caret
            } else {
                previous_grapheme(text, caret)
            };
            (origin, head)
        }
        // A backward selection is one godot-vim drew and Godot moved: its
        // origin is a character past the anchor.
        SelectionShape::Char => {
            let origin = byte(selection.origin);
            let anchor = if selection.origin.1 > 0 {
                previous_grapheme(text, origin)
            } else {
                origin
            };
            (anchor, byte(selection.caret))
        }
        _ => return None,
    };
    Some(VisualExtents {
        shape,
        anchor,
        head,
    })
}

/// `HostSync::pointer_view` while it lives, reset on drop so a panic in
/// between cannot leave keys without `'scrolloff'`.
struct PointerView<'e, 'a, H: SyncHost>(&'e mut Entry<'a, H>);

impl<'e, 'a, H: SyncHost> PointerView<'e, 'a, H> {
    fn new(entry: &'e mut Entry<'a, H>) -> Self {
        entry.host_mut().host_sync().pointer_view = true;
        Self(entry)
    }
}

impl<H: SyncHost> Drop for PointerView<'_, '_, H> {
    fn drop(&mut self) {
        self.0.host_mut().host_sync().pointer_view = false;
    }
}

fn enter_visual<H: SyncHost>(entry: &mut Entry<'_, H>, extents: VisualExtents) {
    let result = PointerView::new(entry).0.process_mouse_selection(
        extents.anchor,
        extents.head,
        extents.shape,
    );
    if !result.deferred_actions.is_empty() {
        log::warn!(
            "mouse selection: deferred actions dropped: {:?}",
            result.deferred_actions
        );
    }
}

/// Show `extents` as Visual's without an engine entry: Visual's extents
/// live with the host, and its mode does not change.
fn render<H: SyncHost>(entry: &mut Entry<'_, H>, extents: VisualExtents) {
    PointerView::new(entry).0.host_mut().apply_effects(&[
        Effect::SetSelection {
            anchor: Offset::new(extents.anchor),
            head: Offset::new(extents.head),
            shape: extents.shape,
        },
        Effect::SetCursor {
            offset: Offset::new(extents.head),
        },
    ]);
}

fn current_extents<H: SyncHost>(entry: &Entry<'_, H>) -> Option<VisualExtents> {
    let shape = entry.engine().mode().visual_type()?;
    let range = entry.host().selection()?;
    Some(VisualExtents {
        shape: shape.into(),
        anchor: range.anchor().get(),
        head: range.head().get(),
    })
}

/// Normal with a selection Godot made (Find bar, Go to Line, Select All):
/// Godot keeps showing it, and the cursor goes to its start. Like
/// [`adopt_caret`], it leaves the engine's mode and extra carets alone, so
/// it reports no change.
fn keep_host_selection<H: SyncHost>(entry: &mut Entry<'_, H>, selection: GodotSelection) -> bool {
    let (start, end) = if selection.origin <= selection.caret {
        (selection.origin, selection.caret)
    } else {
        (selection.caret, selection.origin)
    };
    if selection.caret != start {
        entry.host_mut().port_mut().select(end, start);
    }
    entry.host_mut().refresh_view();
    set_curswant(entry);
    false
}

/// Take Godot's caret as a Normal move: clamped off the end of the line
/// (Vim's cursor sits on a character in Normal) and with `curswant` set
/// from its screen column, so `j` keeps the column across tabs. In Insert
/// and Replace the engine follows it as Vim follows an arrow key. Reports
/// no change: a view update would also drop Godot's extra carets.
fn adopt_caret<H: SyncHost>(entry: &mut Entry<'_, H>) -> bool {
    let mode = entry.engine().mode();
    let (line, col) = entry.host().port().caret();
    if mode.is_insert() || mode.is_replace() {
        super::sync::follow_host_caret(entry, vim_core::execution::HostCursorCause::Other);
        return false;
    }
    let text = entry.host().text();
    let len =
        codec::usize_to_i32(LineIndex::new(text).line_char_count(text, codec::i32_to_usize(line)));
    if len > 0 && col >= len {
        entry.host_mut().port_mut().set_caret((line, len - 1));
    }
    put_carets_on_characters(entry.host_mut());
    entry.host_mut().refresh_view();
    set_curswant(entry);
    false
}

fn set_curswant<H: SyncHost>(entry: &mut Entry<'_, H>) {
    let offset = caret_byte(entry);
    let tabstop = entry.engine().options().tabstop();
    let curswant = curswant_of(entry.host().text(), offset, tabstop);
    entry.engine_mut().set_sticky_column(curswant);
}

fn caret_byte<H: SyncHost>(entry: &Entry<'_, H>) -> usize {
    let text = entry.host().text();
    let (line, col) = entry.host().port().caret();
    LineIndex::new(text).line_col_to_byte(text, line, col)
}
