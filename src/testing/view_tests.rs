//! The view after the pointer or Godot moves the caret or selection
//! (`controller::view`), run as production code on `MockHost`.

use super::mock_host::Harness;
use crate::bridge::codec::LineIndex;
use crate::bridge::port::TextEditorPort;
use crate::controller::sync::{GodotSelection, SelectionMode};
use crate::controller::view::{
    classify, record_pointer, visual_extents, PointerEvent, RawPointer, VisualExtents,
};
use crate::state::sync::{GestureState, PointerGesture};
use vim_core::execution::{parse_keys_from_string, VimEngine};
use vim_core::keymap::{MappingFlags, MappingKind, MappingMode};
use vim_core::primitives::{Mode, SelectionShape, VisualType};

const TEXT: &str = "func f():\n\tvar alpha = 1\n\tvar beta = alpha + 2\n\tpass";

fn sel(origin: (i32, i32), caret: (i32, i32)) -> GodotSelection {
    GodotSelection {
        origin,
        caret,
        mode: SelectionMode::None,
    }
}

/// `visual_extents` in `(line, column)` for reading.
fn extents(
    text: &str,
    origin: (i32, i32),
    caret: (i32, i32),
    mode: Option<SelectionMode>,
) -> (SelectionShape, (i32, i32), (i32, i32)) {
    let VisualExtents {
        shape,
        anchor,
        head,
    } = visual_extents(text, &sel(origin, caret), mode);
    let index = LineIndex::new(text);
    let at = |b: usize| {
        let lc = index.byte_to_line_col(text, b);
        (lc.line, lc.col)
    };
    (shape, at(anchor), at(head))
}

#[test]
fn visual_extents_by_direction_and_mode() {
    use SelectionShape::{Char, Line};
    let pointer = Some(SelectionMode::Pointer);
    let line = Some(SelectionMode::Line);
    let rows = [
        // Godot's end is exclusive: the last selected character is before it.
        ((1, 1), (1, 4), pointer, (Char, (1, 1), (1, 3))),
        // Backward: the anchor stays on the character pressed.
        ((1, 4), (1, 1), pointer, (Char, (1, 4), (1, 1))),
        // A forward end at column 0 ends on the newline before it.
        ((1, 1), (2, 0), pointer, (Char, (1, 1), (1, 14))),
        // Drag back to the origin: one character at the caret.
        ((1, 3), (1, 3), pointer, (Char, (1, 3), (1, 3))),
        // Word selections are characters too.
        (
            (1, 5),
            (1, 10),
            Some(SelectionMode::Word),
            (Char, (1, 5), (1, 9)),
        ),
        // LINE down: Godot ends at the start of the next line.
        ((1, 0), (3, 0), line, (Line, (1, 0), (2, 0))),
        // LINE up: Godot starts at the end of the origin line.
        ((2, 21), (1, 0), line, (Line, (2, 0), (1, 0))),
        // The last line has no newline: Godot ends at its end.
        ((2, 0), (3, 5), line, (Line, (2, 0), (3, 0))),
        // One line by its number.
        ((1, 0), (2, 0), line, (Line, (1, 0), (1, 0))),
        // No recorded mode (a selection Godot made in Insert): characters.
        ((1, 0), (2, 0), None, (Char, (1, 0), (1, 14))),
    ];
    for (origin, caret, mode, want) in rows {
        assert_eq!(
            extents(TEXT, origin, caret, mode),
            want,
            "{origin:?} {caret:?} {mode:?}"
        );
    }
}

#[test]
fn only_the_left_button_makes_a_gesture() {
    let rows = [
        (
            RawPointer::Button {
                left: true,
                pressed: true,
            },
            Some(PointerEvent::Press),
        ),
        (
            RawPointer::Button {
                left: true,
                pressed: false,
            },
            Some(PointerEvent::Release),
        ),
        (
            RawPointer::Motion { left_held: true },
            Some(PointerEvent::Motion),
        ),
        // Wheel, right and middle buttons.
        (
            RawPointer::Button {
                left: false,
                pressed: true,
            },
            None,
        ),
        (
            RawPointer::Button {
                left: false,
                pressed: false,
            },
            None,
        ),
        (RawPointer::Motion { left_held: false }, None),
    ];
    for (raw, want) in rows {
        assert_eq!(classify(raw), want, "{raw:?}");
    }
}

