//! The catch-up with Godot (`controller::sync`): `pull` and `begin_entry`
//! run as production code on `MockHost`.

use super::mock_host::Harness;
use crate::bridge::port::TextEditorPort;
use crate::controller::perf::{Microseconds, PerfTracker};
use crate::controller::sync::{kind_for, EditClass, SavePoint};
use crate::testing::MockTextEdit;
use vim_core::execution::ExternalEditKind;

/// What `TextEdit::set_text` does with history on: one complex operation
/// that replaces everything, caret to (0, 0).
fn set_text(text: &'static str) -> impl FnOnce(&mut MockTextEdit) {
    move |m| {
        let last = m.get_line_count() - 1;
        let end = m.get_line(last).chars().count() as i32;
        m.begin_complex_operation();
        m.remove_text(0, 0, last, end);
        m.insert_text(text, 0, 0);
        m.end_complex_operation();
        m.set_caret_line(0);
        m.set_caret_column(0);
    }
}

fn append_line(text: &'static str) -> impl FnOnce(&mut MockTextEdit) {
    move |m| {
        let last = m.get_line_count() - 1;
        let end = m.get_line(last).chars().count() as i32;
        m.begin_complex_operation();
        m.insert_text(text, last, end);
        m.end_complex_operation();
    }
}

fn class_of(pulled: crate::controller::sync::Pulled) -> Option<EditClass> {
    pulled.edit.map(|e| e.class)
}

#[test]
fn a_save_with_no_edit_runs_the_save_point_step_only() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    assert_eq!(h.pull_signal(), Default::default(), "nothing moved");
    let version = h.editor().get_version();

    h.godot_save();
    let pulled = h.pull_signal();
    assert_eq!(
        pulled.save_point,
        Some(SavePoint {
            saved_version: version,
            self_tagged: false
        })
    );
    assert_eq!(pulled.edit, None);
    assert_eq!(h.pull_signal().save_point, None, "seen once");
}

#[test]
fn a_text_set_poke_after_its_change_was_pulled_is_dropped() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_edit(set_text("three\nfour"));
    // The next key meets the reload before its deferred `text_set`.
    h.feed("l");
    assert_eq!(h.text(), "three\nfour");
    assert_eq!(class_of(h.text_set_signal()), None, "already pulled");

    h.godot_edit(append_line("\nfive"));
    assert_eq!(class_of(h.pull_signal()), Some(EditClass::Other));
}

#[test]
fn a_text_set_poke_classifies_its_own_change_as_a_reload() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_edit(set_text("three\nfour"));
    assert_eq!(class_of(h.text_set_signal()), Some(EditClass::Reload));
    h.feed("u");
    assert_eq!(
        h.text(),
        "ne\ntwo",
        "a reload Godot can undo is one undo step"
    );
}

/// `j` goes to the column of a caret that moved in the frame of the edit
/// (Vim sets `w_curswant` with every cursor change of a command).
#[test]
fn a_caret_moved_with_the_text_gives_the_next_j_its_column() {
    for before in ["$", "05l"] {
        let mut h = Harness::new("one two three\none two three\none two three");
        h.feed(before);
        h.godot_edit(|m| {
            append_line("\nfour")(m);
            m.set_caret_line(1);
            m.set_caret_column(2);
        });
        assert_eq!(class_of(h.pull_signal()), Some(EditClass::Other));
        h.feed("j");
        assert_eq!(h.caret(), (2, 2), "{before}");
    }
}

#[test]
fn an_edit_that_leaves_the_caret_alone_keeps_the_wanted_column() {
    let mut h = Harness::new("one two\nab\none two three");
    h.feed("$j");
    h.godot_edit(append_line("\nfour"));
    h.pull_signal();
    h.feed("j");
    assert_eq!(h.caret(), (2, 12));
}

/// A trailing space Godot trims on save from under the caret.
#[test]
fn an_edit_that_leaves_the_caret_after_the_line_puts_it_on_the_last_character() {
    let mut h = Harness::new("abc  \ndef");
    h.feed("$");
    h.godot_edit(|m| {
        m.remove_text(0, 3, 0, 5);
        m.set_caret_column(3);
    });
    h.pull_signal();
    assert_eq!(h.caret(), (0, 2));
    h.feed("vd");
    assert_eq!(h.text(), "ab\ndef");
}

