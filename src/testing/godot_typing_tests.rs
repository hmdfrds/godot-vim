//! Insert mode typed by Godot: a key the engine leaves is noted, Godot types
//! it, and the next entry's pull records it as the engine's own typing.

use super::mock_host::Harness;
use crate::bridge::port::{FoldCapable, TextEditorPort};
use crate::controller::sync::EditClass;
use crate::testing::MockTextEdit;
use vim_core::primitives::Mode;

#[test]
fn dot_repeats_what_godot_typed() {
    let mut h = Harness::godot_typing("one\ntwo");
    h.type_keys("ifoo<Esc>");
    assert_eq!(h.text(), "fooone\ntwo");
    assert_eq!(h.mode(), Mode::Normal);
    h.type_keys("j0.");
    assert_eq!(h.text(), "fooone\nfootwo");
}

/// Every key in one frame: no `caret_changed` between them, so each key's
/// pull takes the key before it, and Esc's takes the last.
#[test]
fn keys_in_one_frame_are_each_taken_by_the_next_pull() {
    let mut h = Harness::godot_typing("one\ntwo");
    h.type_keys_fast("ifoo<Esc>");
    assert_eq!(h.text(), "fooone\ntwo");
    h.type_keys_fast("j0.");
    assert_eq!(h.text(), "fooone\nfootwo");
    h.type_keys_fast("uu");
    assert_eq!(h.text(), "one\ntwo", "one undo step per insert");
}

#[test]
fn a_macro_replays_what_godot_typed() {
    let mut h = Harness::godot_typing("one\ntwo");
    h.type_keys("qaibar<Esc>q");
    h.type_keys("j0@a");
    assert_eq!(h.text(), "barone\nbartwo");
}

/// Godot's auto-pairs: `(` types `()`, `.` types it again.
#[test]
fn a_pair_godot_closed_is_repeated() {
    let mut h = Harness::godot_typing("a\nb");
    h.type_keys("A(x<Esc>");
    assert_eq!(h.text(), "a(x)\nb");
    h.type_keys("j.");
    assert_eq!(h.text(), "a(x)\nb(x)");
}

/// An arrow Godot moved breaks the insert as Vim's does: `.` repeats only
/// what was typed after it.
#[test]
fn an_arrow_starts_the_insert_again() {
    let mut h = Harness::godot_typing("one\ntwo");
    h.type_keys("ifoo<Left>x<Esc>");
    assert_eq!(h.text(), "foxoone\ntwo");
    h.type_keys("j0.");
    assert_eq!(h.text(), "foxoone\nxtwo");
}

/// A Godot selection in Insert stays for the key that types over it.
#[test]
fn a_key_types_over_godots_selection_in_insert() {
    let mut h = Harness::godot_typing("\n");
    h.type_keys("ifoo<S-Left>");
    assert_eq!(h.mode(), Mode::Insert);
    assert_eq!(h.selection(), Some(((0, 3), (0, 2))));
    h.type_keys("x");
    assert_eq!(h.text(), "fox\n");
    assert_eq!(h.mode(), Mode::Insert);
}

/// Godot's undo inside Insert stays in the open group: one `u` after Esc
/// takes the whole insert back.
#[test]
fn godot_undo_inside_insert_breaks_no_undo() {
    let mut h = Harness::godot_typing("one");
    h.type_keys("Afoo");
    h.godot_undo();
    let undone = h.text();
    assert_ne!(undone, "onefoo");
    h.type_keys("x<Esc>");
    h.type_keys("u");
    assert_eq!(h.text(), "one");
}

/// A push Godot leaves unhandled stops the replay, and the pass's undo
/// step is closed: one Godot undo takes back what it typed.
#[test]
fn a_rejected_replay_stops_and_closes_its_undo_step() {
    let mut h = Harness::godot_typing("one\ntwo");
    h.type_keys("Afoo<Esc>");
    h.editor_mut().pushes_handled = Some(1);
    h.type_keys("j.");
    assert_eq!(h.text(), "onefoo\ntwof");
    assert_eq!(h.editor().complex_depth(), 0);
    assert_eq!(h.editor().empty_complex_pairs(), 0);
    h.editor_mut().pushes_handled = None;
    h.godot_undo();
    assert_eq!(h.text(), "onefoo\ntwo");
}

/// The detach's pull takes the last key's note before the mode exits.
#[test]
fn the_detach_pull_takes_the_last_note() {
    let mut h = Harness::godot_typing("one\ntwo");
    h.type_keys_fast("ifoo");
    h.escape_pipeline();
    assert_eq!(h.mode(), Mode::Normal);
    h.type_keys("j0.");
    assert_eq!(h.text(), "fooone\nfootwo");
}

