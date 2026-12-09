//! The panel layer's script editor keys, run as engine mappings.

use super::mock_host::Harness;
use crate::actions::bind::{editor_keys, index_with_preset, EditorKey};
use crate::actions::specs;
use crate::controller::EditorKeyMappings;
use crate::types::StatusMessage;
use vim_core::execution::{ConfigText, HostRequest, TrustAll, VimEngine};
use vim_core::keymap::KeyEvent;
use vim_core::primitives::Mode;

fn preset_keys() -> Vec<EditorKey> {
    let registry = specs::registry();
    editor_keys(&index_with_preset(&registry), &registry).keys
}

fn ran(h: &Harness) -> Vec<String> {
    h.requests()
        .iter()
        .filter_map(|r| match r {
            HostRequest::RunAction { name, .. } => Some(name.to_string()),
            _ => None,
        })
        .collect()
}

fn source(engine: &mut VimEngine, config: &str) {
    let _ = engine.source_script(ConfigText::new("test.vim", config), &mut TrustAll::new());
}

/// The preset installed on an engine that loaded `config` first.
fn with_preset(config: &str, text: &str) -> (Harness, EditorKeyMappings, Vec<EditorKey>) {
    let mut engine = VimEngine::new();
    source(&mut engine, config);
    let mut mappings = EditorKeyMappings::default();
    let acting = mappings.install(&mut engine, &preset_keys());
    (Harness::with_engine(engine, text), mappings, acting)
}

fn focus(action: &str) -> Vec<String> {
    vec![format!("godotvim.focus.{action}")]
}

#[test]
fn a_preset_chord_in_normal_mode_runs_its_action_and_leaves_the_text() {
    let (mut h, mut m, acting) = with_preset("", "one\ntwo");
    assert_eq!(acting.len(), 4);
    h.feed_with_editor_keys("<C-l>", &mut m);
    assert_eq!(ran(&h), focus("right"));
    assert_eq!(h.text(), "one\ntwo");
    assert_eq!(h.mode(), Mode::Normal);
    assert_eq!(h.status(), &StatusMessage::None);
}

#[test]
fn no_mapping_is_left_between_keys() {
    let (h, _, _) = with_preset("", "one");
    assert!(!h.engine().could_start_mapping(KeyEvent::ctrl('h')));
}

#[test]
fn a_count_before_the_chord_is_used_up_by_the_mapping() {
    let (mut h, mut m, _) = with_preset("", "abcdef");
    h.feed_with_editor_keys("2<C-l>x", &mut m);
    assert_eq!(ran(&h), focus("right"));
    assert_eq!(h.text(), "bcdef", "x deletes one character, not two");
}

#[test]
fn a_register_before_the_chord_still_reaches_the_mapping() {
    let (mut h, mut m, _) = with_preset("", "one");
    h.feed_with_editor_keys("\"a<C-h>", &mut m);
    assert_eq!(ran(&h), focus("left"));
}

#[test]
fn the_mapping_is_normal_mode_only() {
    let (mut h, mut m, _) = with_preset("", "one\ntwo");
    h.feed_with_editor_keys("i<C-h><Esc>", &mut m);
    h.feed_with_editor_keys("v<C-h><Esc>", &mut m);
    assert_eq!(ran(&h), Vec::<String>::new());
}

#[test]
fn after_an_operator_the_chord_is_the_engines_motion() {
    let (mut h, mut m, _) = with_preset("", "one\ntwo\nthree");
    h.feed_with_editor_keys("d<C-j>", &mut m);
    assert_eq!(ran(&h), Vec::<String>::new());
    assert_eq!(h.text(), "three");
}

#[test]
fn mid_command_the_chord_is_the_engines() {
    let (mut h, mut m, _) = with_preset("", "one\ntwo");
    h.feed_with_editor_keys("<C-w><C-h>", &mut m);
    h.feed_with_editor_keys("g<C-h><Esc>", &mut m);
    assert_eq!(ran(&h), Vec::<String>::new());
}

#[test]
fn a_finished_or_cancelled_command_leaves_the_chord_to_the_mapping() {
    for keys in ["dd", "yy", "d<Esc>", "g<Esc>", "q<Esc>", "qa"] {
        let (mut h, mut m, _) = with_preset("", "one\ntwo\nthree");
        h.feed_with_editor_keys(keys, &mut m);
        let text = h.text();
        h.feed_with_editor_keys("<C-k>", &mut m);
        assert_eq!(ran(&h), focus("up"), "{keys}");
        assert_eq!(h.text(), text, "{keys}");
    }
}