#[test]
fn godot_undo_and_redo_are_told_apart_by_version() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_edit(append_line("!"));
    assert_eq!(class_of(h.pull_signal()), Some(EditClass::Other));
    h.godot_edit(MockTextEdit::undo);
    assert_eq!(class_of(h.pull_signal()), Some(EditClass::GodotUndo));
    h.godot_edit(MockTextEdit::redo);
    assert_eq!(class_of(h.pull_signal()), Some(EditClass::GodotRedo));
    h.godot_edit(append_line("?"));
    assert_eq!(class_of(h.pull_signal()), Some(EditClass::Other));
}

#[test]
fn a_noted_host_key_classifies_the_edit_it_makes() {
    for (insert_like, popup_open, want) in [
        (true, false, EditClass::GodotTyping),
        (true, true, EditClass::Completion),
        (false, false, EditClass::Other),
    ] {
        let mut h = Harness::new("one");
        h.feed("A");
        h.note_host_key(insert_like, popup_open);
        h.godot_edit(append_line("x"));
        assert_eq!(
            class_of(h.pull_signal()),
            Some(want),
            "{insert_like} {popup_open}"
        );
    }
}

#[test]
fn a_note_older_than_the_agreed_text_classifies_nothing() {
    let mut h = Harness::new("one");
    h.feed("A");
    h.note_host_key(true, false);
    h.feed("x");
    h.godot_edit(append_line("y"));
    assert_eq!(class_of(h.pull_signal()), Some(EditClass::Other));
}

#[test]
fn godot_typing_is_typed_and_so_is_godot_undo_inside_insert() {
    for (class, outside, inside) in [
        (
            EditClass::Completion,
            ExternalEditKind::Completion,
            ExternalEditKind::Completion,
        ),
        (
            EditClass::GodotUndo,
            ExternalEditKind::HostNotified,
            ExternalEditKind::Typed,
        ),
        (
            EditClass::GodotRedo,
            ExternalEditKind::HostNotified,
            ExternalEditKind::Typed,
        ),
        (
            EditClass::GodotTyping,
            ExternalEditKind::Typed,
            ExternalEditKind::Typed,
        ),
        (
            EditClass::Reload,
            ExternalEditKind::HostNotified,
            ExternalEditKind::HostNotified,
        ),
        (
            EditClass::Other,
            ExternalEditKind::HostNotified,
            ExternalEditKind::HostNotified,
        ),
    ] {
        assert_eq!(kind_for(class, false), outside, "{class:?}");
        assert_eq!(kind_for(class, true), inside, "{class:?} in Insert");
    }
}

#[test]
fn a_popup_key_with_a_pending_insert_prefix_pulls_once() {
    use vim_core::execution::{parse_keys_from_string, VimEngine};
    use vim_core::keymap::{KeyEvent, MappingFlags, MappingKind, MappingMode};
    let mut engine = VimEngine::new();
    engine.map(
        MappingMode::Insert,
        &parse_keys_from_string("jk"),
        vec![KeyEvent::escape()],
        MappingKind::NonRecursive,
        MappingFlags::default(),
    );
    let mut h = Harness::with_engine(engine, "Ob");
    h.feed("A");
    h.feed("j");
    assert!(h.engine().has_pending_mapping());
    let before = h.pulls();
    h.popup_key("<CR>");
    assert_eq!(h.pulls(), before + 1);
    assert_eq!(h.line(0), "Obj", "the prefix flushed before the key");
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "inside an open entry")]
fn a_nested_begin_entry_asserts() {
    Harness::new("one").nested_entry();
}

#[test]
fn a_background_change_is_one_node_at_attach() {
    let mut h = Harness::new("func a():\n\tpass");
    h.feed("x");
    // Save All trims and adds a final newline while the tab is not attached.
    h.godot_edit(append_line("\n"));
    assert_eq!(class_of(h.attach_pull()), Some(EditClass::Other));
    h.feed("u");
    assert_eq!(
        h.text(),
        "unc a():\n\tpass",
        "u takes back Godot's edit alone"
    );
    h.feed("u");
    assert_eq!(h.text(), "func a():\n\tpass");
    assert_eq!(h.drift_nodes(), 0);
}

