//! Regression tests for bugs users reported, one section per issue. Keys go
//! through the real engine and the real dispatch (`MockHost`), so each test
//! fails if either side brings its bug back.

use super::mock_host::{Harness, GODOT_PAIRS, SHADER_PAIRS};
use crate::bridge::codec::LineIndex;
use crate::bridge::port::{FoldCapable, TextEditorPort};
use crate::testing::MockTextEdit;
use vim_core::primitives::{Mode, VisualType};

// ── #40: a Visual-block change is one undo step ─────────────────────────────
// vim-core closed the undo group after the block delete (fixed in v0.7.0).

const ISSUE_40_BUFFER: &str = "func _ready() -> void:\n\
    \tprint(\"This is some code.\")\n\
    \tprint(\"This is also a line of code.\")\n\
    \tprint(\"And one more for good measure.\")";

/// The issue's steps: `print` on three lines, selected from its first letter.
fn issue_40_block_on_print() -> Harness {
    let mut h = Harness::new(ISSUE_40_BUFFER);
    h.place_caret(1, 1);
    h.feed("<C-v>lllljj");
    assert_eq!(h.mode(), Mode::Visual(VisualType::Block));
    h
}

fn assert_issue_40_changed(h: &Harness, word: &str) {
    for (line, rest) in [
        (1, "(\"This is some code.\")"),
        (2, "(\"This is also a line of code.\")"),
        (3, "(\"And one more for good measure.\")"),
    ] {
        assert_eq!(h.line(line), format!("\t{word}{rest}"), "line {line}");
    }
}

#[test]
fn issue_40_block_change_undoes_in_one_step() {
    let mut h = issue_40_block_on_print();
    h.feed("cchange<Esc>");
    assert_issue_40_changed(&h, "change");

    h.feed("u");
    assert_eq!(h.text(), ISSUE_40_BUFFER, "one u restores every line");
    assert_eq!(h.caret(), (1, 1), "u puts the cursor at the block's corner");

    h.feed("<C-r>");
    assert_issue_40_changed(&h, "change");
    assert_eq!(h.orphaned_undo_groups(), 0);
}

#[test]
fn issue_40_backspace_inside_the_block_change_is_part_of_the_step() {
    let mut h = issue_40_block_on_print();
    h.feed("cchanx<BS>ge<Esc>");
    assert_issue_40_changed(&h, "change");

    h.feed("u");
    assert_eq!(h.text(), ISSUE_40_BUFFER);
    assert_eq!(h.orphaned_undo_groups(), 0);
}

#[test]
fn issue_40_block_substitute_undoes_in_one_step() {
    let mut h = issue_40_block_on_print();
    h.feed("sshow<Esc>");
    assert_issue_40_changed(&h, "show");

    h.feed("u");
    assert_eq!(h.text(), ISSUE_40_BUFFER);
    h.feed("<C-r>");
    assert_issue_40_changed(&h, "show");
    assert_eq!(h.orphaned_undo_groups(), 0);
}

// ── #13: the caret jumped after completion, brackets and re-entering Insert ──
// Four symptoms of a refactor in 0.8.18 (likely the column codec).

/// What `CodeEdit::confirm_code_completion(false)` does for `option` when the
/// caret ends `base` on `line`: replace the base, caret after the option.
fn confirm(line: i32, base: &str, option: &str) -> impl FnOnce(&mut MockTextEdit) {
    let base_chars = base.chars().count() as i32;
    let option_chars = option.chars().count() as i32;
    let option = option.to_owned();
    move |editor| {
        let end = editor.get_caret_column();
        let start = end - base_chars;
        editor.remove_text(line, start, line, end);
        editor.insert_text(&option, line, start);
        editor.set_caret_line(line);
        editor.set_caret_column(start + option_chars);
    }
}

