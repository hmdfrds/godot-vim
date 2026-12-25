//! Several cursors: each command runs at the carets Godot shows, in Visual on
//! the areas it shows, whatever the mouse did in between.

use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use vim_core::execution::VimEngine;
use vim_core::primitives::{Mode, VisualType};

use super::mock_host::Harness;
use super::mock_text_edit::CaretReading;
use crate::bridge::codec::LineIndex;
use crate::bridge::port::TextEditorPort;
use crate::controller::sync::SelectionMode;
use crate::controller::view::PointerEvent;

const ROWS: &str = "abcdef\nabcdef\nabcdef\nabcdef";

/// `lines` with the caret at `main`, then an Alt+click at each of `more`.
fn carets_at(text: &str, main: (i32, i32), more: &[(i32, i32)]) -> Harness {
    let mut h = harness(text);
    h.click(main.0, main.1);
    for &(line, col) in more {
        h.alt_click(line, col);
    }
    h
}

fn harness(text: &str) -> Harness {
    let mut engine = VimEngine::new();
    let _ = crate::config::source_text(&mut engine, "nnoremap Q lx\nnnoremap W vld");
    Harness::with_engine(engine, text)
}

fn carets(h: &Harness) -> Vec<(i32, i32)> {
    let shown = h.editor().carets_with_selection();
    shown.into_iter().map(|(l, c, _)| (l, c)).collect()
}

/// What must hold between two keys.
fn check(h: &Harness, after: &str) {
    let cursors = h.engine().state().multi_cursor().selections();
    let shown = h.editor().carets_with_selection();
    // Two carets on one spot are one, until the next command merges them.
    let mut spots = carets(h);
    spots.sort_unstable();
    if h.mode() == Mode::Normal {
        spots.dedup();
    }
    assert_eq!(spots.len(), cursors.len(), "{after}: carets and cursors");
    let text = h.text();
    let index = LineIndex::new(&text);
    match h.mode() {
        Mode::Normal => {
            assert!(shown.iter().all(|c| c.2.is_none()), "{after}: an area");
            if cursors.len() > 1 {
                let heads: Vec<_> = cursors
                    .iter()
                    .map(|range| index.byte_to_line_col(&text, range.head().get()))
                    .map(|at| (at.line, at.col))
                    .collect();
                assert_eq!(spots, heads, "{after}");
            }
            assert_eq!(h.kept_area(), None, "{after}");
        }
        Mode::Visual(_) => assert_eq!(
            h.kept_area().is_some(),
            cursors.len() == 1,
            "{after}: the area of one cursor"
        ),
        _ => {}
    }
}

#[test]
fn each_command_runs_at_every_caret_in_either_order() {
    let rows: [(&str, &str); 12] = [
        ("xx", "cdef"),
        ("lx", "acdef"),
        ("xux", "bcdef"),
        ("vlld", "def"),
        ("vlldx", "ef"),
        ("vlldu", "abcdef"),
        ("llvhd", "adef"),
        ("lvlohd", "def"),
        ("lvlcXY<Esc>", "aXYdef"),
        ("vlyP", "ababcdef"),
        ("viwd", ""),
        ("lixy<Esc>x", "axbcdef"),
    ];
    for (main, other) in [(0, 2), (2, 0)] {
        for (keys, want) in rows {
            let mut h = carets_at(ROWS, (main, 0), &[(other, 0)]);
            h.feed(keys);
            check(&h, keys);
            let want = format!("{want}\nabcdef\n{want}\nabcdef");
            assert_eq!(h.text(), want, "{keys} from row {main}");
            assert_eq!(h.editor().caret_count(), 2, "{keys} from row {main}");
        }
        let mut h = carets_at(ROWS, (main, 0), &[(other, 0)]);
        h.feed("Vd");
        assert_eq!(h.text(), "abcdef\nabcdef", "Vd from row {main}");
    }
}