#[test]
fn a_find_and_replace_reconcile_is_no_drift() {
    let mut h = Harness::new("foo = foo + 1");
    h.feed("w");
    h.godot_edit_notified(|m| {
        m.begin_complex_operation();
        m.remove_text(0, 6, 0, 9);
        m.insert_text("bar", 0, 6);
        m.remove_text(0, 0, 0, 3);
        m.insert_text("bar", 0, 0);
        m.end_complex_operation();
    });
    assert_eq!(h.text(), "bar = bar + 1");
    assert_eq!(h.drift_nodes(), 0);
    assert_eq!(h.drift_warnings(), 0);
}

#[test]
fn an_edit_that_bypasses_pull_is_drift_and_warns_once() {
    let perf = PerfTracker::new(10, Microseconds(1000));
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_edit(append_line("!"));
    h.feed_after_silent_refresh("l");
    assert_eq!(h.drift_nodes(), 1);
    assert!(perf
        .format_report(h.drift_nodes())
        .contains("\n  drift nodes: 1"));
    assert_eq!(h.drift_warnings(), 1);

    h.godot_edit(append_line("?"));
    h.feed_after_silent_refresh("l");
    assert_eq!(h.drift_nodes(), 2);
    assert_eq!(h.drift_warnings(), 1, "one warning per session");
}

/// Replaying a macro that recorded an accepted completion replays the
/// completion as an edit through the engine, so no drift node is made.
#[test]
fn a_macro_replaying_an_accepted_completion_counts_no_drift_node() {
    let mut h = Harness::new("\t\n\t");
    h.feed("qaApri");
    h.accept_completion(|m| {
        m.remove_text(0, 1, 0, 4);
        m.insert_text("print_orphan_nodes()", 0, 1);
        m.set_caret_line(0);
        m.set_caret_column(21);
    });
    h.feed("<Esc>qj@a");
    assert_eq!(h.text(), "\tprint_orphan_nodes()\n\tprint_orphan_nodes()");
    assert_eq!(h.drift_nodes(), 0);
    assert_eq!(h.drift_warnings(), 0);
}

/// Vim's `:earlier {N}f` (`undo.c` `undo_time`): with changes since the
/// last write, `:earlier 1f` goes back to the text that write saved.
#[test]
fn ctrl_s_then_earlier_1f_lands_on_that_save() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_save();
    h.feed("x:earlier 1f<CR>");
    assert_eq!(h.text(), "ne\ntwo");
}

#[test]
fn a_save_that_formats_marks_the_formatted_node() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    // Godot's Save adds a final newline, then tags the saved version.
    h.godot_edit(append_line("\n"));
    h.godot_save();
    h.feed("x:earlier 1f<CR>");
    assert_eq!(h.text(), "ne\ntwo\n");
}

#[test]
fn a_save_during_insert_is_marked_once_the_insert_ends() {
    let mut h = Harness::new("one\ntwo");
    h.feed("Afoo");
    h.godot_save();
    h.feed("<Esc>x");
    assert_eq!(h.steps_to_save(1), Some(1));
    h.feed(":earlier 1f<CR>");
    assert_eq!(h.text(), "onefoo\ntwo");
}

#[test]
fn a_save_during_insert_followed_by_more_typing_is_no_save_point() {
    let mut h = Harness::new("one\ntwo");
    h.feed("Afoo");
    h.godot_save();
    h.feed("bar<Esc>x");
    assert_eq!(h.steps_to_save(1), None, "no node holds the saved text");
}

#[test]
fn a_tag_godot_vim_made_is_no_save_and_is_consumed() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.self_tag();
    h.feed("x");
    assert_eq!(h.steps_to_save(1), None, "the self-tag counts no save");
    h.godot_save();
    h.feed("lx");
    assert_eq!(h.steps_to_save(1), Some(1), "the next real save counts");
}

#[test]
fn e_bang_is_one_undo_node_and_no_save() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    assert_eq!(class_of(h.reload("one\ntwo")), Some(EditClass::Reload));
    assert_eq!(h.text(), "one\ntwo");
    assert_eq!(h.editor().get_version(), h.editor().get_saved_version());
    assert_eq!(h.steps_to_save(1), None);
    h.feed("u");
    assert_eq!(h.text(), "ne\ntwo", "u brings the discarded text back");
}

#[test]
fn earlier_1f_after_e_bang_does_not_land_on_the_reload() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_save();
    h.feed("x");
    h.reload("ne\ntwo");
    h.feed("x");
    assert_eq!(h.steps_to_save(1), Some(3), "past the reload to the save");
    h.feed(":earlier 1f<CR>u");
    assert_eq!(h.text(), "one\ntwo", "landed on the save, not the reload");
}