#[test]
fn issue_13_typing_after_an_accepted_completion_continues_after_the_word() {
    let mut h = Harness::new("func _ready() -> void:\n\tvar p = .x");
    h.place_caret(1, 9);
    h.feed("ipos");
    h.accept_completion(confirm(1, "pos", "position"));
    assert_eq!(h.line(1), "\tvar p = position.x");
    assert_eq!(h.caret(), (1, 17));

    h.feed("2");
    assert_eq!(h.line(1), "\tvar p = position2.x");
    assert_eq!(h.caret(), (1, 18));
    h.feed("<Esc>");
    assert_eq!(h.caret(), (1, 17), "Esc rests on the last typed character");
}

#[test]
fn issue_13_entering_insert_mid_line_does_not_move_the_caret_forward() {
    let mut h = Harness::new("func _ready() -> void:\n\tprint(value)");
    h.place_caret(1, 3);
    h.feed("i");
    assert_eq!(h.caret(), (1, 3), "i inserts before the cursor character");
    h.feed("X<Esc>");
    assert_eq!(h.line(1), "\tprXint(value)");
    assert_eq!(h.caret(), (1, 3));

    h.feed("a");
    assert_eq!(h.caret(), (1, 4), "a inserts after the cursor character");
    h.feed("Y<Esc>");
    assert_eq!(h.line(1), "\tprXYint(value)");

    // Back into the statement from its end, as the report describes.
    h.feed("$b");
    assert_eq!(h.caret(), (1, 9));
    h.feed("iZ<Esc>");
    assert_eq!(h.line(1), "\tprXYint(Zvalue)");
    assert_eq!(h.caret(), (1, 9));
}

#[test]
fn issue_13_new_lines_and_changes_land_where_the_cursor_is() {
    let mut h = Harness::new("func _ready() -> void:\n\tprint(value)");
    h.place_caret(1, 7);
    h.feed("cwamount<Esc>");
    assert_eq!(h.line(1), "\tprint(amount)");

    h.feed("0fprP");
    assert_eq!(h.line(1), "\tPrint(amount)");

    // Indent comes from the host's indent provider, which MockHost leaves
    // out, so only where the text goes is checked.
    h.feed("otwo<Esc>");
    assert_eq!(h.line(2).trim_start(), "two");
    assert_eq!(h.caret(), (2, h.line(2).chars().count() as i32 - 1));

    h.feed("hi<CR><Esc>");
    assert_eq!(h.line(2).trim_start(), "t");
    assert_eq!(h.line(3).trim_start(), "wo", "Enter splits at the caret");
    assert_eq!(h.mode(), Mode::Normal);
}

#[test]
fn issue_13_typing_after_an_auto_closed_bracket_stays_inside_it() {
    let mut h = Harness::with_auto_pairs("func _ready() -> void:\n\tpass", GODOT_PAIRS);
    h.place_caret(1, 4);
    h.feed("A");

    h.feed("(");
    assert_eq!(h.line(1), "\tpass()");
    assert_eq!(h.caret(), (1, 6), "between the pair");
    h.feed("x");
    assert_eq!(h.line(1), "\tpass(x)");
    assert_eq!(h.caret(), (1, 7));
    h.feed(")");
    assert_eq!(h.line(1), "\tpass(x)", "the closer is typed over");
    assert_eq!(h.caret(), (1, 8));

    h.feed("\"");
    assert_eq!(h.line(1), "\tpass(x)\"\"");
    h.feed("y\"");
    assert_eq!(h.line(1), "\tpass(x)\"y\"");
    assert_eq!(h.caret(), (1, 11));
}

// ── #34: typing after an accepted completion went to the old caret ───────────
// 1.4.1 dropped reconciling Godot's own edits; 1.4.2 (c73fd0a) restored it.

/// Godot accepting `print` for `pri`: `print(`, then its auto-brace closer.
fn accept_print(editor: &mut MockTextEdit) {
    editor.remove_text(1, 1, 1, 4);
    editor.insert_text("print()", 1, 1);
    editor.set_caret_line(1);
    editor.set_caret_column(7);
}

