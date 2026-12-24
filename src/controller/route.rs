//! One route per key on the attached editor, decided in one place.
//!
//! [`route_key`] is a pure function over [`RouteFacts`]: what the engine says
//! about the key after the entry pulled Godot's state, what Godot binds it
//! to, and the user's settings. The order:
//!
//! 1. a key held by the engine (`key_hold`), except a pending mapping
//!    prefix, goes to the engine, ahead of the popup: a held key is never a
//!    popup key; a key that types and starts a longer Insert mapping
//!    (`KeyClaim::Prefix`, or the claim [`resolve_host_prefix`] gives while
//!    one waits) is typed by Godot at once;
//! 2. popup keys ([`Decision::Popup`]: the `editor.completion` overlay and
//!    Godot's own popup actions; a pending prefix keeps its flush rule
//!    there);
//! 3. any other hold, or a key a mapping of this mode starts with: the
//!    engine;
//! 4. the per-key choice: `:sethandler` for this key and mode, then
//!    Passthrough Keys;
//! 5. the completion query in an Insert-like mode (the popup stage's
//!    `HostKey::Query` path);
//! 6. Shift+Enter in Insert with no popup: the engine as `<CR>`, or Godot
//!    when the user gave it to a Godot shortcut. Where Godot's defaults
//!    bind it (4.7+ `ui_text_newline`) and Godot types, the facts were read
//!    for `<CR>` already ([`RouteFacts::read`]);
//! 7. a Godot shortcut the user assigned, and F keys and Meta chords;
//! 8. a key the engine claims: the engine while `vim_keys_priority` is on
//!    or on the command line, otherwise Godot when Godot binds it;
//! 9. a key the engine leaves: swallowed where Godot would type or edit in
//!    a mode that does not type (#36), else Godot.
//!
//! Escape, Ctrl+C and Ctrl+[ are never handed to Godot by 7 or 8: a
//! shortcut on one of them must not keep the user in Insert mode.

use vim_core::keymap::{Handler, Key, KeyClaim, KeyEvent, KeyHold, Modifiers};
use vim_core::primitives::Mode;

/// Where a key goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyRoute {
    /// vim-core processes it and the event is consumed.
    Engine,
    /// Godot types or moves, and the engine follows (Insert with host
    /// typing). Chosen only while the engine's `native_insert` is on.
    HostTypes(HostKeyClass),
    /// Godot handles the event untouched.
    Godot,
    /// Consumed, and nothing runs.
    Swallow,
}

/// What kind of edit a key Godot types makes, for the pull that follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostKeyClass {
    Typing,
    Backspace,
    Move,
}

/// What [`route_key`] decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    /// The popup stage takes it; if that declines, the route is decided
    /// again with [`RouteFacts::popup_spent`].
    Popup,
    Route(KeyRoute),
}

/// What Godot makes of the key event, read before the entry: none of it
/// depends on the engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct GodotFacts {
    /// The user gave it to a reachable Godot shortcut or a command.
    pub(crate) user_assigned: bool,
    /// Any reachable Godot shortcut or command binds it.
    pub(crate) godot_binds: bool,
    /// The same two for the actions that type, delete or move the caret:
    /// [`RouteFacts::read`] counts them in Insert and Replace only.
    pub(crate) user_typing: bool,
    pub(crate) typing_binds: bool,
    /// One of Godot's text-editing actions binds it exactly
    /// ([`crate::controller::bindings::TEXT_ACTIONS`]).
    pub(crate) text_action: bool,
    /// A reachable editor shortcut binds it, not only a `ui_*` action.
    pub(crate) shortcut: bool,
}

/// Everything [`route_key`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RouteFacts {
    pub(crate) key: KeyEvent,
    pub(crate) mode: Mode,
    pub(crate) hold: Option<KeyHold>,
    pub(crate) claim: KeyClaim,
    /// The `:sethandler` handler the engine applies to this key now.
    pub(crate) explicit: Option<Handler>,
    /// In the user's Passthrough Keys.
    pub(crate) passthrough: bool,
    /// A mapping of this mode starts with the key, or goes on with it.
    pub(crate) maps: bool,
    /// The popup is visible.
    pub(crate) popup: bool,
    /// The overlay claimed the key, or it is one of Godot's popup actions
    /// with the popup visible.
    pub(crate) popup_key: bool,
    /// Godot's completion query action.
    pub(crate) query: bool,
    /// The popup stage ran and declined.
    pub(crate) popup_spent: bool,
    pub(crate) godot: GodotFacts,
    /// `plugins/GodotVim/input/vim_keys_priority`.
    pub(crate) vim_keys_priority: bool,
    /// The engine leaves Insert typing to the host.
    pub(crate) native_insert: bool,
    /// Godot has more than one caret.
    pub(crate) extra_carets: bool,
}

impl RouteFacts {
    /// The engine's half of the facts, read inside the entry. `doc` is the
    /// text and the caret's byte offset, so a key that completes an
    /// abbreviation or breaks the line at `'textwidth'` is the engine's.
    /// Shift+Enter that is Godot's Enter is read as `<CR>`.
    pub(crate) fn read(
        engine: &vim_core::execution::VimEngine,
        key: KeyEvent,
        passthrough_keys: &std::collections::HashSet<KeyEvent>,
        godot: GodotFacts,
        vim_keys_priority: bool,
        doc: Option<(&str, usize)>,
        popup: bool,
    ) -> Self {
        let facts = Self::read_as(
            engine,
            key,
            passthrough_keys,
            godot,
            vim_keys_priority,
            doc,
            popup,
        );
        if facts.is_godots_enter() {
            let enter = KeyEvent::enter();
            return Self::read_as(
                engine,
                enter,
                passthrough_keys,
                godot,
                vim_keys_priority,
                doc,
                popup,
            );
        }
        facts
    }

