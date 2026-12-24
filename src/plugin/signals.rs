//! Signal connection helpers that encapsulate the `is_connected` guard +
//! connect/disconnect pattern used across `attach.rs`, `lifecycle.rs`,
//! and `floating.rs`.

use godot::classes::object::ConnectFlags;
use godot::classes::Object;
use godot::prelude::*;

// ── Signal name constants ────────────────────────────────────────────
//
// Canonical registry of Godot signal names used by the plugin subsystem.
// Per-editor signals (gui_input, caret_changed, etc.) live in attach.rs
// because they are only used locally.

pub(super) const SIG_SETTINGS_CHANGED: &str = "settings_changed";
pub(super) const SIG_EDITOR_SCRIPT_CHANGED: &str = "editor_script_changed";
pub(super) const SIG_GUI_FOCUS_CHANGED: &str = "gui_focus_changed";
pub(super) const SIG_TIMEOUT: &str = "timeout";
pub(super) const SIG_CONFIG_SAVED: &str = "config_saved";
pub(super) const SIG_WINDOW_VISIBILITY_CHANGED: &str = "window_visibility_changed";
pub(super) const SIG_CHILD_ENTERED_TREE: &str = "child_entered_tree";
pub(super) const SIG_TREE_EXITED: &str = "tree_exited";
pub(super) const SIG_FOCUS_ENTERED: &str = "focus_entered";

/// Connect with DEFERRED delivery (idempotent). Required for signals that
/// fire during re-entrant contexts (e.g. `caret_changed` during text edits).
///
/// A handler connected this way must not take a manually managed Object
/// (`Node`, `Control`) as a typed `Gd<T>` parameter. The call waits in Godot's
/// message queue until end of frame, which grants a manually managed argument
/// no refcount, so it can be freed before the queue drains. gdext rejects a
/// freed object during parameter conversion, *before* the handler body runs,
/// so the handler cannot guard itself and the failure surfaces as an engine
/// error nothing in Rust can intercept. Take `Variant` and resolve it with
/// `try_to::<Gd<T>>()` inside the body, as `on_focus_changed`,
/// `on_script_changed` and `perform_attach` do. `RefCounted` arguments such as
/// `InputEvent` are exempt: Godot copies deferred arguments into the queue as
/// `Variant`s, and a `Variant` holding a `RefCounted` payload takes a strong
/// reference to it.
///
/// `deferred_delivery_contract` below is a ratchet on this rule, not a proof
/// of it.
pub(super) fn connect_deferred(
    target: &mut Gd<impl Inherits<Object>>,
    signal: &str,
    callable: &Callable,
) {
    let mut obj = target.clone().upcast::<Object>();
    if !obj.is_connected(signal, callable) {
        let err = obj.connect_flags(signal, callable, ConnectFlags::DEFERRED);
        if err != godot::global::Error::OK {
            log::warn!(
                "Failed to connect signal '{}' (deferred): {:?}",
                signal,
                err
            );
        }
    }
}

/// Connect with immediate delivery (idempotent). Used for signals that must
/// be handled synchronously (e.g. `gui_input` -- deferred delivery would miss
/// the `set_input_as_handled` window).
pub(super) fn connect_immediate(
    target: &mut Gd<impl Inherits<Object>>,
    signal: &str,
    callable: &Callable,
) {
    let mut obj = target.clone().upcast::<Object>();
    if !obj.is_connected(signal, callable) {
        let err = obj.connect(signal, callable);
        if err != godot::global::Error::OK {
            log::warn!(
                "Failed to connect signal '{}' (immediate): {:?}",
                signal,
                err
            );
        }
    }
}

/// Idempotent disconnect. Prevents Godot's "signal not connected" error
/// when detaching from a partially-attached or already-cleaned-up editor.
pub(super) fn safe_disconnect(
    target: &mut Gd<impl Inherits<Object>>,
    signal: &str,
    callable: &Callable,
) {
    if !target.is_instance_valid() {
        return;
    }
    let mut obj = target.clone().upcast::<Object>();
    if obj.is_connected(signal, callable) {
        obj.disconnect(signal, callable);
    }
}

#[cfg(test)]
mod deferred_delivery_contract {
    //! Source-level ratchets on the rule documented on `connect_deferred`.
    //!
    //! Nothing here executes the failure it guards. `Gd<T>` cannot be
    //! constructed under `cargo test` in a cdylib, and the defect lives in
    //! gdext's generated varcall glue, which only a running Godot invokes.
    //! Scanning source instead follows the precedent in `config::sandbox`.
    //!
    //! Known limit: the `#[func]` and helper scans stop at `src/plugin/`,
    //! which is sound only while `connect_deferred` (`pub(super)`) is the
    //! single route to a deferred connection. A raw connection anywhere in
    //! `src`, `connect_flags(.., ConnectFlags::DEFERRED)` included, is
    //! pinned per file by `raw_connection_sites_are_pinned`. Today no
    //! `#[func]` outside `plugin/mod.rs` takes a `Gd<T>` at all.