/// How Godot's completion edit reaches the engine.
#[derive(Clone, Copy, Debug)]
enum Route {
    /// Tab or Enter on a chosen row, through the completion overlay.
    Overlay,
    /// Godot accepted it (a click on a row); `text_changed` reports it.
    TextChanged,
    /// The next key arrives before the deferred `text_changed`.
    NextKey,
}

fn pri_accepted(route: Route) -> Harness {
    let mut h = Harness::new("func _ready() -> void:\n\t");
    h.place_caret(1, 1);
    h.feed("apri");
    assert_eq!(h.line(1), "\tpri");
    match route {
        Route::Overlay => h.accept_completion(accept_print),
        Route::TextChanged => h.godot_edit_notified(accept_print),
        Route::NextKey => h.godot_edit(accept_print),
    }
    h
}

#[test]
fn issue_34_typing_after_an_accepted_completion_lands_at_godots_caret() {
    for route in [Route::Overlay, Route::TextChanged, Route::NextKey] {
        let mut h = pri_accepted(route);
        h.feed("x");
        assert_eq!(h.line(1), "\tprint(x)", "{route:?}");
        assert_eq!(h.caret(), (1, 8), "{route:?}");
        h.feed("y<Esc>");
        assert_eq!(h.line(1), "\tprint(xy)", "{route:?}");
        assert_eq!(h.caret(), (1, 8), "{route:?}");
        assert_eq!(h.mode(), Mode::Normal, "{route:?}");
    }
}

#[test]
fn undo_takes_a_reported_completion_with_its_insert_session() {
    for route in [Route::Overlay, Route::TextChanged, Route::NextKey] {
        let mut h = pri_accepted(route);
        h.feed("x<Esc>u");
        assert_eq!(h.line(1), "\t", "{route:?}");
        h.feed("<C-r>");
        assert_eq!(h.line(1), "\tprint(x)", "{route:?}");
        assert_eq!(h.orphaned_undo_groups(), 0, "{route:?}");
        assert_eq!(h.drift_nodes(), 0, "{route:?}");
    }
}

// ── #20: Enter between braces doubled the closer ────────────────────────────
// vim-core and godot-vim's own pairing both paired `{`.

const SHADER_BUFFER: &str = "shader_type canvas_item;\n";

#[test]
fn issue_20_enter_between_braces_keeps_one_closer() {
    for (editor, pairs) in [("script", GODOT_PAIRS), ("shader", SHADER_PAIRS)] {
        let mut h = Harness::with_auto_pairs(SHADER_BUFFER, pairs);
        h.place_caret(1, 0);
        h.feed("ivoid f() {");
        assert_eq!(h.line(1), "void f() {}", "{editor}");

        h.feed("<CR>");
        let text = h.text();
        assert_eq!(h.line(1), "void f() {", "{editor}");
        assert_eq!(text.matches('}').count(), 1, "{editor}: {text:?}");
        let (line, col) = h.caret();
        let caret = LineIndex::new(&text).line_col_to_byte(&text, line, col);
        assert!(
            text[caret..].contains('}'),
            "{editor}: no closer after the caret: {text:?}"
        );
    }
}

#[test]
fn issue_20_replayed_enter_between_braces_keeps_one_closer() {
    for (editor, pairs) in [("script", GODOT_PAIRS), ("shader", SHADER_PAIRS)] {
        let mut h = Harness::with_auto_pairs(SHADER_BUFFER, pairs);
        h.place_caret(1, 0);
        h.feed("qqovoid f() {<CR>x<Esc>q");
        let recorded = [h.line(2), h.line(3)];
        assert_eq!(h.text().matches('}').count(), 1, "{editor}: {:?}", h.text());

        h.feed("G@q");
        assert_eq!([h.line(4), h.line(5)], recorded, "{editor}: {:?}", h.text());
        assert_eq!(h.text().matches('}').count(), 2, "{editor}: {:?}", h.text());
    }
}

// ── #105: the view jumped past a closed fold ────────────────────────────────
// scrolloff, zt and ScrollTo gave Godot lines where it scrolls by rows.

