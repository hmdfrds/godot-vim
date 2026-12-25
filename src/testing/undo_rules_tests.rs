//! The undo store's rules end to end: keys through the real engine and the
//! real dispatch (`MockHost`), `u` checked against the text.

use super::mock_host::Harness;
use vim_core::primitives::Mode;

/// A register's keys are not typed, so `@q` syncs undo once
/// (getchar.c `gotchars()`, `may_sync_undo()`): one `u` undoes the replay.
#[test]
fn u_after_a_macro_undoes_the_replay() {
    let mut h = Harness::new("abc\ndef\nghi");
    h.feed("qqxjq@q");
    assert_eq!(h.text(), "bc\nef\nghi");

    h.feed("u");
    assert_eq!(h.text(), "bc\ndef\nghi");
    assert_eq!(h.caret(), (1, 0));
    h.feed("u");
    assert_eq!(h.text(), "abc\ndef\nghi");
    assert_eq!(h.orphaned_undo_groups(), 0);
}

#[test]
fn u_after_a_counted_macro_undoes_every_replay() {
    let mut h = Harness::new("abc\ndef\nghi\njkl\nmno");
    h.feed("qqxjq3@q");
    assert_eq!(h.text(), "bc\nef\nhi\nkl\nmno");

    h.feed("u");
    assert_eq!(h.text(), "bc\ndef\nghi\njkl\nmno");
    assert_eq!(h.orphaned_undo_groups(), 0);
}

/// The replay reports the node it did not create; its snapshot stays.
#[test]
fn u_after_a_macro_that_only_moves_undoes_the_change_before_it() {
    let mut h = Harness::new("abc\ndef\nghi");
    h.feed("xqqjq@q");
    assert_eq!(h.caret(), (2, 0));

    h.feed("u");
    assert_eq!(h.text(), "abc\ndef\nghi");
    assert_eq!(h.caret(), (0, 0));
}

/// The session began after the last character, where Normal has no caret
/// (undo.c `u_undoredo()`, `check_cursor()`).
#[test]
fn u_after_an_append_puts_the_caret_on_the_last_character() {
    for (keys, text) in [
        ("x", "foo\nba\nend"),
        ("iZ<Esc>", "foo\nbaZz\nend"),
        ("ciwZ<Esc>", "foo\nZ\nend"),
        ("vd", "foo\nba\nend"),
        ("rZ", "foo\nbaZ\nend"),
    ] {
        let mut h = Harness::new("foo\nbaz\nend");
        h.feed("jAqux<Esc>u");
        assert_eq!((h.caret(), h.engine_cursor()), ((1, 2), (1, 2)));
        h.feed(keys);
        assert_eq!(h.text(), text, "{keys}");
    }
    let mut h = Harness::new("a\u{e9}");
    h.feed("Aqux<Esc>u");
    assert_eq!(h.caret(), (0, 1), "a character of two bytes");
    let mut h = Harness::new("a\n\nb");
    h.feed("jAqux<Esc>u");
    assert_eq!(h.caret(), (1, 0), "an empty line");
}

/// Insert goes on after `<C-o>u`, so its caret may stay after the last
/// character (`restart_edit`).
#[test]
fn insert_ctrl_o_u_keeps_the_caret_after_the_line() {
    for text in ["foo\nbaz\nend", "foo\nbaz"] {
        let mut h = Harness::new(text);
        h.feed("jAqux<C-o>u");
        assert_eq!((h.text().as_str(), h.mode()), (text, Mode::Insert));
        assert_eq!(h.caret(), (1, 3), "{text:?}");
        h.feed("Z<Esc>");
        assert_eq!(h.line(1), "bazZ");
    }
}

/// Insert `<C-o>` runs one command in Normal while the Insert group stays
/// open: the host keeps the session's start text.
#[test]
fn insert_ctrl_o_keeps_the_session() {
    let mut h = Harness::new("abc");
    h.feed("lifoo<C-o>");
    assert_eq!(h.mode(), Mode::Normal);
    assert_eq!(h.orphaned_undo_groups(), 0);

    h.feed("xbar<Esc>");
    assert_eq!(h.text(), "afoobarc");
    assert_eq!(h.orphaned_undo_groups(), 0);
}

/// A `guu` that changes nothing gets a node after `:set ul=1` pruned the
/// first: `u` on it must not replay the old node's `x`.
#[test]
fn recycled_id_is_not_kept() {
    let mut h = Harness::new("abc");
    h.feed("xu");
    h.feed(":set ul=1<CR>");
    h.feed(":norm x<CR>guu");
    assert_eq!(h.text(), "bc");

    h.feed("u");
    assert_eq!(h.text(), "bc", "the guu node changes nothing");
    h.feed("u");
    assert_eq!(h.text(), "abc");
    assert_eq!(h.orphaned_undo_groups(), 0);
}