#[test]
fn the_gesture_by_event_and_engine_mode() {
    use GestureState::{Dragging, Idle, Pressed, Released};
    use PointerEvent::{Motion, Press, Release};
    let at = |state, mode| PointerGesture {
        state,
        mode,
        entered_visual: true,
        ..PointerGesture::default()
    };
    let pointer = Some(SelectionMode::Pointer);
    let line = Some(SelectionMode::Line);
    // (before, event, Godot's mode now, in Visual) -> (after, clicks out)
    let rows = [
        // A press starts afresh and never reads the mode (stale on 4.5).
        (
            at(Released, line),
            Press,
            SelectionMode::Line,
            false,
            PointerGesture::pressed(),
            false,
        ),
        (
            at(Idle, None),
            Press,
            SelectionMode::None,
            true,
            PointerGesture::pressed(),
            true,
        ),
        (
            PointerGesture::pressed(),
            Motion,
            SelectionMode::Pointer,
            true,
            PointerGesture {
                state: Dragging,
                mode: pointer,
                ..PointerGesture::default()
            },
            false,
        ),
        // NONE never replaces a recorded mode (4.6+ resets at the release).
        (
            at(Dragging, pointer),
            Motion,
            SelectionMode::None,
            false,
            at(Dragging, pointer),
            false,
        ),
        (
            at(Dragging, pointer),
            Release,
            SelectionMode::Line,
            false,
            at(Released, line),
            false,
        ),
        (
            at(Pressed, None),
            Release,
            SelectionMode::Word,
            true,
            at(Released, Some(SelectionMode::Word)),
            false,
        ),
        // Not held: motion and release change nothing.
        (
            at(Idle, None),
            Motion,
            SelectionMode::Pointer,
            false,
            at(Idle, None),
            false,
        ),
        (
            at(Released, pointer),
            Release,
            SelectionMode::Line,
            false,
            at(Released, pointer),
            false,
        ),
    ];
    for (before, event, mode, in_visual, after, clicks_out) in rows {
        let mut gesture = before;
        let got = record_pointer(&mut gesture, event, mode, in_visual);
        assert_eq!(
            (gesture, got),
            (after, clicks_out),
            "{before:?} {event:?} {mode:?} {in_visual}"
        );
    }
}

fn click(h: &mut Harness, line: i32, col: i32) {
    h.press(line, col);
    h.release(SelectionMode::Pointer);
}

/// Vim `normal.c` `nv_esc` ends Visual through `end_visual_mode`, which
/// sets `'<`, `'>` and `gv`'s area (`curbuf->b_visual`); a click with the
/// mouse does the same through `jump_to_mouse` and adds no jump
/// (`mouse.c` `do_mouse`).
#[test]
fn a_click_out_of_visual_keeps_gv_and_marks_and_adds_no_jump() {
    let mut h = Harness::new(TEXT);
    h.place_caret(1, 1);
    h.feed("vll");
    assert_eq!(h.mode(), Mode::Visual(VisualType::Char));
    let jumps = h.jumplist_len();
    let pending = h.pending_requests();

    click(&mut h, 3, 1);
    assert_eq!(h.mode(), Mode::Normal);
    assert_eq!(h.caret(), (3, 1));
    assert_eq!(h.selection(), None);
    assert_eq!(h.jumplist_len(), jumps, "no jumplist entry");
    assert_eq!(h.pending_requests(), pending, "the drain raised no request");

    h.feed("`<");
    assert_eq!(h.caret(), (1, 1));
    h.feed("`>");
    assert_eq!(h.caret(), (1, 3));
    h.feed("gv");
    assert_eq!(h.mode(), Mode::Visual(VisualType::Char));
    assert_eq!(h.selection(), Some(((1, 1), (1, 4))));
}