/// 80 numbered lines in a 20-row view, `zc` folding lines 11 to 22 under
/// line 10, the caret back on line 0.
fn issue_105_folded() -> Harness {
    let text: Vec<String> = (0..80).map(|i| format!("line {i}")).collect();
    let mut h = Harness::new(&text.join("\n"));
    h.godot_edit(|m| {
        m.set_visible_line_count(20);
        m.add_fold_region(10, 22);
    });
    h.place_caret(10, 0);
    h.feed("zc");
    h.place_caret(0, 0);
    h
}

/// The top row and the caret's row.
fn issue_105_rows(h: &Harness) -> (i32, i32) {
    let m = h.editor();
    let caret = m.get_scroll_pos_for_line(m.get_caret_line(), m.get_caret_wrap_index());
    (m.get_v_scroll() as i32, caret as i32)
}

#[test]
fn issue_105_j_moves_the_view_a_row_at_a_time_past_a_fold() {
    let mut h = issue_105_folded();
    h.set_scrolloff(5);
    let (mut top, _) = issue_105_rows(&h);
    for _ in 0..60 {
        h.feed("j");
        let (now, caret) = issue_105_rows(&h);
        assert!(
            (0..=1).contains(&(now - top)),
            "caret {:?}: top row {top} to {now}",
            h.caret()
        );
        assert!((5..=14).contains(&(caret - now)) || caret < 5);
        top = now;
    }
    assert_eq!(h.caret(), (72, 0));
    assert_eq!(h.editor().get_first_visible_line(), 58);
}

#[test]
fn issue_105_ctrl_e_steps_over_a_fold_header() {
    let mut h = issue_105_folded();
    h.feed("10<C-e>");
    assert_eq!(h.editor().get_first_visible_line(), 10);
    h.feed("<C-e>");
    assert_eq!(h.editor().get_first_visible_line(), 23);
    h.feed("<C-y>");
    assert_eq!(h.editor().get_first_visible_line(), 10);
}

#[test]
fn issue_105_l_goes_to_the_bottom_row_below_a_fold() {
    let mut h = issue_105_folded();
    h.set_scrolloff(0);
    h.feed("L");
    assert_eq!(h.caret(), (31, 0));
}

/// `L` stops `scrolloff` rows above the bottom row (Vim `move.c`
/// `cursor_correct`), counting rows below the fold.
#[test]
fn issue_105_l_keeps_scrolloff_below_a_fold() {
    let mut h = issue_105_folded();
    h.set_scrolloff(5);
    h.feed("L");
    assert_eq!(h.caret(), (26, 0));
}

/// `foo` on line 6, inside a closed `#region` from line 3 to 8.
fn fold_with_match() -> Harness {
    let text = "extends Node\nvar a := 1\n\n#region R\nvar b := 2\nvar c := 3\n\
                var foo := 4\nvar d := 5\n#endregion\nvar e := 6\nvar f := 7";
    let mut h = Harness::new(text);
    h.godot_edit(|m| m.add_fold_region(3, 8));
    h.place_caret(3, 0);
    h.feed("zc");
    h.place_caret(0, 0);
    assert!(h.editor().is_line_folded(3));
    h
}

/// A search into a closed fold opens it when the key ends, and the caret
/// stays on the match (Vim `normal.c` `normal_search`, `foldOpenCursor`).
#[test]
fn search_into_a_closed_fold_opens_it_at_the_match() {
    let mut h = fold_with_match();
    h.feed("/foo<CR>");
    assert_eq!(h.caret(), (6, 4));
    assert!(!h.editor().is_line_folded(3));
}

/// The match stays the caret for the rest of the mapping, so `x` deletes
/// at it, and the fold opens when the mapping ends. Vim would leave the fold
/// closed: `'foldopen'` skips commands inside a mapping.
#[test]
fn mapped_search_into_a_closed_fold_keeps_the_match_until_the_key_ends() {
    let mut h = fold_with_match();
    h.source_between_entries("nnoremap Q /foo<CR>x");
    h.feed("Q");
    assert_eq!(h.line(6), "var oo := 4");
    assert_eq!(h.caret(), (6, 4));
    assert!(!h.editor().is_line_folded(3));
}