/// An edit nobody noted counts as typing only after an IME composition,
/// a focus loss, or with the popup open, and only at the caret.
#[test]
fn an_unnoted_edit_at_the_caret_is_typing_only_after_a_flag() {
    let insert_at_caret = |m: &mut MockTextEdit| {
        let (line, col) = (m.get_caret_line(), m.get_caret_column());
        m.insert_text("z", line, col);
        m.set_caret_column(col + 1);
    };
    let mut h = Harness::godot_typing("one");
    h.type_keys("A");
    h.godot_edit(insert_at_caret);
    assert_eq!(
        h.pull_signal().edit.map(|e| e.class),
        Some(EditClass::Other)
    );

    let mut h = Harness::godot_typing("one");
    h.type_keys("A");
    h.focus_lost();
    h.godot_edit(insert_at_caret);
    assert_eq!(
        h.pull_signal().edit.map(|e| e.class),
        Some(EditClass::GodotTyping)
    );

    let mut h = Harness::godot_typing("one\ntwo");
    h.type_keys("A");
    h.focus_lost();
    h.godot_edit(|m| m.insert_text("z", 1, 0));
    assert_eq!(
        h.pull_signal().edit.map(|e| e.class),
        Some(EditClass::Other),
        "away from the caret"
    );
}

/// A caret the engine writes into a closed fold is read back once, when
/// the key ends after the fold opened, never while the key runs.
#[test]
fn a_caret_write_inside_a_fold_is_read_back_at_the_end_of_the_key() {
    let mut h = Harness::godot_typing("a\nb\nc\nd\ne");
    h.editor_mut().add_fold_region(0, 3);
    h.editor_mut().fold_line(0);
    let mid_key = h.caret_writes(&[(2, 0), (3, 0)], |editor| editor.unfold_line(0));
    assert_eq!(mid_key, 0, "no read-back while the key runs");
    assert!(h.read_backs() <= 1);
    h.feed("x");
    assert_eq!(h.engine().mode(), Mode::Normal);
}

/// A key that moves into a closed fold: the end-of-key unfold opens it
/// first, so the read-back finds Godot's caret where the engine put it.
#[test]
fn a_move_into_a_fold_reads_back_after_the_unfold() {
    let mut h = Harness::godot_typing("a\nb\nc\nd\ne");
    h.editor_mut().add_fold_region(0, 3);
    h.editor_mut().fold_line(0);
    h.place_caret(4, 0);
    h.feed("3G");
    assert_eq!(h.caret(), (2, 0));
    assert!(!h.editor_mut().is_line_folded(0), "the fold opened");
    assert_eq!(h.read_backs(), 0, "nothing to correct after the unfold");
}

/// A closer typed over only moves Godot's caret: the macro being recorded
/// keeps the key, so the replay types it over the closer again.
#[test]
fn a_closer_typed_over_is_kept_by_a_macro() {
    let mut h = Harness::godot_typing("s;\n");
    h.type_keys("qqovoid g() {<CR>x<Esc>q");
    assert_eq!(h.text(), "s;\nvoid g() {\n\tx\n}\n");
    h.type_keys("G@q");
    assert_eq!(h.text(), "s;\nvoid g() {\n\tx\n}\n\nvoid g() {\n\tx\n}");
}

const JK: &str = "inoremap jk <Esc>";

/// `jk`: Godot types `j` at once, and `k` takes it back before the mapping
/// runs, inside the Insert undo step.
#[test]
fn a_completed_mapping_takes_back_the_prefix_godot_typed() {
    let mut h = Harness::godot_typing_with(JK, "abc\nd");
    h.type_keys("Aj");
    assert_eq!(h.text(), "abcj\nd", "Godot typed j at once");
    assert!(h.engine().has_host_prefix());
    h.type_keys("k");
    assert_eq!(h.text(), "abc\nd");
    assert_eq!(h.mode(), Mode::Normal);
    h.type_keys("u");
    assert_eq!(h.text(), "abc\nd");
}

/// Both keys in one frame: `k`'s pull takes the `j` first.
#[test]
fn a_prefix_in_the_frame_of_its_mapping_is_taken_back() {
    let mut h = Harness::godot_typing_with(JK, "abc");
    h.type_keys_fast("Axjk");
    assert_eq!(h.text(), "abcx");
    assert_eq!(h.mode(), Mode::Normal);
    h.type_keys("u");
    assert_eq!(h.text(), "abc", "one undo step, retract included");
}

/// `jx` breaks the mapping: both stay, typed once, and `.` repeats both.
#[test]
fn a_broken_mapping_keeps_the_prefix_as_typed() {
    let mut h = Harness::godot_typing_with(JK, "a\nb");
    h.type_keys("Ajx<Esc>");
    assert_eq!(h.text(), "ajx\nb");
    h.type_keys("j.");
    assert_eq!(h.text(), "ajx\nbjx");
}

/// The mapping timer: the typed `j` stays, never typed a second time.
#[test]
fn a_timeout_keeps_the_prefix_typed_once() {
    let mut h = Harness::godot_typing_with(JK, "a\nb");
    h.type_keys("Aj");
    h.timeout();
    assert_eq!(h.text(), "aj\nb");
    assert_eq!(h.mode(), Mode::Insert);
    assert!(!h.engine().has_pending_mapping());
    h.type_keys("<Esc>j.");
    assert_eq!(h.text(), "aj\nbj");
}