    /// Shift+Enter in Insert bound to `ui_text_newline` by Godot's defaults
    /// (input_map.cpp, 4.7+), with nothing of the user's on it: the key is
    /// Enter, so a macro, `.` and a count replay it.
    fn is_godots_enter(&self) -> bool {
        self.mode.is_insert()
            && is_shift_enter(self.key)
            && !self.popup
            && !self.maps
            && self.explicit.is_none()
            && !self.passthrough
            && self.godot.text_action
            && !self.godot.user_assigned
            && self.native_insert
    }

    fn read_as(
        engine: &vim_core::execution::VimEngine,
        key: KeyEvent,
        passthrough_keys: &std::collections::HashSet<KeyEvent>,
        godot: GodotFacts,
        vim_keys_priority: bool,
        doc: Option<(&str, usize)>,
        popup: bool,
    ) -> Self {
        let mode = engine.mode();
        let types = mode.is_insert() || mode.is_replace();
        // Enter, Backspace or an arrow does the same on either side: the
        // engine claims it for an abbreviation, or because it types.
        let letter = matches!(key.key(), Key::Char(_));
        let godot = GodotFacts {
            user_assigned: godot.user_assigned || (types && godot.user_typing),
            godot_binds: godot.godot_binds || (types && letter && godot.typing_binds),
            ..godot
        };
        let normalized = super::process::normalize_key_for_mapping(key);
        let claim = match doc {
            Some((text, cursor)) => engine.claim_key_at(key, text, cursor),
            None => engine.claim_key(key),
        };
        Self {
            key,
            mode,
            hold: engine.key_hold(),
            claim,
            explicit: engine.handler_for_key(key),
            passthrough: passthrough_keys.contains(&key) || passthrough_keys.contains(&normalized),
            maps: engine.could_start_mapping(normalized)
                || super::completion::continues_pending_mapping(engine, normalized),
            popup,
            popup_key: false,
            query: false,
            popup_spent: false,
            godot,
            vim_keys_priority,
            native_insert: engine.native_insert(),
            extra_carets: false,
        }
    }

    fn insert_like(&self) -> bool {
        self.mode.is_insert() || self.mode.is_replace()
    }
}

/// The state the popup stage reads, taken inside an open entry after its
/// pull: only the controller can make one, so the overlay plan cannot be
/// built from the state before the pull.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pulled {
    mode: Mode,
    selected_index: i32,
}

impl Pulled {
    pub(super) fn read<H: super::sync::SyncHost>(
        entry: &super::sync::Entry<'_, H>,
        selected_index: i32,
    ) -> Self {
        Self {
            mode: entry.engine().mode(),
            selected_index,
        }
    }

    pub(crate) const fn mode(&self) -> Mode {
        self.mode
    }

    /// `get_code_completion_selected_index()`: -1 with no popup.
    pub(crate) const fn selected_index(&self) -> i32 {
        self.selected_index
    }
}

/// Escape and the keys Vim treats as it.
pub(crate) fn is_escape_class(key: KeyEvent) -> bool {
    key.key() == Key::Escape || key == KeyEvent::ctrl('c') || key == KeyEvent::ctrl('[')
}

/// Shift+Enter, which 4.5 to 4.6 bind to nothing and 4.7 to a new line.
pub(crate) fn is_shift_enter(key: KeyEvent) -> bool {
    key.key() == Key::Enter && key.modifiers() == Modifiers::SHIFT
}

/// A key Godot types with its popup open that leaves the popup on the old
/// word: before 4.8 CodeEdit refilters only for printable keys, Left and
/// Right (code_edit.cpp `gui_input`), so Enter or Tab typed past a popup
/// that does not take them keeps it open for the next line. Shift+Tab
/// dedents on the same line, and Godot keeps the popup there.
pub(crate) fn host_key_outlives_popup(key: KeyEvent) -> bool {
    match key.key() {
        Key::Enter => (key.modifiers() & !Modifiers::SHIFT).is_empty(),
        Key::Tab => key.modifiers().is_empty(),
        _ => false,
    }
}

/// The key the engine gets for a route to it: Shift+Enter in Insert with
/// no popup is `<CR>`, unless a mapping of it starts there.
pub(crate) fn engine_key(facts: &RouteFacts) -> KeyEvent {
    if facts.mode.is_insert() && !facts.popup && !facts.maps && is_shift_enter(facts.key) {
        KeyEvent::enter()
    } else {
        facts.key
    }
}

/// Which step of the order decided a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rule {
    Hold,
    Popup,
    /// A key that types and starts a longer Insert mapping: Godot types it
    /// at once and the engine may take it back.
    Prefix,
    Mapping,
    Sethandler,
    Passthrough,
    Query,
    ShiftEnter,
    UserAssigned,
    FKeyOrMeta,
    /// A key the engine claims: the checkbox decides when Godot binds it.
    Claim,
    Unclaimed,
}

/// Where the key goes. See the module doc for the order.
pub(crate) fn route_key(f: &RouteFacts) -> Decision {
    decide(f).0
}