#[test]
fn an_edit_after_e_bang_is_other_not_reload() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.reload("one\ntwo");
    assert_eq!(
        class_of(h.text_set_signal()),
        None,
        "its own poke is dropped"
    );
    // Find in Files replaces a word in the open tab.
    h.godot_edit(append_line("!"));
    assert_eq!(class_of(h.pull_signal()), Some(EditClass::Other));
}

#[test]
fn a_background_tab_saved_while_away_is_marked_at_attach() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_save();
    assert_eq!(h.attach_pull().edit, None);
    h.feed("x");
    assert_eq!(h.steps_to_save(1), Some(1));
}

#[test]
fn a_background_tab_reloaded_while_away_is_no_save() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_save();
    h.feed("l");
    // Godot reloads the clean tab from disk while it is not attached.
    h.godot_edit(set_text("three\nfour"));
    h.godot_edit(MockTextEdit::tag_saved_version);
    assert_eq!(class_of(h.attach_pull()), Some(EditClass::Reload));
    h.feed("x");
    assert_eq!(h.steps_to_save(1), Some(2), "the save before the reload");
}

/// Vim's `u_undoredo` (`undo.c`): `u` back onto the header the last write
/// saved calls `unchanged`, so `:q` closes.
#[test]
fn u_back_to_the_saved_text_reads_clean() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_save();
    h.feed("x");
    assert!(h.modified());
    h.feed("u");
    assert_eq!(h.text(), "ne\ntwo");
    assert!(!h.modified(), "the tab reads saved");
    assert_eq!(h.resource_writes(), ["ne\ntwo"], "the Script gets the text");
    assert_eq!(h.name_changes(), 1);
    h.feed("<C-r>");
    assert!(h.modified(), "<C-r> leaves the saved text again");
    h.feed("u");
    assert!(!h.modified());
}

/// Vim's `u_unchanged` (`undo.c`): a write flags every other header
/// changed, so only the last write's text reads clean.
#[test]
fn only_the_last_write_reads_clean() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_save();
    h.feed("x");
    h.godot_save();
    h.feed("u");
    assert_eq!(h.text(), "ne\ntwo");
    assert!(h.modified(), "the first write's text is not the file's");
    assert!(h.resource_writes().is_empty());
}

#[test]
fn a_new_change_back_to_the_saved_text_stays_modified() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_save();
    h.feed("ia<BS><Esc>");
    assert_eq!(h.text(), "ne\ntwo");
    assert!(h.modified(), "an edit is no undo");
    assert!(h.resource_writes().is_empty());
}

/// The tag `u` makes is consumed by the next pull as godot-vim's own, so
/// `:earlier {N}f` counts only real writes.
#[test]
fn retag_is_not_a_save() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_save();
    h.feed("xu");
    assert!(!h.modified());
    let pulled = h.pull_signal();
    assert_eq!(
        pulled.save_point,
        Some(SavePoint {
            saved_version: h.editor().get_saved_version(),
            self_tagged: true
        })
    );
    h.feed("x");
    h.godot_save();
    h.feed("x");
    assert_eq!(h.steps_to_save(2), Some(2), "two writes, no third");
    assert_eq!(h.steps_to_save(3), None);
}

#[test]
fn every_undo_command_that_lands_on_the_saved_node_reads_clean() {
    for keys in ["u", ":earlier 1f<CR>", ":earlier 1<CR>", ":undo 1<CR>"] {
        let mut h = Harness::new("one\ntwo");
        h.feed("x");
        h.godot_save();
        h.feed("x");
        h.feed(keys);
        assert_eq!(h.text(), "ne\ntwo", "{keys}");
        assert!(!h.modified(), "{keys}");
    }
    let mut h = Harness::new("one\ntwo");
    h.feed("xx");
    h.godot_save();
    h.feed("u:later 1<CR>");
    assert_eq!(h.text(), "e\ntwo");
    assert!(!h.modified(), ":later");
}

#[test]
fn a_save_inside_an_open_group_is_the_saved_point_once_sealed() {
    let mut h = Harness::new("one\ntwo");
    h.feed("Afoo");
    h.godot_save();
    h.feed("<Esc>xu");
    assert_eq!(h.text(), "onefoo\ntwo");
    assert!(!h.modified());
}