#[test]
fn a_recursive_mapping_through_an_operator_gets_the_engines_key() {
    let (mut h, mut m, _) = with_preset("nmap Q d<C-h>", "\tabcd");
    h.feed_with_editor_keys("llQ", &mut m);
    assert_eq!(ran(&h), Vec::<String>::new());
    assert_eq!(h.text(), "\tbcd", "d<C-h> deletes the a before the caret");
}

#[test]
fn a_recursive_mapping_to_the_chord_gets_the_engines_key() {
    let (mut h, mut m, _) = with_preset("nmap Q <C-h>", "abc");
    h.feed_with_editor_keys("llQ", &mut m);
    assert_eq!(ran(&h), Vec::<String>::new());
    assert_eq!(h.text(), "abc");
}

#[test]
fn a_users_own_normal_mapping_on_the_key_wins() {
    let (mut h, mut m, acting) = with_preset("nnoremap <C-h> x", "one");
    assert!(
        !acting.iter().any(|k| k.lhs == KeyEvent::ctrl('h')),
        "{acting:?}"
    );
    assert_eq!(acting.len(), 3);
    h.feed_with_editor_keys("<C-h>", &mut m);
    assert_eq!(ran(&h), Vec::<String>::new());
    assert_eq!(h.text(), "ne");
}

#[test]
fn a_users_mapping_that_starts_with_the_key_wins() {
    let (_, _, acting) = with_preset("nnoremap <C-k>a x", "one");
    assert!(
        !acting.iter().any(|k| k.lhs == KeyEvent::ctrl('k')),
        "{acting:?}"
    );
}

#[test]
fn a_mapping_typed_after_the_load_that_starts_with_the_key_wins() {
    let (mut h, mut m, _) = with_preset("", "one");
    h.feed_with_editor_keys(":nnoremap <lt>C-h>q x<CR>", &mut m);
    h.feed_with_editor_keys("<C-h>", &mut m);
    assert_eq!(ran(&h), Vec::<String>::new());
    assert!(h.engine().has_pending_mapping());
}

#[test]
fn installing_again_replaces_the_last_set() {
    let mut engine = VimEngine::new();
    let mut m = EditorKeyMappings::default();
    m.install(&mut engine, &preset_keys());
    assert_eq!(m.install(&mut engine, &[]), Vec::new());
    let mut h = Harness::with_engine(engine, "one");
    h.feed_with_editor_keys("<C-l>", &mut m);
    assert_eq!(ran(&h), Vec::<String>::new());
}

#[test]
fn a_users_own_action_mapping_still_shows_its_status_line() {
    let (mut h, mut m, _) = with_preset("nnoremap X <Action>(godotvim.focus.editor)", "one");
    h.feed_with_editor_keys("X", &mut m);
    assert_eq!(ran(&h), vec!["godotvim.focus.editor".to_string()]);
    assert_eq!(
        h.status(),
        &StatusMessage::Info("HostAction: godotvim.focus.editor".into())
    );
}

#[test]
fn a_macro_records_the_chord_and_replays_the_engines_key() {
    let (mut h, mut m, _) = with_preset("", "abc");
    h.feed_with_editor_keys("llqa<C-h>q", &mut m);
    assert_eq!(ran(&h), focus("left"));
    h.feed_with_editor_keys("@ax", &mut m);
    assert_eq!(ran(&h), focus("left"), "the replay ran no action");
    assert_eq!(
        h.text(),
        "ac",
        "the replayed <C-h> moved left, x deleted the b"
    );
}

#[test]
fn a_non_latin_layout_arms_the_key_by_its_latin_key() {
    use vim_core::keymap::Key;
    let mut engine = VimEngine::new();
    let mut m = EditorKeyMappings::default();
    let _ = m.install(&mut engine, &preset_keys());
    // Ctrl+Cyrillic "el", typed on the Latin L key.
    let key = KeyEvent::ctrl('\u{043B}').with_latin(Key::Char('l'));
    assert_eq!(m.arm(&mut engine, key), Some("godotvim.focus.right"));
    assert!(engine.could_start_mapping(KeyEvent::ctrl('l')));
    m.disarm(&mut engine);
    assert!(!engine.could_start_mapping(KeyEvent::ctrl('l')));
}

#[test]
fn a_panic_mid_key_leaves_no_mapping_armed() {
    use crate::controller::DisarmOnUnwind;
    let mut engine = VimEngine::new();
    let mut m = EditorKeyMappings::default();
    let _ = m.install(&mut engine, &preset_keys());
    assert!(m.arm(&mut engine, KeyEvent::ctrl('l')).is_some());
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _armed = DisarmOnUnwind::new(&mut engine, |engine| engine);
        panic!("mid-key");
    }));
    assert!(unwound.is_err());
    assert!(!engine.could_start_mapping(KeyEvent::ctrl('l')));
}