#[test]
fn a_click_out_of_visual_records_nothing_in_a_macro() {
    let mut h = Harness::new(TEXT);
    h.place_caret(1, 1);
    h.feed("qavl");
    click(&mut h, 2, 1);
    assert_eq!(h.mode(), Mode::Normal);
    h.feed("q");
    assert_eq!(h.register('a').as_deref(), Some("vl"));
}

#[test]
fn a_normal_click_past_the_end_of_a_line_clamps() {
    let mut h = Harness::new(TEXT);
    click(&mut h, 1, 14);
    assert_eq!(h.caret(), (1, 13), "on the last character");
    h.feed("x");
    assert_eq!(h.line(1), "\tvar alpha = ");
}

/// Vim `mouse.c` `jump_to_mouse` sets `curwin->w_curswant` from the screen
/// column, so `j` keeps the column a tab moved.
#[test]
fn a_click_on_a_tab_indented_line_then_j_keeps_the_screen_column() {
    let mut h = Harness::new(TEXT);
    click(&mut h, 1, 6);
    h.feed("j");
    assert_eq!(h.caret(), (2, 6));
}

#[test]
fn a_drag_enters_visual_once_and_follows_back_past_its_origin() {
    let mut h = Harness::new(TEXT);
    let jumps = h.jumplist_len();
    h.press(1, 3);
    assert_eq!(h.mode(), Mode::Normal);

    h.drag(1, 6, SelectionMode::Pointer);
    assert_eq!(h.mode(), Mode::Visual(VisualType::Char));
    assert_eq!(h.selection(), Some(((1, 3), (1, 6))));

    h.drag(1, 3, SelectionMode::Pointer);
    assert_eq!(
        h.mode(),
        Mode::Visual(VisualType::Char),
        "kept at the origin"
    );
    assert_eq!(h.selection(), Some(((1, 3), (1, 4))), "one character");

    h.drag(1, 1, SelectionMode::Pointer);
    assert_eq!(h.mode(), Mode::Visual(VisualType::Char));
    assert_eq!(
        h.selection(),
        Some(((1, 4), (1, 1))),
        "back past the origin"
    );

    h.release(SelectionMode::Pointer);
    assert_eq!(h.mode(), Mode::Visual(VisualType::Char));
    assert_eq!(h.jumplist_len(), jumps + 1, "one Visual entry");
    assert!(h.engine().state().last_visual().is_none(), "no Esc fed");
    h.feed("d");
    assert_eq!(h.line(1), "\t alpha = 1");
}

#[test]
fn a_backward_drag_keeps_its_anchor_when_godot_extends_from_the_drawn_origin() {
    let mut h = Harness::new(TEXT);
    h.press(2, 4);
    h.drag_from_origin(2, 1, SelectionMode::Pointer);
    h.drag_from_origin(1, 3, SelectionMode::Pointer);
    h.drag_from_origin(1, 2, SelectionMode::Pointer);
    h.release(SelectionMode::Pointer);
    h.feed("d");
    assert_eq!(h.text(), "func f():\n\tvbeta = alpha + 2\n\tpass");
}

#[test]
fn a_line_drag_up_is_v_line_of_the_lines_it_covers() {
    let mut h = Harness::new(TEXT);
    h.press(2, 21);
    // TextEdit's LINE mode selects from the end of the origin line upward.
    h.pointer(PointerEvent::Motion, SelectionMode::Line);
    h.godot_select((2, 21), (1, 0));
    h.release(SelectionMode::Line);
    assert_eq!(h.mode(), Mode::Visual(VisualType::Line));
    h.feed("d");
    assert_eq!(h.text(), "func f():\n\tpass");
}

#[test]
fn the_release_sets_the_shape_a_triple_click_ends_with() {
    let mut h = Harness::new(TEXT);
    h.press(1, 3);
    // The press selected the line; only the release records LINE.
    h.godot_select((1, 0), (2, 0));
    assert_eq!(h.mode(), Mode::Visual(VisualType::Char));
    h.release(SelectionMode::Line);
    assert_eq!(h.mode(), Mode::Visual(VisualType::Line));
    h.feed("d");
    assert_eq!(h.text(), "func f():\n\tvar beta = alpha + 2\n\tpass");
}