/// [`route_key`] and the step that decided it.
pub(crate) fn decide(f: &RouteFacts) -> (Decision, Rule) {
    use Decision::{Popup, Route};
    use KeyRoute::{Engine, Godot, HostTypes};

    let popup_stage = !f.popup_spent;
    match f.hold {
        Some(KeyHold::PendingMapping) if popup_stage && f.popup_key => return (Popup, Rule::Popup),
        _ if types_prefix(f) => return (Route(HostTypes(HostKeyClass::Typing)), Rule::Prefix),
        Some(_) => return (Route(Engine), Rule::Hold),
        None => {}
    }
    if popup_stage && f.popup_key {
        return (Popup, Rule::Popup);
    }
    if f.maps {
        return (Route(Engine), Rule::Mapping);
    }
    match f.explicit {
        Some(Handler::Vim) => return (Route(Engine), Rule::Sethandler),
        Some(Handler::Host) => return (Route(Godot), Rule::Sethandler),
        _ => {}
    }
    if f.passthrough {
        return (Route(Godot), Rule::Passthrough);
    }
    if popup_stage && f.query && f.insert_like() {
        return (Popup, Rule::Query);
    }
    if f.mode.is_insert() && !f.popup && is_shift_enter(f.key) {
        let to = if f.godot.user_assigned { Godot } else { Engine };
        return (Route(to), Rule::ShiftEnter);
    }
    let protected = is_escape_class(f.key);
    if !protected && f.godot.user_assigned {
        return (Route(Godot), Rule::UserAssigned);
    }
    if matches!(f.key.key(), Key::F(_)) || f.key.modifiers().contains(Modifiers::META) {
        return (Route(Godot), Rule::FKeyOrMeta);
    }
    if f.claim != KeyClaim::Host {
        let to_godot = !f.vim_keys_priority
            && f.mode != Mode::CommandLine
            && f.godot.godot_binds
            && !protected;
        return (Route(if to_godot { Godot } else { Engine }), Rule::Claim);
    }
    (Route(unclaimed(f)), Rule::Unclaimed)
}

/// A `KeyClaim::Prefix` key Godot can type now: one caret, Insert, host
/// typing on. With extra carets the engine holds it, and Enter always: the
/// engine takes back characters of one line only.
fn types_prefix(f: &RouteFacts) -> bool {
    f.claim == KeyClaim::Prefix
        && f.key.key() != Key::Enter
        && f.mode.is_insert()
        && f.native_insert
        && !f.extra_carets
}

/// A prefix Godot typed meets `facts.key`: the engine resolves it (vim-core
/// `resolve_host_prefix`), which keeps it as typed unless the key completes
/// or extends the mapping. `None` when no such prefix waits or it was kept
/// as typed: the key's facts are then read again. Otherwise the claim the
/// key gets, `Engine` (the engine takes the typed text back, then runs the
/// mapping) or `Prefix` (Godot types it too).
pub(crate) fn resolve_host_prefix(
    engine: &mut vim_core::execution::VimEngine,
    key: KeyEvent,
) -> Option<KeyClaim> {
    if !engine.has_host_prefix() {
        return None;
    }
    let claim = engine.resolve_host_prefix(key);
    engine.has_host_prefix().then_some(claim)
}

/// The route once decided: a prefix key Godot types is noted first, so the
/// edit the next pull finds is held aside as the prefix's. A key the engine
/// will not take as a prefix goes to it.
pub(crate) fn note_prefix(
    engine: &mut vim_core::execution::VimEngine,
    facts: &RouteFacts,
    route: KeyRoute,
) -> KeyRoute {
    if !matches!(route, KeyRoute::HostTypes(_)) || facts.claim != KeyClaim::Prefix {
        return route;
    }
    if engine.note_host_prefix(facts.key) {
        route
    } else {
        KeyRoute::Engine
    }
}

/// Whether the engine keeps a key it was routed, even when it does nothing
/// with it: a key it was waiting for (a register name, a pending
/// operator's motion) is used up, as Vim's `<C-r><CR>` is (edit.c
/// `ins_reg()`), and a key `:sethandler` gives to Vim never reaches Godot,
/// in every mode.
pub(crate) fn engine_keeps(f: &RouteFacts) -> bool {
    let held = f.hold.is_some_and(|hold| hold != KeyHold::PendingMapping);
    held || decide(f) == (Decision::Route(KeyRoute::Engine), Rule::Sethandler)
}

/// A once-per-project notice a routed key earns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyNotice {
    /// An editor shortcut and Vim both act on the key and the checkbox
    /// gave it to one side: `to_vim` says which.
    Contested { to_vim: bool },
    /// The key is in Passthrough Keys, but in this mode it reaches Godot
    /// without the entry.
    RedundantPassthrough,
}