#[test]
fn one_cursor_left_of_several_keeps_its_area() {
    let text = "one two three\nfour five\nsix seven\neight nine\nten";
    let rest = "four five\nsix seven\neight nine\nten";
    // Main caret, the other, keys, the text and the caret after them.
    let rows = [
        ((0, 0), (0, 4), "v$d", rest.to_owned(), (0, 0)),
        (
            (0, 0),
            (0, 4),
            "v$yP",
            format!("one two three\n{text}"),
            (0, 0),
        ),
        (
            (0, 4),
            (0, 6),
            "viwd",
            format!("one  three\n{rest}"),
            (0, 4),
        ),
        ((1, 0), (3, 0), "vggd", "ight nine\nten".to_owned(), (0, 0)),
        ((0, 0), (1, 0), "Vjd", "eight nine\nten".to_owned(), (0, 0)),
        ((0, 0), (1, 0), "Vjjd", "ten".to_owned(), (0, 0)),
        (
            (0, 0),
            (0, 4),
            "v$<Esc>x",
            format!("one two thre\n{rest}"),
            (0, 11),
        ),
    ];
    for (one, two, keys, want, caret) in rows {
        for (main, other) in [(one, two), (two, one)] {
            let mut h = carets_at(text, main, &[other]);
            h.feed(keys);
            check(&h, keys);
            assert_eq!(h.text(), want, "{keys} from {main:?}");
            assert_eq!(carets(&h), [caret], "{keys} from {main:?}");
        }
    }
}

#[test]
fn a_block_of_one_cursor_left_of_several_is_a_block() {
    for (main, other) in [((0, 0), (0, 2)), ((0, 2), (0, 0))] {
        let mut h = carets_at(ROWS, main, &[other]);
        h.feed("<C-v>j0");
        check(&h, "<C-v>j0");
        assert_eq!(h.mode(), Mode::Visual(VisualType::Block));
        assert_eq!(h.editor().caret_count(), 1);
        assert!(h.kept_area().is_some());
    }
}

#[test]
fn an_area_that_ends_on_an_empty_line_leaves_no_old_one() {
    let mut h = carets_at("abc\n\nabc\n\nabc", (0, 1), &[(2, 1)]);
    h.feed("vj");
    check(&h, "vj");
    let shown = h.editor().carets_with_selection();
    assert_eq!(
        shown,
        [(1, 0, Some((0, 1))), (3, 0, Some((2, 1)))],
        "from the anchor to the empty line"
    );
    h.feed("<Esc>v");
    let areas: Vec<_> = h.editor().carets_with_selection();
    assert_eq!(areas, [(1, 0, None), (3, 0, None)], "nothing to draw there");
}

#[test]
fn several_cursors_keep_no_area_of_one() {
    let mut h = harness("foo foo foo\nfoo");
    h.feed("vgb");
    check(&h, "vgb");
}

#[test]
fn an_alt_click_in_visual_leaves_it_with_no_area() {
    for keys in ["vl", "V", "<C-v>jl"] {
        for (main, other) in [((0, 0), (2, 0)), ((2, 0), (0, 0))] {
            let mut h = carets_at(ROWS, main, &[]);
            h.feed(keys);
            h.alt_click(other.0, other.1);
            check(&h, keys);
            assert_eq!(h.mode(), Mode::Normal, "{keys}");
            assert_eq!(h.editor().caret_count(), 2, "{keys}");
        }
    }
}

#[test]
fn the_cursors_are_counted_at_the_click() {
    let mut h = carets_at(ROWS, (2, 0), &[(0, 0)]);
    assert_eq!(h.engine().state().multi_cursor().selections().len(), 2);
    assert_eq!(carets(&h), [(2, 0), (0, 0)], "Godot's order stays");
    h.click(3, 1);
    assert_eq!(h.engine().state().multi_cursor().selections().len(), 1);
}

#[test]
fn a_drag_after_several_carets_selects_for_one() {
    let mut h = carets_at(ROWS, (0, 0), &[(1, 0)]);
    h.feed("x");
    h.press(3, 1);
    h.drag(3, 4, SelectionMode::Pointer);
    h.release(SelectionMode::Pointer);
    check(&h, "the drag");
    h.feed("d");
    assert_eq!(h.text(), "bcdef\nbcdef\nabcdef\naef");
}