/// Vim `ops.c` `op_delete` yanks a Visual line selection linewise.
#[test]
fn a_line_number_click_is_v_line_on_every_kind_of_line() {
    use vim_core::primitives::MotionType;
    let text = "func f():\n\n\tvar a = 1\n\n\tpass";
    let rows = [
        // An empty line: Visual's drawing of it leaves Godot no selection.
        (1, "func f():\n\tvar a = 1\n\n\tpass", "\n"),
        (3, "func f():\n\n\tvar a = 1\n\tpass", "\n"),
        (2, "func f():\n\n\n\tpass", "\tvar a = 1\n"),
        (4, "func f():\n\n\tvar a = 1\n", "\tpass\n"),
    ];
    for (line, after, yanked) in rows {
        let mut keys = Harness::new(text);
        keys.place_caret(line, 0);
        keys.feed("Vd");
        let mut h = Harness::new(text);
        h.number_click(line);
        assert_eq!(h.mode(), Mode::Visual(VisualType::Line), "line {line}");
        h.feed("d");
        assert_eq!(h.text(), keys.text(), "line {line}: as `Vd`");
        assert_eq!(h.text(), after, "line {line}");
        assert_eq!(h.register('"').as_deref(), Some(yanked), "line {line}");
        assert_eq!(
            h.register_motion('"'),
            Some(MotionType::LineWise),
            "line {line}"
        );
    }
}

#[test]
fn a_key_closes_a_gesture_whose_caret_step_has_not_run() {
    let mut h = Harness::new(TEXT);
    h.press(1, 1);
    h.pointer(PointerEvent::Motion, SelectionMode::Pointer);
    TextEditorPort::select(
        h.editor_mut(),
        crate::types::CharLineCol::new(1, 1),
        crate::types::CharLineCol::new(1, 4),
    );
    h.pointer(PointerEvent::Release, SelectionMode::Pointer);
    // The last motion and the release in the frame of the key.
    h.feed("d");
    assert_eq!(h.line(1), "\t alpha = 1");
}

#[test]
fn a_selection_godot_makes_in_normal_stays_with_the_cursor_at_its_start() {
    let mut h = Harness::new(TEXT);
    h.godot_select((1, 5), (1, 10));
    assert_eq!(h.mode(), Mode::Normal);
    assert_eq!(h.selection(), Some(((1, 10), (1, 5))));
    assert_eq!(h.caret(), (1, 5));
}

#[test]
fn a_godot_selection_in_insert_still_enters_visual() {
    let mut h = Harness::new(TEXT);
    h.place_caret(1, 1);
    h.feed("i");
    h.press(1, 1);
    h.drag(1, 4, SelectionMode::Pointer);
    assert_eq!(h.mode(), Mode::Visual(VisualType::Char));
}

#[test]
fn the_command_line_only_records_the_view() {
    let mut h = Harness::new(TEXT);
    h.feed(":");
    h.press(1, 1);
    h.drag(1, 4, SelectionMode::Pointer);
    assert_eq!(h.mode(), Mode::CommandLine);
}

#[test]
fn godot_undo_of_a_selection_leaves_one_caret_at_its_start() {
    let mut h = Harness::new(TEXT);
    h.godot_select((1, 5), (1, 10));
    h.godot_edit_notified(|m| {
        m.begin_complex_operation();
        m.insert_text("#", 1, 0);
        m.end_complex_operation();
    });
    h.feed("<Esc>");
    h.godot_undo();
    assert_eq!(h.text(), TEXT);
    assert_eq!(h.selection(), None);
    assert_eq!(h.editor().caret_count(), 1);
    assert_eq!(h.caret(), (1, 5));
    assert_eq!(h.mode(), Mode::Normal);
}