/// Godot's undo of the typed `j` ends the prefix, and `.` makes only the
/// `x` that followed.
#[test]
fn a_godot_undo_of_the_prefix_leaves_only_what_follows() {
    let mut h = Harness::godot_typing_with(JK, "a\nb");
    h.type_keys("Aj");
    h.godot_undo();
    assert_eq!(h.text(), "a\nb");
    assert!(!h.engine().has_pending_mapping());
    h.type_keys("x<Esc>j.");
    assert_eq!(h.text(), "ax\nbx");
}

/// A popup key while the prefix waits keeps it as typed, once.
#[test]
fn a_popup_key_keeps_the_prefix_as_typed() {
    let mut h = Harness::godot_typing_with(JK, "a\nb");
    h.type_keys("Aj");
    h.popup_key("<Esc>");
    assert_eq!(h.text(), "aj\nb");
    assert_eq!(h.mode(), Mode::Normal);
}

/// Leaving the buffer with the prefix waiting: one `j`.
#[test]
fn a_detach_keeps_the_prefix_typed_once() {
    let mut h = Harness::godot_typing_with(JK, "a\nb");
    h.type_keys_fast("Aj");
    h.detach_like();
    assert_eq!(h.text(), "aj\nb");
    assert_eq!(h.mode(), Mode::Normal);
}

/// A completion Godot accepts while the prefix waits: the `j` stays as
/// typed, once, before the completion's text, and `.` repeats both.
#[test]
fn a_completion_keeps_the_waiting_prefix_as_typed() {
    let mut h = Harness::godot_typing_with(JK, "a\nb");
    h.type_keys("Aj");
    h.note_host_key(true, true);
    h.godot_edit_notified(|e| e.insert_text_at_caret("ax"));
    assert_eq!(h.text(), "ajax\nb");
    assert!(!h.engine().has_pending_mapping());
    h.type_keys("k<Esc>j.");
    assert_eq!(h.text(), "ajaxk\nbjaxk");
}

/// A reload while the prefix waits ends it: the next `k` is typed.
#[test]
fn a_reload_ends_the_waiting_prefix() {
    let mut h = Harness::godot_typing_with(JK, "a\nb");
    h.type_keys("Aj");
    h.reload("c\nd");
    assert_eq!(h.text(), "c\nd");
    assert!(!h.engine().has_pending_mapping());
    h.type_keys("k");
    assert_eq!(h.text(), "kc\nd");
    assert_eq!(h.mode(), Mode::Insert);
}

/// A click away while the prefix waits keeps the `j` as typed, and the
/// `k` after it is typed where the caret went.
#[test]
fn moving_the_caret_away_keeps_the_prefix_as_typed() {
    let mut h = Harness::godot_typing_with(JK, "a\nb");
    h.type_keys("Aj");
    h.place_caret(1, 0);
    h.caret_step(crate::controller::view::Route::Caret);
    assert_eq!(h.text(), "aj\nb");
    assert!(!h.engine().has_pending_mapping());
    h.type_keys("k<Esc>");
    assert_eq!(h.text(), "aj\nkb");
    h.type_keys("u");
    assert_eq!(h.text(), "aj\nb");
}

/// `jk` typed with Godot's popup open runs the mapping.
#[test]
fn a_mapping_typed_under_godots_popup_runs() {
    let mut h = Harness::godot_typing_with(JK, "a\nb");
    h.type_keys("A");
    h.editor_mut().popup_open = true;
    h.type_keys("jk");
    assert_eq!(h.text(), "a\nb");
    assert_eq!(h.mode(), Mode::Normal);
}

/// A macro holds the keys, not the text the retract took back.
#[test]
fn a_macro_records_the_mapping_keys() {
    let mut h = Harness::godot_typing_with(JK, "a\nb");
    h.type_keys("qaAxjkjq");
    assert_eq!(h.text(), "ax\nb");
    h.type_keys("@a");
    assert_eq!(h.text(), "ax\nbx");
    assert_eq!(h.mode(), Mode::Normal);
}

/// `jx` in a macro: each key recorded once, so the replay types `jx` once.
#[test]
fn a_macro_records_a_broken_prefix_once() {
    let mut h = Harness::godot_typing_with(JK, "a\nb");
    h.type_keys("qaAjx<Esc>jq@a");
    assert_eq!(h.text(), "ajx\nbjx");
}

/// A key typed over Godot's selection: `.` types it over as many
/// characters from the cursor, the insert restarted as `i` by the arrow
/// keys (Vim edit.c `stop_arrow()`).
#[test]
fn dot_types_over_the_same_extent_a_selection_had() {
    let mut h = Harness::godot_typing("foo bar");
    h.type_keys("0ea<S-Left><S-Left><S-Left>X<Esc>");
    assert_eq!(h.text(), "X bar");
    h.type_keys("w.");
    assert_eq!(h.text(), "X X");
}