/// The press's `caret_changed` has not run when the motion comes.
#[test]
fn a_drag_in_the_frame_of_its_press_selects_for_one() {
    let mut h = carets_at(ROWS, (0, 0), &[(1, 0)]);
    h.feed("x");
    h.pointer(PointerEvent::Press, SelectionMode::None);
    let editor = h.editor_mut();
    TextEditorPort::remove_secondary_carets(editor);
    TextEditorPort::set_caret_line(editor, 3);
    h.pointer(PointerEvent::Motion, SelectionMode::Pointer);
    h.godot_select((3, 1), (3, 4));
    h.release(SelectionMode::Pointer);
    check(&h, "the drag");
    assert_eq!(h.editor().caret_count(), 1);
    h.feed("d");
    assert_eq!(h.text(), "bcdef\nbcdef\nabcdef\naef");
}

#[test]
fn the_primary_cursor_outlasts_clicks_on_other_carets() {
    let mut h = carets_at(ROWS, (2, 0), &[(0, 0)]);
    h.feed("x");
    let primary = |h: &Harness| {
        let cursors = h.engine().state().multi_cursor().selections();
        cursors.primary().head().get()
    };
    let row_2 = primary(&h);
    assert_eq!(row_2, "bcdef\nabcdef\n".len());
    for _ in 0..2 {
        h.alt_click(3, 0);
        assert_eq!(primary(&h), row_2);
    }
}

#[test]
fn godots_selection_over_several_areas_is_the_area() {
    let mut h = carets_at(ROWS, (0, 0), &[(1, 0)]);
    h.feed("vl");
    TextEditorPort::remove_secondary_carets(h.editor_mut());
    h.godot_select((2, 1), (2, 3));
    check(&h, "Godot's selection");
    h.feed("d");
    assert_eq!(h.text(), "abcdef\nabcdef\nadef\nabcdef");
}

#[test]
fn a_click_in_insert_with_several_carets_types_at_the_one_shown() {
    let mut h = carets_at(ROWS, (0, 0), &[(1, 0)]);
    h.feed("iA");
    h.click(3, 2);
    h.feed("B<Esc>");
    check(&h, "the click");
    assert_eq!(h.text(), "Aabcdef\nAabcdef\nabcdef\nabBcdef");
}

#[test]
fn an_alt_click_in_insert_types_at_the_new_caret_too() {
    for (main, other) in [(0, 2), (2, 0)] {
        let mut h = carets_at(ROWS, (main, 0), &[]);
        h.feed("i");
        h.alt_click(other, 0);
        h.feed("A<Esc>");
        check(&h, "the Alt+click");
        assert_eq!(h.text(), "Aabcdef\nabcdef\nAabcdef\nabcdef");
    }
}

/// Godot's own commands: a caret below, the next occurrence, a skipped one.
#[test]
fn godots_caret_commands_are_followed() {
    let mut h = harness(ROWS);
    h.feed("x");
    h.editor_mut().add_caret(1, 0);
    h.feed("x");
    h.editor_mut().add_caret(2, 0);
    h.feed("x");
    assert_eq!(h.text(), "def\ncdef\nbcdef\nabcdef");
    h.editor_mut().remove_caret(1);
    h.editor_mut().add_caret(3, 0);
    h.feed("x");
    check(&h, "skip an occurrence");
    assert_eq!(h.text(), "ef\ncdef\ncdef\nbcdef");
}

#[test]
fn undo_leaves_the_carets_the_next_key_runs_at() {
    let mut h = carets_at(ROWS, (2, 0), &[(0, 0)]);
    h.feed("xu");
    check(&h, "u");
    assert_eq!(h.text(), ROWS);
    h.feed("x");
    assert_eq!(h.text(), "bcdef\nabcdef\nbcdef\nabcdef");
    h.godot_undo();
    let shown = carets(&h);
    assert_eq!(shown.len(), 1);
    h.feed("x");
    check(&h, "Godot's undo");
    assert_eq!(h.text().len(), ROWS.len() - 1, "one x at {shown:?}");
}