/// A mapping that `'timeoutlen'` resolves ends the key the same way: the
/// fold opens at the match.
#[test]
fn mapping_resolved_by_timeout_opens_the_fold_at_the_match() {
    let mut h = fold_with_match();
    h.source_between_entries("nnoremap Q /foo<CR>\nnnoremap QQ x");
    h.feed("Q");
    h.timeout();
    assert_eq!(h.caret(), (6, 4));
    assert!(!h.editor().is_line_folded(3));
    h.feed("x");
    assert_eq!(h.line(6), "var oo := 4");
}

/// A mapped `n` gets past each match in a closed fold.
#[test]
fn mapped_n_reaches_each_match_in_a_closed_fold() {
    let text = "foo\n#region R\nfoo 1\nfoo 2\nfoo 3\n#endregion\nend";
    let mut h = Harness::new(text);
    h.godot_edit(|m| m.add_fold_region(1, 5));
    h.place_caret(1, 0);
    h.feed("zc");
    h.place_caret(6, 0);
    h.source_between_entries("nnoremap n nzz");
    h.feed("/foo<CR>");
    assert_eq!(h.caret(), (0, 0));
    assert!(h.editor().is_line_folded(1));
    let mut seen = Vec::new();
    for _ in 0..3 {
        h.feed("n");
        seen.push(h.caret());
    }
    assert_eq!(seen, [(2, 0), (3, 0), (4, 0)]);
}

/// A closed `#region` from line 6 to the last line, with or without a
/// final newline.
fn fold_at_end(final_newline: bool) -> Harness {
    let mut text = String::from(
        "var a := 0\nvar b := 1\nvar c := 2\nvar d := 3\nvar e := 4\nvar f := 5\n\
         #region E\nvar g := 7\nvar h := 8\n#endregion",
    );
    if final_newline {
        text.push('\n');
    }
    let mut h = Harness::new(&text);
    h.godot_edit(|m| m.add_fold_region(6, 9));
    h.place_caret(6, 0);
    h.feed("zc");
    h.place_caret(0, 0);
    assert!(h.editor().is_line_folded(6));
    h
}

/// `G` into a fold that ends on the last line opens it, so `x` and `i`
/// edit text the user sees.
#[test]
fn g_into_a_fold_at_the_end_opens_it() {
    let mut h = fold_at_end(false);
    h.feed("G");
    assert_eq!(h.caret(), (9, 0));
    assert!(!h.editor().is_line_folded(6));
    h.feed("x");
    assert_eq!(h.line(9), "endregion");
    let mut h = fold_at_end(false);
    h.feed("GiQ<Esc>");
    assert_eq!(h.line(9), "Q#endregion");
    assert!(!h.editor().is_line_folded(6));
}

/// `j` and `+` on the header of a fold that runs to the last line stay on
/// the header and leave the fold closed: Vim moves into the fold and shows
/// the cursor on it. With a final newline `j` goes to the empty last line.
#[test]
fn j_on_the_header_of_a_fold_at_the_end_stays_on_the_header() {
    let mut h = fold_at_end(false);
    h.place_caret(6, 3);
    h.feed("j");
    assert_eq!(h.caret(), (6, 3));
    assert!(h.editor().is_line_folded(6));
    h.feed("+");
    assert_eq!(h.caret(), (6, 0));
    assert!(h.editor().is_line_folded(6));
    let mut h = fold_at_end(true);
    h.place_caret(6, 3);
    h.feed("j");
    assert_eq!(h.caret(), (10, 0));
    assert!(h.editor().is_line_folded(6));
}