/// The notice the key earns, from the facts its final route was decided on.
pub(crate) fn key_notice(f: &RouteFacts) -> Option<KeyNotice> {
    let (decision, rule) = decide(f);
    let Decision::Route(route) = decision else {
        return None;
    };
    let to_godot = |route| matches!(route, KeyRoute::Godot | KeyRoute::HostTypes(_));
    match rule {
        Rule::Claim if f.godot.shortcut && f.godot.godot_binds && !is_escape_class(f.key) => {
            let to_vim = route == KeyRoute::Engine;
            // Off, the setting is not why the command line keeps the key.
            (to_vim == f.vim_keys_priority).then_some(KeyNotice::Contested { to_vim })
        }
        Rule::Passthrough => {
            let without = RouteFacts {
                passthrough: false,
                ..*f
            };
            match route_key(&without) {
                Decision::Route(other) if to_godot(other) => Some(KeyNotice::RedundantPassthrough),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Whether the user's Godot shortcuts alone send the key to Godot: without
/// them the engine would have it. The upgrade list names such keys.
pub(crate) fn moved_by_shortcut(f: &RouteFacts) -> bool {
    let (decision, rule) = decide(f);
    if decision != Decision::Route(KeyRoute::Godot) || rule != Rule::UserAssigned {
        return false;
    }
    let mut without = *f;
    without.godot.user_assigned = false;
    route_key(&without) == Decision::Route(KeyRoute::Engine)
}

/// A key the engine does nothing with.
fn unclaimed(f: &RouteFacts) -> KeyRoute {
    let types_text = f.key.as_char().is_some_and(|c| c >= ' ' && !c.is_control())
        && !f
            .key
            .modifiers()
            .intersects(Modifiers::CTRL | Modifiers::META);
    match f.mode {
        Mode::Normal
        | Mode::Visual(_)
        | Mode::Select(_)
        | Mode::OperatorPending(_)
        | Mode::CommandLine
            if types_text || f.godot.text_action =>
        {
            KeyRoute::Swallow
        }
        // The engine types at every caret once it has Godot's.
        Mode::Insert if f.native_insert && f.extra_carets => KeyRoute::Engine,
        Mode::Insert if f.native_insert => KeyRoute::HostTypes(class_of(f.key)),
        _ => KeyRoute::Godot,
    }
}

fn class_of(key: KeyEvent) -> HostKeyClass {
    match key.key() {
        Key::Backspace | Key::Delete => HostKeyClass::Backspace,
        Key::Left
        | Key::Right
        | Key::Up
        | Key::Down
        | Key::Home
        | Key::End
        | Key::PageUp
        | Key::PageDown => HostKeyClass::Move,
        _ => HostKeyClass::Typing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use vim_core::execution::VimEngine;

    fn facts(engine: &VimEngine, key: KeyEvent) -> RouteFacts {
        RouteFacts::read(
            engine,
            key,
            &HashSet::new(),
            GodotFacts::default(),
            true,
            None,
            false,
        )
    }

    fn route(engine: &VimEngine, key: KeyEvent) -> Decision {
        route_key(&facts(engine, key))
    }

    #[test]
    fn enter_and_tab_typed_by_godot_end_its_popup_shift_tab_keeps_it() {
        assert!(host_key_outlives_popup(KeyEvent::enter()));
        assert!(host_key_outlives_popup(KeyEvent::new(
            Key::Tab,
            Modifiers::NONE
        )));
        assert!(!host_key_outlives_popup(KeyEvent::new(
            Key::Tab,
            Modifiers::SHIFT
        )));
        assert!(!host_key_outlives_popup(KeyEvent::char('x')));
        assert!(!host_key_outlives_popup(KeyEvent::new(
            Key::Backspace,
            Modifiers::NONE
        )));
        assert!(!host_key_outlives_popup(KeyEvent::new(
            Key::Enter,
            Modifiers::CTRL
        )));
    }

    fn engine_with(config: &str) -> VimEngine {
        use vim_core::execution::{ConfigText, TrustAll};
        let mut engine = VimEngine::new();
        let _ = engine.source_script(
            ConfigText::new("user://.godot-vimrc", config),
            &mut TrustAll::new(),
        );
        engine
    }

    /// The engine after `keys`, typed through a session.
    fn typed(engine: &mut VimEngine, keys: &str) {
        let mut h = crate::testing::Harness::with_engine(std::mem::take(engine), "one two\n");
        h.feed(keys);
        *engine = h.into_engine();
    }

    fn engine_in_insert(config: &str) -> VimEngine {
        let mut engine = engine_with(config);
        typed(&mut engine, "i");
        engine
    }

    const ENGINE: Decision = Decision::Route(KeyRoute::Engine);
    const GODOT: Decision = Decision::Route(KeyRoute::Godot);
    const SWALLOW: Decision = Decision::Route(KeyRoute::Swallow);

    #[test]
    fn a_held_key_goes_to_the_engine_before_the_popup() {
        let mut engine = VimEngine::new();
        typed(&mut engine, "i<C-r>");
        let mut f = facts(&engine, KeyEvent::enter());
        assert_eq!(f.hold, Some(KeyHold::ParserArgument));
        f.popup = true;
        f.popup_key = true;
        assert_eq!(route_key(&f), ENGINE);
    }

    /// A pending Insert mapping prefix keeps the popup stage, whose flush
    /// rule decides between the mapping and the popup.
    #[test]
    fn a_pending_prefix_still_reaches_the_popup_stage() {
        let mut engine = engine_with("inoremap jk <Esc>");
        typed(&mut engine, "ij");
        let mut f = facts(&engine, KeyEvent::enter());
        assert_eq!(f.hold, Some(KeyHold::PendingMapping));
        f.popup_key = true;
        assert_eq!(route_key(&f), Decision::Popup);
        f.popup_spent = true;
        assert_eq!(route_key(&f), ENGINE);
    }

    #[test]
    fn popup_keys_then_the_query() {
        let mut engine = VimEngine::new();
        typed(&mut engine, "i");
        let mut f = facts(&engine, KeyEvent::enter());
        f.popup = true;
        f.popup_key = true;
        assert_eq!(route_key(&f), Decision::Popup);
        let mut q = facts(&engine, KeyEvent::ctrl(' '));
        q.query = true;
        assert_eq!(route_key(&q), Decision::Popup);
        q.popup_spent = true;
        assert_ne!(route_key(&q), Decision::Popup);
    }

    /// Ctrl+Space in Normal is not a query: Godot's own popup opens, as in
    /// 1.x.
    #[test]
    fn ctrl_space_in_normal_goes_to_godot() {
        let engine = VimEngine::new();
        let mut f = facts(&engine, KeyEvent::ctrl(' '));
        f.query = true;
        assert_eq!(route_key(&f), GODOT);
    }

    #[test]
    fn sethandler_and_passthrough_keys_come_before_the_claim() {
        let engine = engine_with("sethandler <C-a> n:host\nsethandler <C-s> n:vim");
        assert_eq!(route(&engine, KeyEvent::ctrl('a')), GODOT);
        assert_eq!(route(&engine, KeyEvent::ctrl('s')), ENGINE);

        let engine = VimEngine::new();
        let keys: HashSet<KeyEvent> = [KeyEvent::char('j')].into();
        let f = RouteFacts::read(
            &engine,
            KeyEvent::char('j'),
            &keys,
            GodotFacts::default(),
            true,
            None,
            false,
        );
        assert_eq!(route_key(&f), GODOT);
        let engine = engine_with("nnoremap j x");
        let f = RouteFacts::read(
            &engine,
            KeyEvent::char('j'),
            &keys,
            GodotFacts::default(),
            true,
            None,
            false,
        );
        assert_eq!(route_key(&f), ENGINE, "a mapping keeps the key, as in 1.x");
    }

    #[test]
    fn passthrough_keys_match_the_latin_key_of_a_non_latin_layout() {
        let engine = VimEngine::new();
        let keys: HashSet<KeyEvent> = [KeyEvent::char('j')].into();
        let key = KeyEvent::char('\u{043E}').with_latin(Key::Char('j'));
        let f = RouteFacts::read(
            &engine,
            key,
            &keys,
            GodotFacts::default(),
            true,
            None,
            false,
        );
        assert_eq!(route_key(&f), GODOT);
    }

    #[test]
    fn a_user_assigned_shortcut_wins_over_the_claim() {
        let engine = VimEngine::new();
        let mut f = facts(&engine, KeyEvent::ctrl('a'));
        assert_eq!(route_key(&f), ENGINE);
        f.godot.user_assigned = true;
        assert_eq!(route_key(&f), GODOT);
    }

    /// A mapping the user wrote is as explicit as a Godot shortcut they
    /// assigned, and was the engine's in 1.x too.
    #[test]
    fn a_mapping_wins_over_a_user_assigned_shortcut() {
        let engine = engine_with("nnoremap <C-a> x\nnnoremap <A-Up> dd");
        for key in [KeyEvent::ctrl('a'), KeyEvent::new(Key::Up, Modifiers::ALT)] {
            let mut f = facts(&engine, key);
            f.godot.user_assigned = true;
            f.godot.godot_binds = true;
            f.vim_keys_priority = false;
            assert_eq!(route_key(&f), ENGINE, "{key}");
        }
    }

    #[test]
    fn escape_class_keys_are_never_handed_to_godot_by_a_binding() {
        let mut engine = VimEngine::new();
        typed(&mut engine, "i");
        for key in [KeyEvent::escape(), KeyEvent::ctrl('c'), KeyEvent::ctrl('[')] {
            let mut f = facts(&engine, key);
            f.godot.user_assigned = true;
            f.godot.godot_binds = true;
            f.vim_keys_priority = false;
            assert_eq!(route_key(&f), ENGINE, "{key}");
        }
    }

    #[test]
    fn the_checkbox_decides_a_claimed_key_godot_binds() {
        let engine = VimEngine::new();
        let mut f = facts(&engine, KeyEvent::ctrl('o'));
        f.godot.godot_binds = true;
        assert_eq!(route_key(&f), ENGINE, "on by default");
        f.vim_keys_priority = false;
        assert_eq!(route_key(&f), GODOT);
        f.godot.godot_binds = false;
        assert_eq!(route_key(&f), ENGINE, "off, but Godot binds nothing");
    }

    /// Vim's keys on the command line stay Vim's: Godot would act on the script.
    #[test]
    fn the_checkbox_leaves_the_command_line_to_vim() {
        let mut engine = VimEngine::new();
        typed(&mut engine, ":s");
        for key in [KeyEvent::ctrl('u'), KeyEvent::ctrl('w')] {
            let mut f = facts(&engine, key);
            assert_eq!(f.mode, Mode::CommandLine);
            // Held as after `<C-r>`, the key is the engine's in any case.
            assert_eq!(f.hold, None);
            f.godot.godot_binds = true;
            f.godot.shortcut = true;
            f.vim_keys_priority = false;
            assert_eq!(route_key(&f), ENGINE, "{key}");
            assert_eq!(key_notice(&f), None, "{key}: the setting did not decide");
        }
    }

    /// A key the user gave an action that types, as Delete Word on Ctrl+U, is
    /// Godot's where typing goes on and Vim's elsewhere.
    #[test]
    fn an_action_that_types_takes_its_keys_in_insert_and_replace_only() {
        let key = KeyEvent::ctrl('u');
        let given = GodotFacts {
            user_typing: true,
            typing_binds: true,
            ..GodotFacts::default()
        };
        for (keys, to) in [
            ("", ENGINE),
            ("v", ENGINE),
            (":s", ENGINE),
            ("i", GODOT),
            ("R", GODOT),
            ("i\x0f", ENGINE),
        ] {
            let mut engine = VimEngine::new();
            typed(&mut engine, keys);
            let f = facts_with(&engine, key, given, false);
            assert_eq!(route_key(&f), to, "{keys:?}");
        }
    }

    /// With the checkbox off, Enter still ends an abbreviation, and Ctrl+A
    /// is Godot's where one of its actions that type has it (macOS).
    #[test]
    fn the_checkbox_leaves_enter_to_the_engine_that_claims_it() {
        let mut engine = engine_in_insert("");
        engine.set_native_insert(false);
        let bound = GodotFacts {
            typing_binds: true,
            ..GodotFacts::default()
        };
        let off = |key| {
            let mut f = facts_with(&engine, key, bound, false);
            f.vim_keys_priority = false;
            f
        };
        let enter = off(KeyEvent::enter());
        assert_ne!(enter.claim, KeyClaim::Host);
        assert_eq!(route_key(&enter), ENGINE);
        assert_eq!(route_key(&off(KeyEvent::ctrl('a'))), GODOT);
    }

    #[test]
    fn f_keys_and_meta_go_to_godot_unless_mapped() {
        let engine = VimEngine::new();
        assert_eq!(
            route(&engine, KeyEvent::new(Key::F(5), Modifiers::NONE)),
            GODOT
        );
        assert_eq!(
            route(&engine, KeyEvent::new(Key::Char('s'), Modifiers::META)),
            GODOT
        );
        let engine = engine_with("nnoremap <F5> x");
        assert_eq!(
            route(&engine, KeyEvent::new(Key::F(5), Modifiers::NONE)),
            ENGINE
        );
    }

    /// #36: a key no Normal command uses would type into the buffer.
    #[test]
    fn printable_keys_the_engine_leaves_are_swallowed_outside_insert() {
        let engine = VimEngine::new();
        for c in ['Q', '\\'] {
            assert_eq!(route(&engine, KeyEvent::char(c)), SWALLOW, "{c}");
        }
        let mut engine = VimEngine::new();
        typed(&mut engine, "v");
        for c in ['K', 'R', 'Z', '.'] {
            let f = facts(&engine, KeyEvent::char(c));
            if f.claim == KeyClaim::Host {
                assert_eq!(route_key(&f), SWALLOW, "Visual {c}");
            }
        }
        assert_eq!(route(&engine, KeyEvent::ctrl('s')), GODOT);
    }

    #[test]
    fn text_editing_actions_are_swallowed_outside_insert() {
        let engine = VimEngine::new();
        let mut f = facts(&engine, KeyEvent::new(Key::Enter, Modifiers::SHIFT));
        if f.claim == KeyClaim::Host {
            f.godot.text_action = true;
            assert_eq!(route_key(&f), SWALLOW);
        }
        let mut engine = VimEngine::new();
        typed(&mut engine, ":");
        let mut f = facts(&engine, KeyEvent::new(Key::Delete, Modifiers::SHIFT));
        assert_eq!(f.mode, Mode::CommandLine);
        f.claim = KeyClaim::Host;
        assert_eq!(route_key(&f), GODOT);
        f.godot.text_action = true;
        assert_eq!(route_key(&f), SWALLOW);
    }

    #[test]
    fn an_unclaimed_key_in_insert_goes_to_godot_while_native_insert_is_off() {
        let mut engine = VimEngine::new();
        typed(&mut engine, "i");
        let f = facts(
            &engine,
            KeyEvent::new(Key::Char('v'), Modifiers::CTRL | Modifiers::SHIFT),
        );
        assert_eq!(f.claim, KeyClaim::Host);
        assert!(f.native_insert);
        assert_eq!(
            route_key(&f),
            Decision::Route(KeyRoute::HostTypes(HostKeyClass::Typing))
        );
        let mut off = f;
        off.native_insert = false;
        assert_eq!(route_key(&off), GODOT);
    }

    fn facts_with(engine: &VimEngine, key: KeyEvent, godot: GodotFacts, popup: bool) -> RouteFacts {
        RouteFacts::read(engine, key, &HashSet::new(), godot, true, None, popup)
    }

    /// Godot 4.5 to 4.6 bind Shift+Enter to nothing, so it is the
    /// engine's `<CR>`; 4.7 binds it to `ui_text_newline`, so Godot types
    /// it as Enter.
    #[test]
    fn shift_enter_in_insert() {
        let key = KeyEvent::new(Key::Enter, Modifiers::SHIFT);
        let engine = engine_in_insert("");
        let new_line = GodotFacts {
            text_action: true,
            ..GodotFacts::default()
        };
        let f = facts(&engine, key);
        assert_eq!(route_key(&f), ENGINE);
        assert_eq!(engine_key(&f), KeyEvent::enter());
        let f = facts_with(&engine, key, new_line, false);
        assert_eq!(f.key, KeyEvent::enter());
        assert!(matches!(
            route_key(&f),
            Decision::Route(KeyRoute::HostTypes(_))
        ));
        let assigned = GodotFacts {
            user_assigned: true,
            ..new_line
        };
        let f = facts_with(&engine, key, assigned, false);
        assert_eq!((f.key, route_key(&f)), (key, GODOT), "the user's shortcut");
        // An editor command has it, and no action that types: on 4.5, or
        // once it is taken off New Line.
        let command = GodotFacts {
            user_assigned: true,
            ..GodotFacts::default()
        };
        let f = facts_with(&engine, key, command, false);
        assert_eq!((f.key, route_key(&f)), (key, GODOT), "the user's command");
        let f = facts_with(&engine, key, new_line, true);
        assert_eq!(f.key, key, "a popup keeps Godot's own meaning");
        assert_eq!(engine_key(&f), key);
        let host = engine_in_insert("sethandler <S-CR> i:host");
        let f = facts_with(&host, key, new_line, false);
        assert_eq!((f.key, route_key(&f)), (key, GODOT));
        let mapped = engine_in_insert("inoremap <S-CR> Z");
        let f = facts_with(&mapped, key, new_line, false);
        assert_eq!((engine_key(&f), route_key(&f)), (key, ENGINE));
        let mut off = engine_in_insert("");
        off.set_native_insert(false);
        let f = facts_with(&off, key, new_line, false);
        assert_eq!((engine_key(&f), route_key(&f)), (KeyEvent::enter(), ENGINE));
        let f = facts_with(&off, key, assigned, false);
        assert_eq!((f.key, route_key(&f)), (key, GODOT));
    }

    /// Every key Godot's defaults give to editing or to the caret in Insert:
    /// `InputMap::get_builtins()` (input_map.cpp, the hash in
    /// scripts/godot-rules.txt tells when it changes) and the script
    /// editor's shortcuts. A key sent to Godot without a note is missing
    /// from macros, `.` and counts.
    #[test]
    fn godots_text_keys_are_noted_in_insert() {
        const KEYS: &str = "<CR> <S-CR> <C-CR> <C-S-CR> <Tab> <S-Tab> \
            <BS> <S-BS> <C-BS> <A-BS> <Del> <C-Del> <A-Del> \
            <C-x> <S-Del> <C-v> <S-Insert> <C-z> <C-S-z> <C-y> \
            <Left> <Right> <Up> <Down> <Home> <End> <PageUp> <PageDown> \
            <C-Left> <C-Right> <A-Left> <A-Right> <C-Home> <C-End> \
            <S-Left> <S-Right> <S-Up> <S-Down> <S-Home> <S-End> \
            <S-PageUp> <S-PageDown> <C-S-Left> <C-S-Right> <C-S-Home> <C-S-End> \
            <C-S-Up> <C-S-Down> <C-a> <A-g> <C-d> <C-A-d> <Insert> \
            <A-Up> <A-Down> <C-A-Down> <C-S-d> <C-S-k> <C-S-j> <C-k> <C-/> \
            <C-i> <C-S-i> <C-S-y> <C-S-e> <C-A-t> <A-r> \
            <S-F4> <S-F5> <S-F6>";
        // Uppercase, Lowercase and Capitalize: F keys are Godot's in every
        // mode, and these change nothing without a selection.
        const LEFT_TO_GODOT: [&str; 3] = ["<S-F4>", "<S-F5>", "<S-F6>"];
        let engine = engine_in_insert("");
        let godot = GodotFacts {
            text_action: true,
            ..GodotFacts::default()
        };
        for name in KEYS.split_whitespace() {
            let keys = vim_core::execution::parse_keys_from_string(name);
            let [key] = keys[..] else {
                panic!("{name} is {keys:?}");
            };
            let to_godot = route_key(&facts_with(&engine, key, godot, false)) == GODOT;
            assert_eq!(to_godot, LEFT_TO_GODOT.contains(&name), "{name}");
        }
    }

    #[test]
    fn keys_the_engine_claims_go_to_it() {
        let engine = VimEngine::new();
        for key in [KeyEvent::char('j'), KeyEvent::escape(), KeyEvent::ctrl('a')] {
            assert_eq!(route(&engine, key), ENGINE, "{key}");
        }
    }

    /// The key after `g` is read without mapping (normal.c
    /// `normal_cmd_get_more_chars()`), so no `:sethandler` applies to it:
    /// `g<Down>` stays Vim's `gj` with Down given to Godot in Normal.
    #[test]
    fn a_key_after_g_takes_no_handler() {
        let mut engine = engine_with("sethandler <Down> n:host");
        assert_eq!(route(&engine, KeyEvent::down()), GODOT);
        typed(&mut engine, "g");
        let f = facts(&engine, KeyEvent::down());
        assert_eq!(f.explicit, None);
        assert_eq!(route_key(&f), ENGINE);
    }

    /// `x:` is Visual only and `s:` Select only, as `:xmap` and `:smap`.
    #[test]
    fn visual_and_select_handlers_are_apart() {
        let mut engine = engine_with("sethandler <C-g> x:host");
        typed(&mut engine, "v");
        assert_eq!(route(&engine, KeyEvent::ctrl('g')), GODOT);
        let mut engine = engine_with("sethandler <C-g> x:host");
        typed(&mut engine, "gh");
        assert!(engine.mode().is_select());
        assert_eq!(facts(&engine, KeyEvent::ctrl('g')).explicit, None);
        assert_eq!(route(&engine, KeyEvent::ctrl('g')), ENGINE);
        let mut engine = engine_with("sethandler <C-g> s:host");
        typed(&mut engine, "gh");
        assert_eq!(route(&engine, KeyEvent::ctrl('g')), GODOT);
    }

    /// `sethandler <C-s> i:vim`: Ctrl+S in Insert is the engine's even
    /// though Insert mode does nothing with it, so Godot does not save.
    #[test]
    fn a_key_sethandler_gives_to_vim_is_kept_in_every_mode() {
        for (line, keys) in [
            ("sethandler <C-s> i:vim", "i"),
            ("sethandler <C-s> n:vim", ""),
            ("sethandler <C-s> v:vim", "v"),
        ] {
            let mut engine = engine_with(line);
            if !keys.is_empty() {
                typed(&mut engine, keys);
            }
            let f = facts(&engine, KeyEvent::ctrl('s'));
            assert_eq!(decide(&f), (ENGINE, Rule::Sethandler), "{line}");
            assert!(engine_keeps(&f), "{line}");
        }
        // Without the line, a key the engine claims but ignores is not kept.
        let mut engine = VimEngine::new();
        typed(&mut engine, "i");
        let f = facts(&engine, KeyEvent::ctrl('o'));
        assert!(!engine_keeps(&f));
        let mut engine = VimEngine::new();
        typed(&mut engine, "i<C-r>");
        assert!(
            engine_keeps(&facts(&engine, KeyEvent::enter())),
            "a held key"
        );
    }

    /// Ctrl+O is Vim's jump back and Godot's Open Scene (#104): the checkbox
    /// decides, and the notice names the side it gave the key to.
    #[test]
    fn a_key_the_checkbox_decides_against_a_shortcut_earns_the_contested_notice() {
        let engine = VimEngine::new();
        let mut f = facts(&engine, KeyEvent::ctrl('o'));
        f.godot.godot_binds = true;
        f.godot.shortcut = true;
        assert_eq!(decide(&f), (ENGINE, Rule::Claim));
        assert_eq!(key_notice(&f), Some(KeyNotice::Contested { to_vim: true }));
        f.vim_keys_priority = false;
        assert_eq!(key_notice(&f), Some(KeyNotice::Contested { to_vim: false }));
    }

    #[test]
    fn no_contested_notice_without_an_editor_shortcut_or_for_escape() {
        let engine = VimEngine::new();
        // Only a `ui_*` action binds it, as arrows and Enter are bound.
        let mut f = facts(&engine, KeyEvent::ctrl('a'));
        f.godot.godot_binds = true;
        assert_eq!(key_notice(&f), None);
        let mut esc = facts(&engine, KeyEvent::ctrl('c'));
        esc.godot.godot_binds = true;
        esc.godot.shortcut = true;
        assert_eq!(key_notice(&esc), None);
        // A key the user assigned goes to Godot before the checkbox.
        f.godot.shortcut = true;
        f.godot.user_assigned = true;
        assert_eq!(decide(&f), (GODOT, Rule::UserAssigned));
        assert_eq!(key_notice(&f), None);
        // A mapping keeps it without asking the checkbox.
        let engine = engine_with("nnoremap <C-o> x");
        let mut f = facts(&engine, KeyEvent::ctrl('o'));
        f.godot.godot_binds = true;
        f.godot.shortcut = true;
        assert_eq!(key_notice(&f), None);
    }

    #[test]
    fn a_passthrough_entry_godot_gets_anyway_is_redundant() {
        let engine = VimEngine::new();
        let unclaimed = KeyEvent::new(Key::Char('x'), Modifiers::CTRL | Modifiers::SHIFT);
        let claimed = KeyEvent::ctrl('a');
        let keys: HashSet<KeyEvent> = [
            unclaimed,
            claimed,
            KeyEvent::new(Key::F(3), Modifiers::NONE),
        ]
        .into();
        let read = |key| {
            RouteFacts::read(
                &engine,
                key,
                &keys,
                GodotFacts::default(),
                true,
                None,
                false,
            )
        };
        assert_eq!(read(unclaimed).claim, KeyClaim::Host);
        assert_eq!(
            key_notice(&read(unclaimed)),
            Some(KeyNotice::RedundantPassthrough)
        );
        assert_eq!(
            key_notice(&read(KeyEvent::new(Key::F(3), Modifiers::NONE))),
            Some(KeyNotice::RedundantPassthrough)
        );
        assert_eq!(decide(&read(claimed)), (GODOT, Rule::Passthrough));
        assert_eq!(
            key_notice(&read(claimed)),
            None,
            "the entry takes it from Vim"
        );
        // A printable key Normal does not use would type nothing without it.
        let q: HashSet<KeyEvent> = [KeyEvent::char('Q')].into();
        let f = RouteFacts::read(
            &engine,
            KeyEvent::char('Q'),
            &q,
            GodotFacts::default(),
            true,
            None,
            false,
        );
        assert_eq!(key_notice(&f), None);
    }

    #[test]
    fn a_shortcut_moves_a_key_only_when_the_engine_would_have_it() {
        let engine = VimEngine::new();
        let assigned = GodotFacts {
            user_assigned: true,
            godot_binds: true,
            ..GodotFacts::default()
        };
        let read = |engine: &VimEngine, key| {
            RouteFacts::read(engine, key, &HashSet::new(), assigned, true, None, false)
        };
        assert!(moved_by_shortcut(&read(&engine, KeyEvent::ctrl('x'))));
        // Godot would have these without the shortcut.
        assert!(!moved_by_shortcut(&read(
            &engine,
            KeyEvent::new(Key::F(5), Modifiers::NONE)
        )));
        let unclaimed = KeyEvent::new(Key::Char('x'), Modifiers::CTRL | Modifiers::SHIFT);
        assert!(!moved_by_shortcut(&read(&engine, unclaimed)));
        // Escape-class keys and mapped keys stay Vim's.
        assert!(!moved_by_shortcut(&read(&engine, KeyEvent::ctrl('c'))));
        let mapped = engine_with("nnoremap <C-x> j");
        assert!(!moved_by_shortcut(&read(&mapped, KeyEvent::ctrl('x'))));
        let handed = engine_with("sethandler <C-x> a:vim");
        assert!(!moved_by_shortcut(&read(&handed, KeyEvent::ctrl('x'))));
    }

    #[test]
    fn native_insert_is_on() {
        let mut h = crate::testing::Harness::new("one\n");
        assert!(h.engine().native_insert());
        h.feed("i");
        let f = facts(h.engine(), KeyEvent::char('x'));
        assert_eq!(
            route_key(&f),
            Decision::Route(KeyRoute::HostTypes(HostKeyClass::Typing))
        );
        let left = facts(h.engine(), KeyEvent::new(Key::Left, Modifiers::NONE));
        assert_eq!(
            route_key(&left),
            Decision::Route(KeyRoute::HostTypes(HostKeyClass::Move))
        );
    }

    /// A key that types and starts a longer Insert mapping: Godot types it,
    /// except with extra carets, where the engine holds it.
    #[test]
    fn a_mapping_prefix_is_typed_by_godot() {
        let mut h = crate::testing::Harness::with_engine(engine_with("inoremap jk <Esc>"), "\n");
        h.feed("i");
        let mut f = facts(h.engine(), KeyEvent::char('j'));
        assert_eq!(f.claim, KeyClaim::Prefix);
        assert_eq!(
            decide(&f),
            (
                Decision::Route(KeyRoute::HostTypes(HostKeyClass::Typing)),
                Rule::Prefix
            )
        );
        f.extra_carets = true;
        assert_eq!(route_key(&f), ENGINE);
    }

    /// Godot's extra carets type through the engine, which takes them.
    #[test]
    fn extra_godot_carets_route_insert_typing_to_the_engine() {
        let mut h = crate::testing::Harness::new("one\n");
        h.feed("i");
        let mut f = facts(h.engine(), KeyEvent::char('x'));
        f.extra_carets = true;
        assert_eq!(route_key(&f), ENGINE);
    }

    /// An abbreviation the key completes is the engine's to expand.
    #[test]
    fn a_key_that_completes_an_abbreviation_is_the_engines() {
        let mut h = crate::testing::Harness::with_engine(engine_with("iabbrev teh the"), "\n");
        h.feed("iteh");
        let text = h.text();
        let doc = Some((text.as_str(), 3));
        let f = RouteFacts::read(
            h.engine(),
            KeyEvent::char(' '),
            &HashSet::new(),
            GodotFacts::default(),
            true,
            doc,
            false,
        );
        assert_eq!(route_key(&f), ENGINE);
    }
}