/// Godot's undo of the waiting `j`, the only change of the insert, leaves
/// no `'.` mark: the session changed nothing.
#[test]
fn a_godot_undo_of_the_prefix_leaves_no_change_mark() {
    let mut h = Harness::godot_typing_with(JK, "a\nb");
    h.type_keys("jAj");
    h.godot_undo();
    assert_eq!(h.text(), "a\nb");
    h.type_keys("<Esc>gg`.");
    assert_eq!(h.caret(), (0, 0));
}

/// Enter Godot typed between a pair is `<CR>` in `.`: on a deeper line the
/// middle and closer lines take that line's indents.
#[test]
fn a_replayed_enter_in_a_pair_takes_the_indent_of_its_line() {
    let mut h = Harness::godot_typing("      f()\n        g()");
    h.editor_mut()
        .set_godot_types(crate::testing::mock_text_edit::GodotTypes::gdscript(
            true, 4,
        ));
    h.set_godot_indent(crate::controller::indent::Indent {
        expandtab: true,
        shiftwidth: 4,
        tabstop: 4,
    });
    h.type_keys("0f)i<CR>x<Esc>");
    assert_eq!(h.text(), "      f(\n        x\n    )\n        g()");
    h.type_keys("jj0f).");
    assert_eq!(
        h.text(),
        "      f(\n        x\n    )\n        g(\n            x\n        )"
    );
}

/// A macro keeps a key typed over a Godot selection as the key: `@a` on a
/// word of another length wraps that word, not the recorded text.
#[test]
fn a_macro_types_a_selected_key_over_its_selection() {
    let mut h = Harness::godot_typing("foo bar\nbazz bar");
    h.type_keys("qa0ea<S-Left><S-Left><S-Left>(<Esc>jq");
    assert_eq!(h.text(), "(foo) bar\nbazz bar");
    h.type_keys("0l@a");
    assert_eq!(h.text(), "(foo) bar\nb(azz) bar");
}

/// Tab over a selection of two lines indents both, and a macro indents the
/// two lines its selection covers again.
#[test]
fn tab_over_a_selection_is_replayed_over_as_many_lines() {
    let mut h = Harness::godot_typing("a\nb\nc\nd");
    h.type_keys("qaA<S-Down><Tab><Esc>jq");
    assert_eq!(h.text(), "\ta\n\tb\nc\nd");
    h.type_keys("@a");
    assert_eq!(h.text(), "\ta\n\tb\n\tc\n\td");
}

/// `:perf`'s gate over 200 keys Godot types, one frame each: the pull reads
/// the text once per key, and no entry reads it again.
#[test]
fn typing_reads_the_text_at_most_once_per_key() {
    let mut h = Harness::godot_typing("x");
    h.type_keys("A");
    crate::controller::perf::reset_counts();
    h.type_keys(&"ab ".repeat(67)[..200]);
    h.type_keys("<Esc>");
    let counts = crate::controller::perf::counts();
    assert_eq!(counts.typed_keys, 200);
    assert!(counts.typed_reads <= counts.typed_keys, "{counts:?}");
}

fn typed_keys() -> u64 {
    crate::controller::perf::counts().typed_keys
}

/// `:vimdebug engineinsert on` in an Insert `<C-o>` changes nothing until
/// the session ends: back in Insert Godot still types, and after Esc and
/// the next `i` the engine does.
#[test]
fn engineinsert_applies_at_the_next_insert_entry() {
    let mut h = Harness::godot_typing("ab");
    h.type_keys("i<C-o>:vimdebug engineinsert on<CR>");
    assert_eq!(h.mode(), Mode::Insert);
    let before = typed_keys();
    h.type_keys("x");
    assert_eq!(typed_keys(), before + 1, "Godot typed x");
    assert!(h.engine().native_insert());
    h.type_keys("<Esc>");
    assert!(
        !h.engine().native_insert(),
        "the switch applies once Insert ends"
    );
    let before = typed_keys();
    h.type_keys("iy<Esc>");
    assert_eq!(typed_keys(), before, "the engine typed y");
    assert_eq!(h.text(), "yxab");
    h.type_keys(":vimdebug engineinsert off<CR>iz");
    assert_eq!(typed_keys(), before + 1, "Godot types again");
    assert_eq!(h.text(), "zyxab");
}

/// The stored setting decides until the command sets a session value, which
/// then wins over it.
#[test]
fn the_session_value_overrides_the_stored_setting() {
    let mut h = Harness::godot_typing("ab");
    h.shell_state_mut().typist_mut().stored = true;
    let before = typed_keys();
    h.type_keys("ix<Esc>");
    assert_eq!(
        typed_keys(),
        before,
        "the setting gives Insert to the engine"
    );
    h.type_keys(":vimdebug engineinsert off<CR>ay<Esc>");
    assert_eq!(typed_keys(), before + 1);
    assert_eq!(h.text(), "xyab");
    h.type_keys(":vimdebug engineinsert<CR>");
    assert_eq!(
        h.status(),
        &crate::types::StatusMessage::Info(
            "engineinsert off (session: off; setting plugins/GodotVim/debug/engine_insert: on, \
             stored per Godot minor)"
                .into()
        )
    );
}

