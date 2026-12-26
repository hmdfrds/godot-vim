//! The time of undo nodes (`state::undo_clock`) on `MockHost`: every path that
//! makes a node, and the commands that go by time.

use super::mock_host::Harness;
use crate::bridge::port::TextEditorPort;
use crate::testing::MockTextEdit;

const NINE: u64 = 9 * 3600;

fn attached_at(time: u64, text: &str) -> Harness {
    at(Harness::new(text), time)
}

fn at(mut h: Harness, time: u64) -> Harness {
    h.set_time(time);
    h.attach_pull();
    h
}

/// The times of the changes, oldest first.
fn times(h: &Harness) -> Vec<u64> {
    let snapshot = h.engine().undo_tree().snapshot();
    snapshot.nodes[1..].iter().map(|n| n.timestamp).collect()
}

/// The time now, as the next entry reads it.
fn now(h: &mut Harness) -> u64 {
    h.pull_signal();
    h.engine().state().undo_timestamp_hint()
}

fn bar(h: &Harness) -> String {
    h.status().text().unwrap_or_default().to_owned()
}

#[test]
fn typed_change_gets_the_time() {
    let mut h = attached_at(NINE, "abc");
    h.set_time(NINE + 5);
    h.feed("x");
    h.set_time(NINE + 8);
    h.feed("x");
    assert_eq!(times(&h), [NINE + 5, NINE + 8]);
}

/// The node is made by the key that ends the Insert.
#[test]
fn godot_typed_insert_gets_the_time() {
    let mut h = at(Harness::godot_typing("abc"), NINE);
    h.type_keys("ifoo");
    h.set_time(NINE + 30);
    h.type_keys("<Esc>");
    assert_eq!(h.text(), "fooabc");
    assert_eq!(times(&h), [NINE + 30]);
}

#[test]
fn pulled_godot_edit_gets_the_time() {
    let mut h = attached_at(NINE, "abc");
    h.set_time(NINE + 5);
    h.godot_edit_notified(|m| m.insert_text("Z", 0, 0));
    assert_eq!(times(&h), [NINE + 5], "the signal's pull");

    h.godot_edit(|m| m.insert_text("Y", 0, 0));
    h.set_time(NINE + 9);
    h.feed("l");
    assert_eq!(times(&h), [NINE + 5, NINE + 9], "the next key's pull");
}

#[test]
fn pulled_godot_undo_gets_the_time() {
    let mut h = attached_at(NINE, "abc");
    h.feed(":vimdebug godotundo off<CR>");
    h.feed("x");
    h.set_time(NINE + 7);
    h.godot_undo();
    assert_eq!(h.text(), "abc");
    assert_eq!(times(&h), [NINE, NINE + 7]);
}

#[test]
fn macro_nodes_get_the_time() {
    let mut h = attached_at(NINE, "abcdef");
    h.feed("qqifoo<C-o>x<Esc><Esc>q");
    let recorded = times(&h).len();
    h.set_time(NINE + 40);
    h.feed("@q");
    let times = times(&h);
    assert!(times.len() > recorded, "{times:?}");
    assert!(times[..recorded].iter().all(|&t| t == NINE), "{times:?}");
    assert!(
        times[recorded..].iter().all(|&t| t == NINE + 40),
        "{times:?}"
    );
}

#[test]
fn normal_command_nodes_get_the_time() {
    let mut h = attached_at(NINE, "abc\nabc");
    h.set_time(NINE + 3);
    h.feed(":%norm x<CR>");
    assert_eq!(h.text(), "bc\nbc");
    let times = times(&h);
    assert!(!times.is_empty() && times.iter().all(|&t| t == NINE + 3));
}

/// What changed while another tab was current, `:e!`, and a reload that drops
/// Godot's history.
#[test]
fn attach_and_reload_make_no_node_without_time() {
    let mut h = attached_at(NINE, "abc def");
    h.feed("x");
    h.leave_buffer();
    h.godot_edit(|m| m.insert_text("Z", 0, 0));
    h.set_time(NINE + 10);
    h.attach_pull();
    assert_eq!(times(&h), [NINE, NINE + 10]);

    h.set_time(NINE + 20);
    h.reload("from disk");
    assert_eq!(times(&h), [NINE, NINE + 10, NINE + 20]);

    h.godot_edit(|m| {
        m.insert_text("Y", 0, 0);
        m.clear_undo_history();
    });
    h.text_set_without_history();
    assert!(times(&h).is_empty(), "the reload dropped the tree");
    h.set_time(NINE + 30);
    h.feed("x");
    assert_eq!(times(&h), [NINE + 30]);
}

/// The recovery runs outside an entry. It drops the open group and makes no
/// node.
#[test]
fn a_recovery_in_insert_makes_no_node() {
    let mut h = attached_at(NINE, "abc");
    h.feed("xifoo");
    h.emergency_reset();
    assert_eq!(times(&h), [NINE], "the x alone");
}