/// The carets are again where the last command at several left them, and the
/// engine has one cursor since.
#[test]
fn a_caret_put_back_after_the_engine_lost_it_counts() {
    let lose: [fn(&mut Harness); 2] = [Harness::godot_undo, Harness::recover_from_panic];
    for lose in lose {
        let mut h = carets_at("abc\n\nabc", (0, 0), &[(1, 0)]);
        h.feed("x");
        lose(&mut h);
        assert_eq!(carets(&h)[0], (0, 0));
        h.alt_click(1, 0);
        h.feed("iZ<Esc>");
        check(&h, "the caret put back");
        assert!(h.text().contains("\nZ\n"), "{:?}", h.text());
    }
}

#[test]
fn an_edit_of_godots_leaves_one_cursor() {
    let mut h = carets_at(ROWS, (0, 0), &[(1, 0)]);
    h.feed("x");
    h.godot_edit_notified(|e| e.insert_text("ZZ", 3, 0));
    h.feed("x");
    check(&h, "Godot's edit");
    assert_eq!(h.text(), "cdef\nbcdef\nabcdef\nZZabcdef");
}

#[test]
fn a_caret_past_the_end_of_its_line_is_on_the_last_character() {
    let mut h = carets_at(ROWS, (0, 6), &[(2, 6)]);
    assert_eq!(carets(&h), [(0, 5), (2, 5)]);
    h.feed("x");
    check(&h, "x");
    assert_eq!(h.text(), "abcde\nabcdef\nabcde\nabcdef");
}

#[test]
fn the_cursor_left_of_several_is_where_the_motion_put_it() {
    let mut h = carets_at(ROWS, (0, 3), &[(0, 1)]);
    h.feed("0");
    check(&h, "0");
    assert_eq!(carets(&h), [(0, 0)]);
}

#[test]
fn godots_added_carets_and_its_undo_count_at_once() {
    let count = |h: &Harness| h.engine().state().multi_cursor().selections().len();
    let mut h = carets_at(ROWS, (0, 0), &[]);
    h.godot_add_caret(1, 0);
    assert_eq!(count(&h), 2);
    h.feed("x");
    h.godot_undo();
    assert_eq!((count(&h), h.editor().caret_count()), (1, 1));
}

#[test]
fn leaving_the_buffer_keeps_the_carets_and_their_order() {
    let mut h = carets_at(ROWS, (2, 0), &[(0, 0)]);
    h.feed("vl");
    h.detach_like();
    check(&h, "the detach");
    h.attach_pull();
    let shown = carets(&h);
    h.feed("x");
    let mut lines: Vec<String> = ROWS.lines().map(str::to_owned).collect();
    for (line, col) in shown {
        lines[line as usize].remove(col as usize);
    }
    assert_eq!(h.text(), lines.join("\n"));
}

/// One caret: a key costs one read of the carets' number, none of the text.
#[test]
fn one_cursor_reads_no_text() {
    let mut h = harness(ROWS);
    h.feed("l");
    let before = crate::controller::perf::counts().text_reads;
    h.feed("lhvl<Esc>");
    assert_eq!(crate::controller::perf::counts().text_reads, before);
}

// ── Random sequences ────────────────────────────────────────────────────

const RANDOM_TEXT: &str = "abcdef\nghi\n\njk lm no\npqréstu\nvwxyz";