/// A setting change that lands while an Insert `<C-o>` command is pending
/// waits too: the entries of that command are inside the Insert session.
#[test]
fn a_switch_during_ctrl_o_waits_for_the_session_to_end() {
    let mut h = Harness::godot_typing("ab");
    h.type_keys("i<C-o>");
    h.shell_state_mut().typist_mut().stored = true;
    h.type_keys("l");
    assert_eq!(h.mode(), Mode::Insert);
    assert!(h.engine().native_insert(), "still Godot's session");
    let before = typed_keys();
    h.type_keys("x");
    assert_eq!(typed_keys(), before + 1, "Godot typed x");
    h.type_keys("<Esc>");
    assert!(!h.engine().native_insert());
}

/// The first `n` lines of `:vimdebug trace`.
fn traced(h: &mut Harness, n: usize) -> Vec<String> {
    h.type_keys(":vimdebug trace<CR>");
    let dump = h.trace_dump().unwrap_or_default();
    dump.lines()
        .skip(1)
        .take(n)
        .map(|l| l.trim().to_owned())
        .collect()
}

/// `:vimdebug trace` for a mapping prefix Godot typed: `j` is typed and
/// held aside, `k` takes it back.
#[test]
fn the_trace_shows_a_prefix_godot_typed() {
    let mut h = Harness::godot_typing_with(JK, "ab");
    h.type_keys(":vimdebug trace clear<CR>Ajk");
    assert_eq!(h.text(), "ab");
    assert_eq!(
        traced(&mut h, 3),
        [
            "A engine, caret 0:0 -> 0:2",
            "j godot types (typing), prefix typed by Godot, noted at v0, pull: GodotTyping, \
             caret 0:2 -> 0:3",
            "k engine, caret 0:3 -> 0:1",
        ]
    );
}

/// With extra carets the engine types, so it holds the prefix itself.
#[test]
fn the_trace_shows_a_prefix_the_engine_holds_with_extra_carets() {
    let mut h = Harness::godot_typing_with(JK, "ab\ncd");
    h.type_keys("A");
    h.editor_mut().add_caret(1, 2);
    h.shell_state_mut().trace_mut().clear();
    h.type_keys("jk");
    assert_eq!(h.text(), "ab\ncd");
    assert_eq!(h.mode(), Mode::Normal);
    assert_eq!(
        traced(&mut h, 2),
        [
            "j engine, prefix held by the engine, caret 0:2 -> 0:2",
            "k engine, caret 0:2 -> 0:1",
        ]
    );
}

/// Godot accepts a row the user double-clicks with no key, and closes the
/// popup before the pull: the popup opening is the flag that makes the
/// accept typing, so `.` repeats the accepted word, as after Tab.
#[test]
fn a_clicked_completion_is_repeated_by_dot() {
    for opened in [true, false] {
        let mut h = Harness::godot_typing("\t");
        h.type_keys("Apri");
        h.editor_mut().popup_opened = opened;
        h.godot_edit(|m| {
            m.remove_text(0, 1, 0, 4);
            m.insert_text("print_orphan_nodes()", 0, 1);
            m.set_caret_column(21);
        });
        let class = h.pull_signal().edit.map(|e| e.class);
        h.type_keys("<Esc>.");
        if opened {
            assert_eq!(class, Some(EditClass::GodotTyping));
            assert_eq!(h.text(), "\tprint_orphan_nodes()print_orphan_nodes()");
            assert_eq!(h.caret(), (0, 40));
        } else {
            assert_eq!(class, Some(EditClass::Other), "no popup: not typing");
        }
    }
}

/// A mapping completed in the frame of the keys Godot typed before it: the
/// pull that takes them reads the text once, and the retract of the prefix
/// is the engine's edit, not their cost.
#[test]
fn a_burst_that_completes_a_mapping_reads_once_per_typed_key() {
    let mut h = Harness::godot_typing_with(JK, "x");
    h.type_keys("A");
    crate::controller::perf::reset_counts();
    h.type_keys_fast("abc jk");
    assert_eq!(h.mode(), Mode::Normal);
    let counts = crate::controller::perf::counts();
    assert_eq!(counts.typed_keys, 5);
    assert!(counts.typed_reads <= counts.typed_keys, "{counts:?}");
}