#[test]
fn godot_undo_in_visual_leaves_visual_with_gv_kept_then_deselects() {
    let mut h = Harness::new(TEXT);
    h.place_caret(1, 5);
    h.feed("viw");
    assert_eq!(h.selection(), Some(((1, 5), (1, 10))));
    // A Godot command on the Visual area: Visual follows the edit.
    h.godot_edit_notified(|m| {
        m.begin_complex_operation();
        m.insert_text("#", 1, 0);
        m.end_complex_operation();
    });
    assert_eq!(h.mode(), Mode::Visual(VisualType::Char));
    assert_eq!(h.selection(), Some(((1, 6), (1, 11))));

    h.godot_undo();
    assert_eq!(h.text(), TEXT);
    assert_eq!(h.mode(), Mode::Normal);
    assert_eq!(h.selection(), None);
    assert_eq!(h.editor().caret_count(), 1);
    assert_eq!(h.caret(), (1, 5));

    h.feed("gv");
    assert_eq!(h.mode(), Mode::Visual(VisualType::Char));
    assert_eq!(
        h.selection(),
        Some(((1, 5), (1, 10))),
        "the old Visual area"
    );
}

/// Vim `ops.c` `do_pending_operator` saves the area before the change, and
/// `u` brings it back.
#[test]
fn undo_of_a_godot_edit_in_visual_brings_back_the_area_before_it() {
    for (keys, shape) in [("viw", VisualType::Char), ("viw<C-g>", VisualType::Char)] {
        let mut h = Harness::new(TEXT);
        h.place_caret(1, 5);
        h.feed(keys);
        h.godot_edit_notified(|m| {
            m.begin_complex_operation();
            m.insert_text("#", 1, 0);
            m.end_complex_operation();
        });
        h.feed("<Esc>u");
        assert_eq!(h.text(), TEXT, "{keys}");
        h.feed("gv");
        assert_eq!(h.mode(), Mode::Visual(shape), "{keys}");
        assert_eq!(h.selection(), Some(((1, 5), (1, 10))), "{keys}");
    }
}

#[test]
fn a_click_resolves_a_pending_mapping_prefix() {
    let mut engine = VimEngine::new();
    engine.map(
        MappingMode::Normal,
        &parse_keys_from_string("zq"),
        parse_keys_from_string("x"),
        MappingKind::NonRecursive,
        MappingFlags::default(),
    );
    let mut h = Harness::with_engine(engine, TEXT);
    h.feed("z");
    assert!(h.engine().has_pending_mapping());
    click(&mut h, 2, 1);
    assert!(!h.engine().has_pending_mapping());
}

fn with_zq_mapped(text: &str) -> Harness {
    let mut engine = VimEngine::new();
    engine.map(
        MappingMode::Normal,
        &parse_keys_from_string("zq"),
        parse_keys_from_string("x"),
        MappingKind::NonRecursive,
        MappingFlags::default(),
    );
    Harness::with_engine(engine, text)
}

#[test]
fn a_press_seen_at_attach_never_breaks_a_mapping_or_the_sticky_column() {
    let mut h = with_zq_mapped(TEXT);
    h.place_caret(1, 1);
    // A script tab clicked: the attach runs with the button still down.
    h.attach_with_button_down();
    h.feed("zq");
    assert_eq!(h.line(1), "\tar alpha = 1", "the mapping ran");
    h.feed("$j");
    assert_eq!(h.caret(), (2, 20), "`$` kept its column");

    // The release went to the tab: the next entry closes the gesture.
    h.release_elsewhere();
    h.feed("0");
    assert_eq!(h.gesture(), PointerGesture::default());
    h.feed("zq");
    assert_eq!(h.line(2), "var beta = alpha + 2");
}

#[test]
fn keys_typed_while_the_button_is_held_keep_a_pending_mapping() {
    let mut h = with_zq_mapped(TEXT);
    h.place_caret(1, 1);
    h.press(1, 1);
    h.feed("zq");
    assert_eq!(h.line(1), "\tar alpha = 1");
    assert!(h.gesture().is_held(), "the button is still down");
    h.release(SelectionMode::Pointer);
    assert_eq!(h.gesture(), PointerGesture::default());
}