    /// May take `Gd<T>` because the argument is `RefCounted`. Godot copies
    /// every deferred argument into the queue as a `Variant`, and a `Variant`
    /// holding a `RefCounted` payload takes a strong reference, so the object
    /// cannot be freed before the queue drains whatever the connect flag is.
    /// These need no connect-site check, which is why the one connect site
    /// outside `src/plugin/` (`navigation/filesystem_explorer.rs`, which
    /// cannot see the `pub(super)` helper above) does not have to be scanned.
    const SAFE_BY_REFCOUNT: &[(&str, &str)] = &[
        ("handle_gui_input", "Gd<InputEvent>"),
        ("on_fs_prompt_gui_input", "Gd<InputEvent>"),
        ("on_window_input", "Gd<InputEvent>"),
    ];

    /// May take a manually managed `Gd<T>` *only* because every connect site
    /// is immediate. `Node` is not `RefCounted`, so a queued `Variant` grants
    /// it nothing and the connect flag is the entire safety argument.
    /// `deferred_connection_sites_are_pinned` is what keeps that true.
    const SAFE_BY_IMMEDIATE_CONNECTION: &[(&str, &str)] = &[
        // Connected to nothing: the behaviour suite calls it directly.
        ("debug_undo_counters", "Gd<CodeEdit>"),
        ("on_child_entered_tree", "Gd<Node>"),
    ];

    /// Every file in `src/plugin/`, with its count of `connect_deferred(`
    /// occurrences. Complete because `connect_deferred` is `pub(super)`, so
    /// no file outside this directory can call it, and the module-list
    /// assertion below fails the day a tenth file appears.
    const PLUGIN_FILES: &[(&str, &str, usize)] = &[
        ("android.rs", include_str!("android.rs"), 0),
        ("attach.rs", include_str!("attach.rs"), 8),
        (
            "completion_delay.rs",
            include_str!("completion_delay.rs"),
            0,
        ),
        ("discovery.rs", include_str!("discovery.rs"), 0),
        ("editor_watch.rs", include_str!("editor_watch.rs"), 0),
        ("file_ops.rs", include_str!("file_ops.rs"), 0),
        ("floating.rs", include_str!("floating.rs"), 1),
        ("input.rs", include_str!("input.rs"), 0),
        ("lifecycle.rs", include_str!("lifecycle.rs"), 2),
        ("mod.rs", include_str!("mod.rs"), 0),
        ("notice.rs", include_str!("notice.rs"), 0),
        ("outcome.rs", include_str!("outcome.rs"), 0),
        (
            "processing_guard.rs",
            include_str!("processing_guard.rs"),
            0,
        ),
        // The definition of the helper itself.
        ("signals.rs", include_str!("signals.rs"), 1),
        ("source_cmd.rs", include_str!("source_cmd.rs"), 0),
    ];

    /// Production source only: the test modules cut out, and code after
    /// them kept (`testing::source_scan`).
    ///
    /// Required, not cosmetic: this module lives in `signals.rs` and scans
    /// `signals.rs`, so without the cut its own prose about deferred
    /// connections would be counted as deferred connections. A test-only
    /// method that is not a module, such as `processing_guard.rs` has,
    /// stays.
    fn production(src: &str) -> String {
        crate::testing::source_scan::production(src)
    }

    /// `(name, first `Gd<..>` in the signature)` for every `#[func]` that
    /// takes one, plus the number of `#[func]` blocks parsed.
    ///
    /// Two parsing decisions are load bearing, in opposite directions.
    /// Attribute and comment lines between `#[func]` and the signature are
    /// *skipped*, never read: `mod.rs` carries `// gdext requires Gd<T> by
    /// value` in exactly that gap, and a scanner accumulating the whole block
    /// would read `Gd<` out of a comment and fail a correct patch. The
    /// signature itself is matched on `fn ` anywhere in the line and
    /// accumulated to the closing paren, never on `starts_with("fn ")` and
    /// never one line only: `#[func] pub fn ..` is idiomatic in this crate
    /// (seven uses in `ui/line_numbers.rs`) and rustfmt wraps long
    /// signatures, and either would let a `Gd<T>` parameter through silently.
    /// Anything unrecognised panics rather than being guessed at.
    fn funcs_taking_gd(src: &str) -> (Vec<(String, String)>, usize) {
        let lines: Vec<&str> = src.lines().collect();
        let (mut found, mut parsed) = (Vec::new(), 0usize);
        for (i, line) in lines.iter().enumerate() {
            if !line.trim_start().starts_with("#[func") {
                continue;
            }
            let mut j = i + 1;
            while lines.get(j).is_some_and(|l| {
                let t = l.trim_start();
                t.is_empty() || t.starts_with("#[") || t.starts_with("//")
            }) {
                j += 1;
            }
            assert!(
                lines.get(j).is_some_and(|l| l.contains("fn ")),
                "scanner lost the #[func] block at line {}: expected a signature, found {:?}. \
                 Fix the scanner rather than the source.",
                i + 1,
                lines.get(j)
            );
            parsed += 1;
            let mut signature = String::new();
            for line in &lines[j..] {
                signature.push_str(line.trim());
                if line.contains(')') {
                    break;
                }
                signature.push(' ');
            }
            let head = &signature[signature.find("fn ").unwrap() + 3..];
            let name = head.split(['(', '<']).next().unwrap_or_default().trim();
            if let Some(at) = signature.find("Gd<") {
                let ty = &signature[at..];
                let end = ty.find('>').map_or(ty.len(), |e| e + 1);
                found.push((name.to_string(), ty[..end].to_string()));
            }
        }
        (found, parsed)
    }

