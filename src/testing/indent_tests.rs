//! `expandtab`, `shiftwidth` and `tabstop` follow Godot
//! (`controller::indent`) through real entries on `MockHost`.

use super::mock_host::Harness;
use crate::controller::indent::{refusal_message, Indent};
use crate::types::StatusMessage;
use vim_core::execution::VimEngine;

const GODOT: Indent = Indent {
    expandtab: false,
    shiftwidth: 4,
    tabstop: 4,
};

fn refused(names: &[&str], edited: bool) -> StatusMessage {
    StatusMessage::Error(refusal_message(names, edited).as_str().into())
}

fn with_config(text: &str, buffer: &str) -> Harness {
    let mut engine = VimEngine::new();
    let _ = crate::config::source_text(&mut engine, text);
    Harness::with_engine(engine, buffer)
}

#[test]
fn set_sw_is_restored_with_one_message_on_its_key() {
    let mut h = Harness::new("a\nb");
    h.feed(":set sw=2<CR>");
    assert_eq!(h.engine_indent(), GODOT);
    assert_eq!(h.status(), &refused(&["shiftwidth"], false));
    h.feed("j");
    assert_eq!(h.status(), &StatusMessage::None, "said once");
}

#[test]
fn setting_the_value_godot_has_is_silent() {
    let mut h = Harness::new("a");
    h.feed(":set ts=4<CR>");
    assert_eq!(h.engine_indent(), GODOT);
    assert_eq!(h.status(), &StatusMessage::None);
}

#[test]
fn setlocal_et_is_restored() {
    let mut h = Harness::new("a");
    h.feed(":setlocal et<CR>");
    assert_eq!(h.engine_indent(), GODOT);
    assert_eq!(h.status(), &refused(&["expandtab"], false));
}

/// vim-core keeps `shiftwidth` at least 1 (`vim_options.rs`
/// `set_shiftwidth`), so `sw=0` lands as 1 and is refused like any other.
#[test]
fn set_sw_0_is_restored() {
    let mut h = Harness::new("a");
    h.feed(":set sw=0<CR>");
    assert_eq!(h.engine_indent(), GODOT);
    assert_eq!(h.status(), &refused(&["shiftwidth"], false));
}

#[test]
fn several_options_in_one_command_share_one_message() {
    let mut h = Harness::new("a");
    h.feed(":set et sw=2 ts=2<CR>");
    assert_eq!(h.engine_indent(), GODOT);
    assert_eq!(
        h.status(),
        &refused(&["expandtab", "shiftwidth", "tabstop"], false)
    );
}

#[test]
fn a_code_edit_indent_change_is_adopted_silently_at_the_next_entry() {
    let mut h = Harness::new("a\nb");
    let spaces = Indent {
        expandtab: true,
        shiftwidth: 2,
        tabstop: 2,
    };
    h.set_godot_indent(spaces);
    h.feed("j");
    assert_eq!(h.engine_indent(), spaces);
    assert_eq!(h.status(), &StatusMessage::None);
    h.feed(">>");
    assert_eq!(h.line(1), "  b", "the shift uses Godot's new indent");
}

/// Known limit: inside one pass the engine uses what `:set` wrote, so a
/// mapping that sets `sw` and shifts in the same keystroke shifts by the
/// refused value once. The message says so, and `u` undoes it.
#[test]
fn within_one_pass_the_refused_value_applies_once() {
    let mut h = with_config("nnoremap Q :set sw=2<CR>>>", "a");
    h.feed("Q");
    assert_eq!(h.line(0), "  a");
    assert_eq!(h.engine_indent(), GODOT);
    assert_eq!(h.status(), &refused(&["shiftwidth"], true));
    h.feed("u");
    assert_eq!(h.text(), "a");
    h.feed(">>");
    assert_eq!(h.line(0), "\ta", "restored for the next key");
}

#[test]
fn a_set_from_a_mapping_resolved_by_timeout_is_restored_on_that_pass() {
    let mut h = with_config("nnoremap Q :set sw=2<CR>\nnnoremap QQ x", "a");
    h.feed("Q");
    assert_eq!(h.status(), &StatusMessage::None, "still pending");
    h.timeout();
    assert_eq!(h.engine_indent(), GODOT);
    assert_eq!(h.status(), &refused(&["shiftwidth"], false));
}

/// A `:source` runs between entries; the next key takes Godot's indent back
/// without blaming that key. The load itself reports the line.
#[test]
fn a_config_sourced_between_entries_is_followed_silently() {
    let mut h = Harness::new("a\nb");
    h.source_between_entries("set sw=2 et");
    h.feed("j");
    assert_eq!(h.engine_indent(), GODOT);
    assert_eq!(h.status(), &StatusMessage::None);
}

#[test]
fn a_query_is_silent() {
    let mut h = Harness::new("a");
    h.feed(":set sw?<CR>");
    assert_eq!(h.engine_indent(), GODOT);
    assert!(
        !matches!(h.status(), StatusMessage::Error(_)),
        "{:?}",
        h.status()
    );
}