#[test]
fn a_save_inside_an_open_group_then_more_typing_has_no_saved_point() {
    let mut h = Harness::new("one\ntwo");
    h.attach_pull();
    h.feed("Afoo");
    h.godot_save();
    h.feed("bar<Esc>xu");
    assert_eq!(h.text(), "onefoobar\ntwo");
    assert!(h.modified(), "no node holds the saved text");
    h.feed("u");
    assert_eq!(h.text(), "one\ntwo");
    assert!(h.modified(), "the attach point went with the save");
}

#[test]
fn attach_on_a_clean_buffer_makes_the_root_the_saved_point() {
    let mut h = Harness::new("one\ntwo");
    h.attach_pull();
    h.feed("xu");
    assert!(!h.modified());
    let mut h = Harness::new("one\ntwo");
    h.feed("xu");
    assert!(h.modified(), "no attach, no saved point");
}

/// Neovim marks a reload as a clean point with no save number.
#[test]
fn e_bang_then_u_then_redo() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.reload("one\ntwo");
    assert!(!h.modified());
    h.feed("u");
    assert_eq!(h.text(), "ne\ntwo");
    assert!(h.modified());
    h.feed("<C-r>");
    assert_eq!(h.text(), "one\ntwo");
    assert!(!h.modified(), "back on the reload");
    assert_eq!(h.steps_to_save(1), None, "still no save");
}

fn reload_without_history(text: &'static str, tag: bool) -> impl FnOnce(&mut MockTextEdit) {
    move |m| {
        set_text(text)(m);
        m.clear_undo_history();
        if tag {
            m.tag_saved_version();
        }
    }
}

#[test]
fn the_fence_makes_the_root_the_saved_point_when_clean() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_edit(reload_without_history("three\nfour", true));
    assert!(h.pull_signal().edit.is_some_and(|e| e.fenced));
    h.feed("xu");
    assert_eq!(h.text(), "three\nfour");
    assert!(!h.modified());
}

#[test]
fn the_fence_clears_the_saved_point_when_dirty() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_save();
    h.feed("l");
    h.godot_edit(reload_without_history("three\nfour", false));
    assert!(h.pull_signal().edit.is_some_and(|e| e.fenced));
    h.feed("xu");
    assert!(h.modified());
}

#[test]
fn godot_undo_onto_the_saved_version_writes_the_resource_only() {
    let mut h = Harness::new("one\ntwo");
    h.feed(":vimdebug godotundo off<CR>");
    h.feed("x");
    h.godot_save();
    h.feed("x");
    h.godot_undo();
    h.feed("l");
    assert_eq!(h.text(), "ne\ntwo");
    assert!(!h.modified(), "Godot reads clean by itself");
    assert_eq!(h.resource_writes(), ["ne\ntwo"]);
    assert_eq!(h.name_changes(), 0);
}

/// Opening a resource clears Godot's history after `set_text`
/// (`set_edited_resource`): a reload, never a save, so `:earlier 1f` has
/// no write to go back to.
#[test]
fn a_reload_that_clears_the_history_is_no_save() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_edit(reload_without_history("three\nfour", true));
    h.text_set_without_history();
    h.feed("xx");
    assert_eq!(h.steps_to_save(1), None, "the reload is no save");
    h.feed("uu");
    assert_eq!(h.text(), "three\nfour");
    assert!(!h.modified(), "the reloaded text is the saved point");
}

#[test]
fn a_reload_that_clears_the_history_with_the_same_text_is_no_save() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_edit(reload_without_history("ne\ntwo", true));
    h.text_set_without_history();
    h.feed("x");
    assert_eq!(h.steps_to_save(1), None, "the reload is no save");
    h.feed("u");
    assert!(!h.modified(), "the reloaded text is the saved point");
}

/// The same reload pulled by a key before its deferred `text_set`.
#[test]
fn a_fence_pulled_before_its_text_set_is_no_save() {
    let mut h = Harness::new("one\ntwo");
    h.feed("x");
    h.godot_edit(reload_without_history("three\nfour", true));
    h.feed("xx");
    h.text_set_without_history();
    assert_eq!(h.steps_to_save(1), None, "the fence is no save");
    h.feed("uu");
    assert_eq!(h.text(), "three\nfour");
    assert!(
        !h.modified(),
        "the late text_set keeps the fence's saved point"
    );
}