/// A popup that closed with nothing accepted leaves no flag behind: an
/// unnoted edit at the caret after it is not typing. Godot's watch let the
/// popup through, or an entry saw it open; a later entry saw it closed.
#[test]
fn a_popup_closed_without_typing_marks_no_later_edit() {
    let insert_at_caret = |m: &mut MockTextEdit| {
        let (line, col) = (m.get_caret_line(), m.get_caret_column());
        m.insert_text("z", line, col);
        m.set_caret_column(col + 1);
    };
    let mut h = Harness::godot_typing("one");
    h.type_keys("A");
    h.editor_mut().popup_opened = true;
    h.caret_step(crate::controller::view::Route::Caret);
    h.godot_edit(insert_at_caret);
    assert_eq!(
        h.pull_signal().edit.map(|e| e.class),
        Some(EditClass::Other)
    );

    let mut h = Harness::godot_typing("one");
    h.type_keys("A");
    h.editor_mut().popup_open = true;
    h.caret_step(crate::controller::view::Route::Caret);
    h.editor_mut().popup_open = false;
    h.caret_step(crate::controller::view::Route::Caret);
    h.godot_edit(insert_at_caret);
    assert_eq!(
        h.pull_signal().edit.map(|e| e.class),
        Some(EditClass::Other)
    );
}

/// A macro keeps every caret key Godot moved, and one that moved nothing:
/// Vim records each typed key (getchar.c `gotchars()`).
#[test]
fn a_macro_keeps_the_caret_keys_godot_moved() {
    // (recorded on the first line, text after the replay on the second)
    let rows = [
        ("A<Left>x<Esc>", "abxc\nabxc"),
        ("i<Right>x<Esc>", "axbc\naxbc"),
        ("A<Home>x<Esc>", "xabc\nxabc"),
        ("i<End>x<Esc>", "abcx\nabcx"),
        ("Ax<Left>y<Esc>", "abcyx\nabcyx"),
    ];
    for (keys, want) in rows {
        let mut h = Harness::godot_typing("abc\nabc");
        h.type_keys(&format!("qq{keys}qj0@q"));
        assert_eq!(h.text(), want, "{keys}");
    }
    let mut h = Harness::godot_typing("abc\na");
    h.type_keys("jqqa<Right>x<Esc>qk0@q");
    assert_eq!(h.text(), "abxc\nax", "<Right> at the end of the text");
}

/// `'whichwrap'` holds `[` and `]`, as Godot's Left and Right always wrap.
#[test]
fn a_macro_wraps_at_a_lines_ends_as_the_live_key_did() {
    let mut h = Harness::godot_typing("abc\nabc\nabc");
    h.type_keys("qqA<Right>x<Esc>q@q");
    assert_eq!(h.text(), "abc\nxabc\nxabc");

    let mut h = Harness::godot_typing("abc\nabc\nabc");
    h.type_keys("G0qqi<Left>x<Esc>q0@q");
    assert_eq!(h.text(), "abcx\nabcx\nabc");
}

/// A key that only moved the popup's row is no caret key of the macro; the
/// same key with the popup closed is.
#[test]
fn a_macro_leaves_out_a_key_that_moved_the_popups_row() {
    for popup in [true, false] {
        let mut h = Harness::godot_typing("abc");
        h.type_keys("qqAx");
        h.editor_mut().popup_open = popup;
        h.type_keys("<Down>");
        h.editor_mut().popup_open = false;
        h.type_keys("<Esc>q");
        let recorded = h.register('q').unwrap_or_default();
        assert_eq!(recorded == "Ax\u{1b}", popup, "{recorded:?}");
    }
}

/// Shift+arrows select in Godot and are word moves in Vim: the macro moves
/// as far instead, and an unmoved one adds nothing.
#[test]
fn a_macro_moves_as_far_as_the_shift_keys_did() {
    let mut h = Harness::godot_typing("abcdef\nabcdef");
    h.type_keys("qqA<S-Left><S-Left><Left>x<Esc>q");
    let line = h.line(0);
    h.type_keys("j0@q");
    assert_eq!(h.line(1), line);
    assert_eq!(line, "abcdxef");

    let mut h = Harness::godot_typing("abc\na");
    h.type_keys("jqqa<S-Right><Right>x<Esc>qk0@q");
    assert_eq!(h.text(), "abxc\nax");
}

/// What the popup follow does after a pass, by the user's part in it. The
/// key an abbreviation or a `'textwidth'` break puts back is the user's
/// (map.c `check_abbr()`); a mapping's right-hand side is not, also when it
/// ends with the key typed last or `'timeoutlen'` ran it.
#[test]
fn the_completion_follow_takes_only_the_users_keys_for_typing() {
    let typing = |log: &[String]| log.iter().any(|call| call == "arm");
    // (what, config, keys, then the mapping timer, typing)
    let rows = [
        (
            "an abbreviation",
            "iabbrev fn function",
            "ifn ",
            false,
            true,
        ),
        (
            "a textwidth break",
            "set textwidth=6",
            "iabc defg",
            false,
            true,
        ),
        ("a mapping", "inoremap ;f foo", "i;f", false, false),
        (
            "a mapping ending in its key",
            "inoremap ;o foo",
            "i;o",
            false,
            false,
        ),
        (
            "a mapping the timer ran",
            "inoremap ;o foo\ninoremap ;ox bar",
            "i;o",
            true,
            false,
        ),
        ("dot in Insert <C-o>", "", "ix<Esc>a<C-o>.", false, false),
    ];
    for (what, config, keys, timer, want) in rows {
        let mut h = Harness::godot_typing_with(config, "");
        h.follow_completion();
        h.type_keys(keys);
        if timer {
            assert!(h.engine().has_pending_mapping(), "{what}");
            h.timeout();
        }
        let log = &h.editor().completion_log;
        assert_eq!(typing(log), want, "{what}: {:?} {log:?}", h.text());
    }
}