/// `:normal`'s keys are not typed, so undo is not synced between them
/// (getchar.c `may_sync_undo()`): one `u` takes the command back.
#[test]
fn normal_is_one_undo_step() {
    let mut h = Harness::new("abc\nabc\nabc");
    h.feed(":%norm xx<CR>");
    assert_eq!(h.text(), "c\nc\nc");
    h.feed("u");
    assert_eq!(h.text(), "abc\nabc\nabc");
    h.feed("<C-r>");
    assert_eq!(h.text(), "c\nc\nc");
    assert_eq!(h.orphaned_undo_groups(), 0);
}

/// `guu` on a lowercase line makes a node that changes nothing; its `u`
/// must push no Godot step, or Godot chains the second `x` to the first and
/// Ctrl+Z takes both.
#[test]
fn identity_undo_pushes_no_godot_step() {
    let mut h = Harness::new("abc");
    h.feed("xxguuu");
    assert_eq!(h.text(), "c");

    h.godot_undo();
    assert_eq!(h.text(), "bc", "only the second x undone");
    assert_eq!(h.editor().empty_complex_pairs(), 0);
}

/// The same for `<C-r>` of a node that changes nothing.
#[test]
fn identity_redo_pushes_no_godot_step() {
    let mut h = Harness::new("abc");
    h.feed("xxguuu<C-r>");
    assert_eq!(h.text(), "c");

    h.godot_undo();
    assert_eq!(h.text(), "bc", "only the second x undone");
    assert_eq!(h.editor().empty_complex_pairs(), 0);
}

/// An Insert that types nothing makes no undo step (undo.c: only
/// `u_savecommon()`, before a change, starts one), so `u` undoes the `x`.
#[test]
fn u_after_an_empty_insert_undoes_the_change_before_it() {
    let mut h = Harness::new("abc");
    h.feed("xi<Esc>");
    assert_eq!(h.text(), "bc");

    h.feed("u");
    assert_eq!(h.text(), "abc");
    assert_eq!(h.orphaned_undo_groups(), 0);
    assert_eq!(h.editor().empty_complex_pairs(), 0);

    h.godot_undo();
    assert_eq!(h.text(), "bc", "Ctrl+Z takes back the u alone");
}

/// A pass that opens or closes a Vim undo group, or moves through the tree,
/// ends Godot's edit action after its commit; a motion does not. A pass
/// that changes the text also closes it before its first change and after
/// its last (`PassUndo`).
#[test]
fn boundary_closes_godot_action() {
    let mut h = Harness::new("abc\ndef");
    for (keys, closes) in [
        ("l", 0),
        ("x", 3),
        ("i", 1),
        ("z", 2),
        ("<Esc>", 1),
        ("u", 3),
        ("<C-r>", 3),
        ("j", 0),
    ] {
        let before = h.editor().godot_action_closes();
        h.feed(keys);
        assert_eq!(h.editor().godot_action_closes() - before, closes, "{keys}");
    }
    assert_eq!(h.text(), "azc\ndef");
}

/// A replay drains key by key, each key its own dispatch; Godot's undo
/// takes the whole pass back in one step, as `u` does.
#[test]
fn ctrl_z_after_a_macro_undoes_the_whole_replay() {
    let mut h = Harness::new("abc\nabc\nabc\nabc");
    h.feed("qqxjxqj@q");
    assert_eq!(h.text(), "bc\nbc\nbc\nbc");
    h.godot_undo();
    assert_eq!(h.text(), "bc\nbc\nabc\nabc");
    assert_eq!(h.editor().empty_complex_pairs(), 0);
}

#[test]
fn ctrl_z_after_dot_of_a_change_undoes_the_repeat() {
    let mut h = Harness::new("one two\none two");
    h.feed("cwfoo(<Esc>j0.");
    assert_eq!(h.text(), "foo( two\nfoo( two");
    h.godot_undo();
    assert_eq!(h.text(), "foo( two\none two");
    assert_eq!(h.editor().empty_complex_pairs(), 0);
}