#[test]
fn a_caret_step_after_a_lost_release_is_godots_not_the_gestures() {
    let mut h = Harness::new(TEXT);
    h.attach_with_button_down();
    h.release_elsewhere();
    // Find selects in Normal: Godot's selection, not a drag into Visual.
    h.godot_select((2, 5), (2, 9));
    assert_eq!(h.mode(), Mode::Normal);
    assert_eq!(h.caret(), (2, 5));
}

#[test]
fn find_next_in_visual_makes_visual_the_match() {
    let mut h = Harness::new(TEXT);
    h.place_caret(1, 1);
    h.feed("vll");
    h.godot_select((2, 5), (2, 9));
    assert_eq!(h.mode(), Mode::Visual(VisualType::Char));
    assert_eq!(h.selection(), Some(((2, 5), (2, 9))));
    h.feed("d");
    assert_eq!(h.line(2), "\tvar  = alpha + 2");
}

#[test]
fn find_next_in_v_line_keeps_v_line_on_the_match() {
    let mut h = Harness::new(TEXT);
    h.place_caret(1, 1);
    h.feed("V");
    h.godot_select((2, 5), (2, 9));
    assert_eq!(h.mode(), Mode::Visual(VisualType::Line));
    h.feed("d");
    assert_eq!(h.text(), "func f():\n\tvar alpha = 1\n\tpass");
}

#[test]
fn moving_v_line_lines_up_carries_visual_with_them() {
    let mut h = Harness::new("\tvar a = 1\n\tvar b = 2\n\tvar c = 3\n\tvar d = 4");
    h.place_caret(2, 1);
    h.feed("Vj");
    assert_eq!(h.selection(), Some(((2, 0), (3, 10))));
    // Godot's Move Line Up: line 1 goes below the selection, which moves
    // up with its lines.
    h.godot_edit_notified(|m| {
        m.begin_complex_operation();
        m.remove_text(1, 0, 2, 0);
        m.insert_text("\n\tvar b = 2", 2, 10);
        TextEditorPort::select(
            m,
            crate::types::CharLineCol::new(1, 0),
            crate::types::CharLineCol::new(2, 10),
        );
        m.end_complex_operation();
    });
    assert_eq!(h.mode(), Mode::Visual(VisualType::Line));
    assert_eq!(h.selection(), Some(((1, 0), (2, 10))));
    h.feed("d");
    assert_eq!(h.text(), "\tvar a = 1\n\tvar b = 2");
}

#[test]
fn godot_echoing_a_backward_visual_changes_nothing() {
    let mut h = Harness::new(TEXT);
    h.place_caret(1, 5);
    h.feed("vhh");
    assert_eq!(h.selection(), Some(((1, 6), (1, 3))));
    h.caret_step(crate::controller::view::Route::Caret);
    assert_eq!(h.selection(), Some(((1, 6), (1, 3))));
    h.feed("d");
    assert_eq!(h.line(1), "\tvalpha = 1");
}

/// A drag to the bottom row keeps the view where it is: Vim drops
/// `'scrolloff'` while the mouse drags (`move.c` `cursor_correct`,
/// `mouse_dragging`). A key in the Visual mode it entered keeps the margin.
#[test]
fn a_drag_keeps_the_view_and_a_key_after_it_keeps_scrolloff() {
    let text: Vec<String> = (0..80).map(|i| format!("line {i}")).collect();
    let mut h = Harness::new(&text.join("\n"));
    h.godot_edit(|m| m.set_visible_line_count(20));
    h.set_scrolloff(5);
    h.press(3, 0);
    for line in 4..=19 {
        h.drag(line, 0, SelectionMode::Pointer);
        assert_eq!(h.editor().get_first_visible_line(), 0, "drag to {line}");
    }
    h.release(SelectionMode::Pointer);
    assert_eq!(h.editor().get_first_visible_line(), 0, "release");
    assert_eq!(h.mode(), Mode::Visual(VisualType::Char));
    // The head is on line 18, before the caret Godot left at (19, 0).
    h.feed("j");
    assert_eq!(h.editor().get_first_visible_line(), 5, "j after the drag");
}