#[derive(Clone, Debug)]
enum Step {
    Keys(&'static str),
    Click(i32, usize),
    AltClick(i32, usize),
    AddCaret(i32, usize),
    GodotUndo,
}

fn step() -> impl Strategy<Value = Step> {
    let keys = prop::sample::select(vec![
        "x", "x", "x", "~", "~", "iXY<Esc>", "h", "j", "k", "l", "l", "0", "$", "gg", "w", "u",
        "u", "<C-r>", "v", "v", "V", "<C-v>", "o", "d", "d", "y", "P", "<Esc>", "Q", "W", "@q",
    ]);
    prop_oneof![
        8 => keys.prop_map(Step::Keys),
        1 => (0..6, 0..8_usize).prop_map(|(line, col)| Step::Click(line, col)),
        4 => (0..6, 0..8_usize).prop_map(|(line, col)| Step::AltClick(line, col)),
        1 => (0..6, 0..8_usize).prop_map(|(line, col)| Step::AddCaret(line, col)),
        1 => Just(Step::GodotUndo),
    ]
}

type Lines = Vec<Vec<char>>;

fn lines_of(text: &str) -> Lines {
    text.split('\n').map(|l| l.chars().collect()).collect()
}

fn text_of(lines: &Lines) -> String {
    let lines: Vec<String> = lines.iter().map(|l| l.iter().collect()).collect();
    lines.join("\n")
}

#[test]
fn carets_past_a_longer_character() {
    for (keys, want) in [("x", "éc\néc"), ("vhd", "c\nc"), ("~", "éBc\néBc")] {
        let mut h = carets_at("ébc\nébc", (1, 1), &[(0, 1)]);
        h.feed(keys);
        check(&h, keys);
        assert_eq!(h.text(), want, "{keys}");
    }
}

/// `keys` made by hand at each caret shown; `None` where Vim's result needs
/// more than the carets.
fn by_hand(mode: Mode, keys: &str, text: &str, shown: &[CaretReading]) -> Option<String> {
    let mut lines = lines_of(text);
    let mut at: Vec<(usize, usize)> = shown
        .iter()
        .map(|&(l, c, _)| (l as usize, c as usize))
        .collect();
    at.sort_unstable_by(|a, b| b.cmp(a));
    at.dedup();
    match (mode, keys) {
        (Mode::Normal, "Q" | "@q") => {
            for (line, col) in &mut at {
                *col = (*col + 1).min(lines[*line].len().saturating_sub(1));
            }
            at.dedup();
            by_hand(
                mode,
                "x",
                text,
                &at.iter()
                    .map(|&(l, c)| (l as i32, c as i32, None))
                    .collect::<Vec<_>>(),
            )
        }
        (Mode::Normal, "x" | "~" | "iXY<Esc>") => {
            for (line, col) in at {
                let line = &mut lines[line];
                match keys {
                    "iXY<Esc>" => drop(line.splice(col..col, ['X', 'Y'])),
                    _ if col >= line.len() => {}
                    "x" => drop(line.remove(col)),
                    _ => {
                        let c = line[col];
                        let other: Vec<char> = if c.is_lowercase() {
                            c.to_uppercase().collect()
                        } else {
                            c.to_lowercase().collect()
                        };
                        line.splice(col..=col, other);
                    }
                }
            }
            Some(text_of(&lines))
        }
        (Mode::Visual(VisualType::Line), "d") => {
            let mut gone = vec![false; lines.len()];
            for &(line, _, origin) in shown {
                let origin = origin.map_or(line, |o| o.0);
                for l in line.min(origin)..=line.max(origin) {
                    gone[l as usize] = true;
                }
            }
            let mut gone = gone.into_iter();
            lines.retain(|_| !gone.next().unwrap_or(false));
            Some(text_of(&lines))
        }
        (Mode::Visual(VisualType::Char), "d") => {
            let index = LineIndex::new(text);
            let mut text = text.to_owned();
            let mut areas: Vec<(usize, usize)> = Vec::new();
            for &(line, col, origin) in shown {
                // An area to the end of a line may hold the line break too,
                // which Godot cannot draw.
                let (from, to) = (origin?.min((line, col)), origin?.max((line, col)));
                if to.1 as usize == lines[to.0 as usize].len() {
                    return None;
                }
                let byte = |(l, c)| index.line_col_to_byte(&text, l, c);
                areas.push((byte(from), byte(to)));
            }
            areas.sort_unstable();
            for (from, to) in areas.into_iter().rev() {
                text.replace_range(from..to, "");
            }
            Some(text)
        }
        _ => None,
    }
}

fn run(steps: &[Step]) {
    let mut h = harness(RANDOM_TEXT);
    h.feed("qqlxqu0");
    let mut to_line_end = false;
    let mut before_change: Option<String> = None;
    let mut before_undo: Option<String> = None;
    for (i, step) in steps.iter().enumerate() {
        let label = format!("step {i} of {steps:?}");
        let (mode, text) = (h.mode(), h.text());
        let on_text = |line: i32, col: usize| {
            let lines = lines_of(&text);
            let line = (line as usize).min(lines.len() - 1);
            (
                line as i32,
                col.min(lines[line].len().saturating_sub(1)) as i32,
            )
        };
        match step {
            Step::Click(line, col) => {
                let at = on_text(*line, *col);
                h.click(at.0, *col as i32);
                assert_eq!(carets(&h), [at], "{label}");
            }
            Step::AltClick(line, col) => {
                h.alt_click(on_text(*line, *col).0, *col as i32);
                let lines = lines_of(&h.text());
                for (line, col) in carets(&h) {
                    let len = lines[line as usize].len() as i32;
                    assert!(col < len.max(1), "{label}: ({line}, {col})");
                }
            }
            // Its area in Visual is Godot's to choose.
            Step::AddCaret(..) if mode != Mode::Normal => {}
            Step::AddCaret(line, col) => {
                let (line, col) = on_text(*line, *col);
                // vim-core leaves some on a line break (`<C-v>d` at its end).
                let on_break = |&(l, c): &(i32, i32)| {
                    let len = lines_of(&text)[l as usize].len() as i32;
                    c > 0 && c >= len
                };
                let shown = carets(&h);
                if !shown.contains(&(line, col)) && !shown.iter().any(on_break) {
                    h.godot_add_caret(line, col);
                }
            }
            Step::GodotUndo => {
                h.godot_undo();
                (before_change, before_undo) = (None, None);
            }
            // They wait for a motion there, or open a line.
            Step::Keys("d" | "y" | "o") if mode == Mode::Normal => {}
            Step::Keys(keys) => {
                let shown = h.editor().carets_with_selection();
                let want = by_hand(mode, keys, &text, &shown).filter(|_| !to_line_end);
                h.feed(keys);
                if let Some(want) = want {
                    assert_eq!(h.text(), want, "{label}: {keys} at {shown:?} of {text:?}");
                }
                match *keys {
                    "$" => to_line_end = mode != Mode::Normal,
                    "o" | "j" | "k" => {}
                    _ => to_line_end = false,
                }
                if *keys == "u" && mode == Mode::Normal {
                    before_undo = before_change.take().map(|want| {
                        assert_eq!(h.text(), want, "{label}: u");
                        text.clone()
                    });
                } else if *keys == "<C-r>" && mode == Mode::Normal {
                    if let Some(want) = before_undo.take() {
                        assert_eq!(h.text(), want, "{label}: redo");
                        before_change = Some(text.clone());
                    }
                } else if h.text() != text {
                    (before_change, before_undo) = (Some(text.clone()), None);
                } else if mode != Mode::Normal || *keys == "~" {
                    // A case change that changes no letter is an undo step.
                    (before_change, before_undo) = (None, None);
                }
            }
        }
        check(&h, &label);
    }
}

#[test]
fn random_clicks_and_keys_run_at_the_carets_shown() {
    let config = Config {
        cases: 3000,
        failure_persistence: None,
        ..Config::default()
    };
    let rng = proptest::test_runner::TestRng::deterministic_rng(config.rng_algorithm);
    TestRunner::new_with_rng(config, rng)
        .run(&prop::collection::vec(step(), 1..14), |steps| {
            run(&steps);
            Ok(())
        })
        .unwrap();
}