/// A window command in a mapping that `'timeoutlen'` ran is carried out by
/// the timer's entry, not by the next key.
#[test]
fn a_mapping_the_timer_ran_closes_its_window() {
    let mut h = Harness::deferring_files("abc");
    h.source_between_entries("nnoremap Q <C-w>c\nnoremap QQ x");
    h.feed("Q");
    assert!(h.take_file_requests().is_empty());
    h.timeout();
    assert_eq!(h.take_file_requests().len(), 1);
}

/// An `<expr>` mapping that `'timeoutlen'` resolves asks the host for its
/// value; the request was dropped before.
#[test]
fn an_expr_mapping_the_timer_resolves_is_evaluated() {
    let mut h = Harness::new("abc");
    h.source_between_entries("nnoremap <expr> Q 'x'\nnnoremap QQ dd");
    h.feed("Q");
    h.timeout();
    assert!(matches!(
        h.requests(),
        [vim_core::execution::HostRequest::EvaluateMapping { .. }]
    ));
}

/// Delete Line or Cut given to Godot (`:sethandler`, or a shortcut the user
/// assigned) from inside a line.
fn godot_removes_lines(h: &mut Harness) {
    use crate::bridge::host_typing::TypingPort;
    use crate::controller::bindings::LineOp;
    h.note_host_key(true, false);
    h.godot_edit(|m| m.line_op(LineOp::Delete));
    h.pull_signal();
}

/// Godot leaves the caret inside the line that moved up: that line's text is
/// no part of the edit, so its marks stay and `.` takes a line alone.
#[test]
fn a_line_godot_removed_is_repeated_as_a_line() {
    for (text, caret, live, end) in [
        (
            "abcdefgh\nxyz\ncdefg\n01234",
            (0, 3),
            "xyz\ncdefg\n01234",
            "cdefg\n01234",
        ),
        (
            "abcdefgh\nab\ncd\n01234",
            (0, 3),
            "ab\ncd\n01234",
            "cd\n01234",
        ),
        ("aa\naa\naa\nb", (1, 1), "aa\naa\nb", "aa\nb"),
    ] {
        let mut h = Harness::godot_typing(text);
        h.place_caret(caret.0 + 1, 1);
        h.type_keys("ma");
        h.place_caret(caret.0, caret.1);
        h.type_keys("i");
        godot_removes_lines(&mut h);
        assert_eq!(h.text(), live);
        h.type_keys("<Esc>");
        let at = h.caret();
        h.type_keys("`a");
        assert_eq!(h.caret(), (caret.0, 1), "the mark below, {text:?}");
        h.place_caret(at.0, 0);
        h.type_keys(".");
        assert_eq!(h.text(), end, "{text:?}");
    }
}

/// The last line goes with the line break before it.
#[test]
fn the_last_line_godot_removed_takes_the_break_before_it() {
    let mut h = Harness::godot_typing("aa\nbb\ncc");
    h.type_keys("Gli");
    godot_removes_lines(&mut h);
    assert_eq!(h.text(), "aa\nbb");
    h.type_keys("<Esc>u");
    assert_eq!(h.text(), "aa\nbb\ncc");
}

/// Edits that end at the caret keep the place they had: what `.` makes of
/// them, and the changed text's marks.
#[test]
fn typing_and_joins_are_recorded_at_the_caret() {
    for (text, keys, live, marks, end) in [
        (
            "ab\ncd\nef",
            "ji<BS><Esc>",
            "abcd\nef",
            [(0, 2), (0, 2)],
            "abcdef",
        ),
        (
            "ab\n\ncd\nef",
            "jji<BS><Esc>",
            "ab\ncd\nef",
            [(1, 0), (1, 0)],
            "ab\ncdef",
        ),
        (
            "ab\n\ncd\nef",
            "A<Del><Esc>",
            "ab\ncd\nef",
            [(0, 1), (0, 1)],
            "ab\ncdef",
        ),
        (
            "abcd\nabcd\nab",
            "lla<BS><BS><Esc>",
            "ad\nabcd\nab",
            [(0, 1), (0, 1)],
            "adbcd\nab",
        ),
        (
            "ab\nab\nab\nab",
            "i<S-Down>x<Esc>",
            "xab\nab\nab",
            [(0, 0), (0, 0)],
            "xab\nxab",
        ),
        (
            "\tf()\ng",
            "A<CR>x<Esc>",
            "\tf()\n\tx\ng",
            [(0, 3), (1, 1)],
            "\tf()\n\tx\ng\nx",
        ),
    ] {
        let mut h = Harness::godot_typing(text);
        h.type_keys(keys);
        let got_live = h.text();
        let mut got = [(0, 0); 2];
        for (at, key) in got.iter_mut().zip(["`[", "`]"]) {
            h.type_keys(key);
            *at = h.caret();
        }
        h.type_keys("j0.");
        assert_eq!(
            (got_live.as_str(), got, h.text().as_str()),
            (live, marks, end),
            "{text:?} {keys}"
        );
    }
}