/// After `j`, `+` or `G` from the header of a fold at the end, vim-core's
/// cursor is Godot's caret on the header, as Vim's `foldAdjustCursor` puts
/// its cursor on the fold's first line: `x` and `i` edit the header and `dd`
/// deletes the header line alone, since the header is outside the lines
/// Godot hides (`FoldProvider::enclosing_fold`). `u` restores each.
#[test]
fn edits_after_a_move_to_the_header_of_a_fold_at_the_end_act_on_the_header() {
    let text = fold_at_end(false).editor().get_text();
    for (motion, col) in [("j", 3), ("+", 0), ("G", 3)] {
        for (keys, header) in [
            ("x", if col == 0 { "region E" } else { "#reion E" }),
            (
                "iQ<Esc>",
                if col == 0 { "Q#region E" } else { "#reQgion E" },
            ),
            ("dd", "var g := 7"),
        ] {
            let mut h = fold_at_end(false);
            h.place_caret(6, 3);
            h.feed(motion);
            assert_eq!(h.caret(), (6, col), "{motion}");
            assert_eq!(h.engine_cursor(), h.caret(), "{motion}");
            assert!(h.editor().is_line_folded(6), "{motion}");
            h.feed(keys);
            assert_eq!(h.line(6), header, "{motion} {keys}");
            assert_eq!(h.engine_cursor(), h.caret(), "{motion} {keys}");
            h.feed("u");
            assert_eq!(h.editor().get_text(), text, "{motion} {keys} u");
        }
    }
}

/// With a final newline the last line is outside the fold: `G` leaves the
/// fold closed.
#[test]
fn g_below_a_fold_at_the_end_leaves_it_closed() {
    let mut h = fold_at_end(true);
    h.feed("G");
    assert_eq!(h.caret(), (10, 0));
    assert!(h.editor().is_line_folded(6));
}

/// Visual mode keeps `scrolloff` rows around the head, as Normal mode does.
#[test]
fn visual_head_keeps_scrolloff() {
    for visual in ["v", "V", "<C-v>"] {
        let text: Vec<String> = (0..80).map(|i| format!("line {i}")).collect();
        let mut h = Harness::new(&text.join("\n"));
        h.godot_edit(|m| m.set_visible_line_count(20));
        h.set_scrolloff(5);
        h.feed(visual);
        h.feed("19j");
        assert_eq!(h.editor().get_first_visible_line(), 5, "{visual} down");
        h.feed("40j");
        let from_top = 59 - h.editor().get_first_visible_line();
        assert!(
            (5..=14).contains(&from_top),
            "{visual} far down: {from_top}"
        );
        h.feed("10k");
        assert_eq!(h.editor().get_first_visible_line(), 44, "{visual} up");
    }
}

/// A Visual head inside a closed fold stays there until the key ends.
#[test]
fn visual_search_into_a_closed_fold_extends_to_the_match() {
    let mut h = fold_with_match();
    h.feed("v/foo<CR>d");
    assert_eq!(h.line(0), "oo := 4");
}

/// Ctrl-D and Ctrl-U move the caret, scrolloff moves the view with it, and
/// only then does the view take the top line they ask for. The caret ends on
/// the top line because vim-core does not run Vim's `cursor_correct()`
/// after them yet (`move.c` `halfpage`); Vim keeps it `'scrolloff'` rows
/// down.
#[test]
fn issue_105_ctrl_d_and_ctrl_u_scroll_past_a_fold() {
    let mut h = issue_105_folded();
    h.set_scrolloff(5);
    let mut seen = Vec::new();
    for keys in ["7<C-d>", "<C-d>", "<C-d>", "<C-u>", "<C-u>", "<C-u>"] {
        h.feed(keys);
        seen.push((h.caret().0, h.editor().get_first_visible_line()));
    }
    // The closed fold is one row, as in Vim's `halfpage()` (`move.c`): 7 rows
    // down from line 7 are 8, 9, 10, 23, 24, 25 and 26.
    assert_eq!(seen, [(7, 7), (26, 26), (33, 33), (26, 26), (7, 7), (0, 0)]);
}