    /// The parser above, against the three shapes that have to work. Each was
    /// a live false reading in review: `pub fn` (seven uses in
    /// `ui/line_numbers.rs`) silently misattributes a later signature and
    /// would pass a `Gd<T>` handler; a wrapped signature hides its parameters
    /// from a one-line match; and the `Gd<T>` inside the `#[allow]` comment in
    /// `mod.rs` is read as a parameter by a block-accumulating scan.
    #[test]
    fn the_parser_reads_the_shapes_this_crate_actually_writes() {
        const SAMPLE: &str = r"
    #[func]
    pub fn takes_gd_behind_pub(&mut self, node: Gd<Node>) {}

    #[func]
    fn wrapped(
        &mut self,
        event: Gd<InputEvent>,
    ) {}

    #[func]
    #[allow(clippy::needless_pass_by_value)] // gdext requires Gd<T> by value
    fn commented(&mut self, value: i64) {}

    #[func]
    fn plain(&mut self) {}
";
        let (found, parsed) = funcs_taking_gd(SAMPLE);
        assert_eq!(parsed, 4);
        assert_eq!(
            found,
            [
                ("takes_gd_behind_pub".to_string(), "Gd<Node>".to_string()),
                ("wrapped".to_string(), "Gd<InputEvent>".to_string()),
            ]
        );
    }

    /// A `#[func]` may take a manually managed `Gd<T>` only with a recorded
    /// reason. Catches a new handler taking one, and an existing `Variant`
    /// handler being tightened back to a typed parameter.
    #[test]
    fn every_func_taking_a_godot_object_has_a_recorded_reason() {
        let (mut found, parsed) = funcs_taking_gd(&production(include_str!("mod.rs")));
        assert!(
            parsed >= 20,
            "scanner parsed only {parsed} #[func] blocks in plugin/mod.rs, so it has stopped \
             tracking the file it is supposed to guard"
        );
        found.sort();
        let mut expected: Vec<(String, String)> = SAFE_BY_REFCOUNT
            .iter()
            .chain(SAFE_BY_IMMEDIATE_CONNECTION)
            .map(|(n, t)| ((*n).to_string(), (*t).to_string()))
            .collect();
        expected.sort();
        assert_eq!(
            found, expected,
            "a #[func] takes a Gd<T> that is not accounted for above. If Godot can reach it \
             through the message queue, gdext rejects a freed argument during parameter \
             conversion and the body never runs: take `Variant` and resolve with `try_to` \
             in the body, the way `on_focus_changed` does. Otherwise add it to \
             SAFE_BY_REFCOUNT or SAFE_BY_IMMEDIATE_CONNECTION with the reason."
        );
    }

    /// The immediate connections, pinned per file: the allowlist. An
    /// immediate slot on the plugin runs inside Godot's call, where a key
    /// may already hold the plugin and the bind fails, so a new one must
    /// say why it cannot be deferred or a Rust callable.
    const IMMEDIATE_SITES: &[(&str, usize)] = &[
        ("android.rs", 2),
        ("attach.rs", 2),
        ("completion_delay.rs", 1),
        ("floating.rs", 6),
        ("lifecycle.rs", 5),
        ("mod.rs", 3),
        ("signals.rs", 1),
    ];

    #[test]
    fn immediate_connection_sites_are_pinned() {
        for (name, src, _) in PLUGIN_FILES {
            let actual = production(src).matches("connect_immediate(").count();
            let allowed = IMMEDIATE_SITES
                .iter()
                .find(|(n, _)| n == name)
                .map_or(0, |(_, count)| *count);
            assert_eq!(
                actual, allowed,
                "{name} now has {actual} `connect_immediate(` occurrences, not {allowed}. A \
                 slot on the plugin that runs inside an edit or a key fails to bind while \
                 the plugin is held: use a Rust callable that never binds it (editor_watch.rs)."
            );
        }
    }