/// With several carets an edit Godot makes keeps its text, and the caret is
/// where Godot left it.
#[test]
fn an_edit_godot_makes_at_several_carets_is_kept() {
    let mut h = Harness::godot_typing("aa\nbb\ncc\ndd");
    h.type_keys("l");
    h.editor_mut().add_caret(2, 1);
    h.type_keys("i");
    assert!(h.engine().state().multi_cursor().is_active());
    h.note_host_key(true, false);
    h.godot_edit(|m| {
        m.remove_text(2, 0, 2, 1);
        m.remove_text(0, 0, 0, 1);
        m.set_caret_line(0);
        m.set_caret_column(0);
    });
    h.pull_signal();
    assert_eq!(h.text(), "a\nbb\nc\ndd");
    assert_eq!((h.caret(), h.engine_cursor()), ((0, 0), (0, 0)));
    assert_eq!(h.mode(), Mode::Insert);
}

/// Shift+Enter that Godot 4.7+ binds to its new line is Enter to a macro,
/// `.`, a count, a mapping and an abbreviation.
#[test]
fn shift_enter_replays_as_enter() {
    for enter in ["<CR>", "<S-CR>"] {
        let run = |config: &str, keys: &str| {
            let mut h = Harness::godot_typing_with(config, "ab cd\nef gh\nlast");
            h.type_keys(&keys.replace("<E>", enter));
            h.text()
        };
        for keys in ["qaA<E>x<Esc>qG@a", "A<E>x<Esc>G."] {
            assert_eq!(run("", keys), "ab cd\nx\nef gh\nlast\nx", "{enter} {keys}");
        }
        assert_eq!(
            run("", "2A<E>x<Esc>"),
            "ab cd\nx\nx\nef gh\nlast",
            "{enter}"
        );
        assert_eq!(
            run("inoremap <CR> Z", "A<E>x"),
            "ab cdZx\nef gh\nlast",
            "{enter}"
        );
        assert_eq!(
            run("iabbrev teh the", "A teh<E>x"),
            "ab cd the\nx\nef gh\nlast",
            "{enter}"
        );
    }
}

/// A mapping of Shift+Enter itself comes first, also as a later key.
#[test]
fn a_mapping_of_shift_enter_runs() {
    let mut h = Harness::godot_typing_with("inoremap <S-CR> Z\ninoremap j<S-CR> Y", "ab");
    h.type_keys("Ax<S-CR>j<S-CR><CR>");
    assert_eq!(h.text(), "abxZY\n");
}

/// The engine holds a mapping prefix with a line break in it, so the
/// completed mapping leaves none.
#[test]
fn a_mapping_that_starts_with_enter_leaves_no_line_break() {
    for (config, keys) in [
        ("inoremap <CR>q Z", "A<CR>q"),
        ("inoremap <CR>q Z", "A<S-CR>q"),
        ("inoremap j<CR>q Z", "Aj<CR>q"),
    ] {
        let mut h = Harness::godot_typing_with(config, "ab\ncd");
        h.type_keys(keys);
        assert_eq!(h.text(), "abZ\ncd", "{config}: {keys}");
    }
    let mut h = Harness::godot_typing_with("inoremap <CR>q Z", "ab\ncd");
    h.type_keys("A<CR>x<Esc>");
    assert_eq!(h.text(), "ab\nx\ncd");
}

/// Shift+Tab after text replays as the key: a level off the replay's line,
/// whose text stays.
#[test]
fn shift_tab_after_text_replays_as_the_key() {
    for (text, keys, after) in [
        ("\tab\n\t\tcd e\nf", "A<S-Tab>x<Esc>j.", "abx\n\tcd ex\nf"),
        (
            "\tab\n\t\tcd e\nf",
            "qaA<S-Tab>x<Esc>qj@a",
            "abx\n\tcd ex\nf",
        ),
        ("\tab\nef gh", "A<S-Tab>x<Esc>j.", "abx\nef ghx"),
        ("\tab\nef gh", "qaA<S-Tab>x<Esc>qj@a", "abx\nef ghx"),
        ("\t\t\tab", "2A<S-Tab>x<Esc>", "\tabxx"),
        ("\tab", "2A<S-Tab>x<Esc>", "abxx"),
        ("\tab\n\tcd", "Ay<S-Tab>x<Esc>j.", "abyx\ncdyx"),
        ("\tab\n\tcd", "qaAy<S-Tab>x<Esc>qj@a", "abyx\ncdyx"),
        ("\tab\n\tcd", "Ay<S-Tab>x<Esc>u", "\tab\n\tcd"),
    ] {
        let mut h = Harness::godot_typing(text);
        h.type_keys(keys);
        assert_eq!(h.text(), after, "{keys} on {text:?}");
    }
}