/// undo.c `undo_time()`: the change closest to the time wanted, counted from
/// one second after the last change (`u_savecommon()`).
#[test]
fn earlier_10s_takes_back_the_newer_change() {
    let mut h = attached_at(NINE, "abc");
    h.feed("x");
    h.set_time(NINE + 20);
    h.feed("x");
    h.feed(":earlier 10s<CR>");
    assert_eq!(h.text(), "bc");
    assert_eq!(bar(&h), "1 change; before #2");
    h.feed(":later 10s<CR>");
    assert_eq!(h.text(), "c");
}

/// The first change is 3 seconds from the time wanted and the second 9, so
/// `undo_time()` stops above the first.
#[test]
fn earlier_10s_after_12s_takes_back_both_changes() {
    let mut h = attached_at(NINE, "abc");
    h.feed("x");
    h.set_time(NINE + 12);
    h.feed("x");
    h.feed(":earlier 10s<CR>");
    assert_eq!(h.text(), "abc");
}

#[test]
fn earlier_minutes_and_hours() {
    let changed = || {
        let mut h = attached_at(NINE, "abcd");
        h.feed("x");
        h.set_time(NINE + 4000);
        h.feed("x");
        h.set_time(NINE + 4400);
        h.feed("x");
        h
    };
    for (command, text) in [
        (":earlier 1m<CR>", "cd"),
        (":earlier 5m<CR>", "bcd"),
        (":earlier 1h<CR>", "abcd"),
    ] {
        let mut h = changed();
        h.feed(command);
        assert_eq!(h.text(), text, "{command}");
        h.feed(":later 2h<CR>");
        assert_eq!(h.text(), "d", "{command}, later");
    }
}

#[test]
fn earlier_time_before_all_changes() {
    let mut h = attached_at(NINE, "abc");
    h.feed("x");
    h.set_time(NINE + 20);
    h.feed("x");
    h.feed(":earlier 100h<CR>");
    assert_eq!(h.text(), "abc");
    assert!(!h.modified());
}

#[test]
fn clock_never_goes_back() {
    let mut h = attached_at(NINE, "abc");
    h.set_time(NINE - 3600);
    assert_eq!(now(&mut h), NINE);
    h.feed("x");
    assert_eq!(times(&h), [NINE]);
    h.set_time(NINE + 1);
    assert_eq!(now(&mut h), NINE + 1);
}

/// The time of day is read for the first entry only; later times come from
/// the Unix second.
#[test]
fn time_of_day_is_read_once() {
    let mut h = attached_at(NINE, "abcdef");
    h.set_time(NINE + 5);
    h.feed("x");
    h.set_time(NINE + 9);
    h.feed("x");
    assert_eq!(times(&h), [NINE + 5, NINE + 9]);
    assert_eq!(h.time_of_day_reads(), 1);
}

/// vim-core takes a time of 0 for none.
#[test]
fn clock_is_never_zero() {
    let mut h = attached_at(0, "abc");
    h.feed("x");
    assert_eq!(times(&h), [1]);
}

#[test]
fn undolist_prints_the_time_of_day() {
    let clock = |h: &mut Harness| {
        h.feed(":undolist<CR>");
        bar(h).split_whitespace().last().unwrap_or("").to_owned()
    };
    let mut h = attached_at(0, "abc");
    h.set_time(14 * 3600 + 5 * 60 + 9);
    h.feed("x");
    assert_eq!(clock(&mut h), "14:05:09");
    // The day it was first read goes on.
    h.set_time(24 * 3600 + 10 * 60 + 5);
    h.feed("x");
    assert_eq!(clock(&mut h), "24:10:05");
}

/// The clock is in the shell state, which goes from tab to tab.
#[test]
fn two_buffers_share_the_clock() {
    let mut first = attached_at(NINE, "abc");
    first.feed(":vimdebug clock +100<CR>");
    let state = std::mem::take(first.shell_state_mut());
    let mut second = Harness::new("def");
    *second.shell_state_mut() = state;
    second.set_time(NINE + 1);
    second.feed("x");
    assert_eq!(times(&second), [NINE + 101]);
}

#[test]
fn vimdebug_clock_moves_the_time_on() {
    let mut h = attached_at(NINE, "abc");
    h.feed("x:vimdebug clock<CR>");
    assert_eq!(bar(&h), "clock 09:00:00 offset=0");
    h.feed(":vimdebug clock +100<CR>");
    assert_eq!(bar(&h), "clock 09:01:40 offset=100");
    h.feed("x");
    assert_eq!(times(&h), [NINE, NINE + 100]);
    h.feed(":earlier 50s<CR>");
    assert_eq!(h.text(), "bc");

    for arg in ["-5", "5", "+", "+-5", "+x"] {
        h.feed(&format!(":vimdebug clock {arg}<CR>"));
        assert!(bar(&h).starts_with("E474: "), "{arg}: {}", bar(&h));
    }
    assert_eq!(now(&mut h), NINE + 100);
}

/// A completion accepted with the popup open is a change of its own.
#[test]
fn accepted_completion_gets_the_time() {
    let mut h = attached_at(NINE, "pri");
    h.set_time(NINE + 4);
    h.feed("x");
    h.accept_completion(|m: &mut MockTextEdit| m.insert_text("nt()", 0, 2));
    assert_eq!(times(&h), [NINE + 4, NINE + 4]);
}