    /// Every other way to connect, pinned per file, so a plugin slot cannot
    /// reach a signal past the two helpers counted above: `.connect(`,
    /// `connect_flags(`, `connect_ex(`, Godot's own `"connect"` through
    /// `call`, a typed `.signals()` handle and `Callable::from_object_method`.
    const RAW_CONNECT_SHAPES: &[&str] = &[
        ".connect(",
        "connect_flags(",
        "connect_ex(",
        "\"connect\"",
        ".signals()",
        "from_object_method(",
    ];
    /// Every file under `src`, by its path from `src`: a helper anywhere in
    /// the crate can be handed a plugin callable.
    const RAW_CONNECT_SITES: &[(&str, usize)] = &[
        // A Rust callable linked to the editor, which never binds the
        // plugin (`the_editor_watches_never_bind_the_plugin`).
        ("plugin/editor_watch.rs", 1),
        // A one-shot `process_frame` slot on its own runner object.
        ("plugin/file_ops.rs", 3),
        // The bodies of `connect_deferred` and `connect_immediate`.
        ("plugin/signals.rs", 2),
        // Slots on the explorer's own prompt.
        ("navigation/filesystem_explorer.rs", 2),
        // Slots on the line-number gutter, the dialog and the debugger
        // themselves, never on the plugin.
        ("ui/line_numbers.rs", 3),
        ("ui/mapping_dialog.rs", 11),
        ("ui/operator_debugger.rs", 1),
    ];

    fn raw_connections(src: &str) -> usize {
        RAW_CONNECT_SHAPES
            .iter()
            .map(|shape| src.matches(shape).count())
            .sum()
    }

    #[test]
    fn raw_connection_sites_are_pinned() {
        let sources = crate::testing::source_scan::crate_production_sources();
        assert!(sources.iter().any(|(n, _)| n == "plugin/signals.rs"));
        for (name, src) in &sources {
            let actual = raw_connections(src);
            let allowed = RAW_CONNECT_SITES
                .iter()
                .find(|(n, _)| n == name)
                .map_or(0, |(_, count)| *count);
            assert_eq!(
                actual, allowed,
                "{name} now has {actual} raw connections, not {allowed}. Connect a plugin \
                 slot through connect_deferred or connect_immediate, whose sites are pinned, \
                 or watch the editor with a Rust callable (editor_watch.rs). A slot on an \
                 object of its own goes in RAW_CONNECT_SITES with the reason."
            );
        }
    }

    /// The watch on the attached editor never binds the plugin: its slots
    /// (`code_completion_requested`, `draw`) are Rust callables linked to
    /// the editor.
    #[test]
    fn the_editor_watches_never_bind_the_plugin() {
        let src = production(include_str!("editor_watch.rs"));
        assert!(!src.contains(".callable("), "a slot bound to the plugin");
        assert!(!src.contains("#[func]"));
        assert!(!src.contains("GodotVimCore"));
        assert_eq!(src.matches("Callable::from_linked_fn(").count(), 2);
    }

    /// The set of deferred connections, pinned per file.
    ///
    /// This is the only assertion that catches the other half of the rule:
    /// flipping an existing `Gd<T>` handler from `connect_immediate` to
    /// `connect_deferred` changes no signature at all, so the scan above
    /// stays green while `SAFE_BY_IMMEDIATE_CONNECTION` quietly becomes a
    /// false claim. It is a count, so a same-file compensating edit still
    /// passes; per-file narrows that to one file.
    #[test]
    fn deferred_connection_sites_are_pinned() {
        let mod_rs = production(include_str!("mod.rs"));
        let mut modules: Vec<&str> = mod_rs
            .lines()
            .filter_map(|l| l.strip_prefix("mod ")?.strip_suffix(';'))
            .collect();
        modules.sort_unstable();
        let mut scanned: Vec<&str> = PLUGIN_FILES
            .iter()
            .map(|(name, _, _)| name.trim_end_matches(".rs"))
            .filter(|name| *name != "mod")
            .collect();
        scanned.sort_unstable();
        assert_eq!(
            modules, scanned,
            "src/plugin/ gained or lost a module, so the scan below no longer covers every \
             file that can call the pub(super) connect_deferred helper. Add it to PLUGIN_FILES."
        );

        for (name, src, expected) in PLUGIN_FILES {
            let actual = production(src).matches("connect_deferred(").count();
            assert_eq!(
                actual, *expected,
                "{name} now has {actual} `connect_deferred(` occurrences, not {expected}. A \
                 handler reached this way runs a frame after the signal fired, so a manually \
                 managed argument may already be freed. Confirm the handler takes `Variant`, \
                 a value type, or a RefCounted object, then update this count."
            );
        }
    }
}