/// `.` types a Backspace again at the start of the text, where it deletes
/// nothing: Godot's undo still takes one change, not two.
#[test]
fn a_repeated_backspace_with_nothing_to_delete_opens_no_operation() {
    let mut h = Harness::new("wxyz");
    h.editor_mut()
        .set_godot_types(crate::testing::GodotTypes::gdscript(false, 4));
    h.attach_pull();
    h.type_keys("xli<BS><Esc>");
    assert_eq!((h.text().as_str(), h.caret()), ("yz", (0, 0)));
    h.type_keys(".");
    assert_eq!(h.text(), "yz");
    assert_eq!(h.editor().empty_complex_pairs(), 0);
    h.godot_undo();
    assert_eq!(h.text(), "xyz");
}

/// A pass that changes nothing opens no Godot operation.
#[test]
fn a_pass_without_a_change_opens_no_operation() {
    let mut h = Harness::new("abc\ndef");
    h.feed("jkllqqjq@q");
    assert_eq!(h.editor().empty_complex_pairs(), 0);
    assert_eq!(h.editor().complex_depth(), 0);
}

/// Each stream undoes to the saved text and redoes in Vim's steps, and the
/// saved marker follows, whether the engine or Godot types. `<C-o>` syncs
/// undo on both sides (edit.c `edit()` sets `arrow_used` when Insert
/// restarts, getchar.c `may_sync_undo()`); the keys of a register or of
/// `:normal` are not typed and sync nothing; an undo in a replay first
/// commits what the replay did (undo.c `u_undo()`, `undo_time()`). `g-` goes
/// to the change before by number, also one left behind on another branch
/// (`undo_time()`).
#[test]
fn each_stream_undoes_and_redoes_in_vims_steps() {
    // (keys, the text after them and after each u)
    let rows: &[(&str, &[&str])] = &[
        (
            "ifoo<C-o>xbar<Esc>",
            &["foobarbcdef", "foobcdef", "fooabcdef", "abcdef"],
        ),
        (
            "ifoo<C-o>2xbar<Esc>",
            &["foobarcdef", "foocdef", "fooabcdef", "abcdef"],
        ),
        ("ifoo<C-o>x<Esc>", &["foobcdef", "fooabcdef", "abcdef"]),
        (":norm xxp<CR>", &["cbdef", "abcdef"]),
        (":norm A;<CR>", &["abcdef;", "abcdef"]),
        (
            "ifoo<C-o>:norm A;<CR>bar<Esc>",
            &["fooabcdefbar;", "fooabcdef;", "fooabcdef", "abcdef"],
        ),
        // A replay that starts with an undo: the undo is not its change.
        ("x:norm ux<CR>", &["bcdef", "abcdef"]),
        ("xx:norm ux<CR>", &["cdef", "bcdef", "abcdef"]),
        ("xqquxq@q", &["bcdef", "abcdef"]),
        ("x:norm uiQ<CR>", &["Qabcdef", "abcdef"]),
        ("3x", &["def", "abcdef"]),
        ("3iab<Esc>", &["ababababcdef", "abcdef"]),
        ("qqxxuq", &["bcdef", "abcdef"]),
        ("qqxxuq@q", &["bcdef", "abcdef"]),
        ("xqqxg-q@q", &["cdef", "bcdef", "abcdef"]),
        ("qqxu<C-r>q@q", &["cdef", "bcdef", "abcdef"]),
        ("qqxq3@q", &["ef", "bcdef", "abcdef"]),
        ("qqxq:norm @q<CR>", &["cdef", "bcdef", "abcdef"]),
        (
            "qqifoo<C-o>xbar<Esc>q@q",
            &[
                "foobafoobarbcdef",
                "foobarbcdef",
                "foobcdef",
                "fooabcdef",
                "abcdef",
            ],
        ),
    ];
    for godot_types in [false, true] {
        for &(keys, texts) in rows {
            let what = format!("{keys}, Godot types: {godot_types}");
            let mut h = if godot_types {
                Harness::godot_typing("abcdef")
            } else {
                Harness::new("abcdef")
            };
            h.attach_pull();
            if godot_types {
                h.type_keys(keys);
            } else {
                h.feed(keys);
            }
            assert_eq!(h.text(), texts[0], "{what}");
            assert!(h.modified(), "{what}");
            for text in &texts[1..] {
                h.feed("u");
                assert_eq!(h.text(), *text, "{what}: u");
            }
            assert!(!h.modified(), "{what}: undone to the saved text");
            for text in texts.iter().rev().skip(1) {
                h.feed("<C-r>");
                assert_eq!(h.text(), *text, "{what}: redo");
            }
            assert!(h.modified(), "{what}: redone");
            assert_eq!(h.orphaned_undo_groups(), 0, "{what}");
        }
    }
}
