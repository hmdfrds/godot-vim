//! GodotVim — Vim emulation for Godot's CodeEdit via GDExtension.
//!
//! This crate is a GDExtension plugin that wires **vim-core** (a standalone
//! Vim engine in Rust) into Godot's script editor. The major subsystems:
//!
//! - [`bridge`] — CodeEdit <-> vim-core document/input translation.
//! - [`effects`] — Applies engine effects (edits, cursor, scroll) to CodeEdit.
//! - [`host`] — Fulfills engine host requests (file I/O, clipboard, custom commands).
//! - [`controller`] — Per-editor lifecycle: owns the engine instance, pumps the
//!   input -> engine -> effects -> host loop each frame. Contains sub-modules
//!   for completion interception, key passthrough, performance tracking, and
//!   vimdebug state.
//! - [`config`] — `.godot-vimrc` parsing, preset management, and mapping dialog.
//! - [`ui`] — Status bar, cursor overlay (GLSL shader), and line number gutter.
//! - [`settings`] — EditorSettings registration and typed accessors.
//! - [`ftplugin`]: filetype detection and the per-language `:setlocal` lines.
//! - [`navigation`] — Cross-panel `Ctrl+hjkl` focus movement and dock keyboard nav.
//! - [`plugin`] — [`GodotVimCore`] node that manages controller lifecycle and input routing.
//!
//! # Keystroke Data Flow
//!
//! ```text
//! Godot InputEvent
//!   │
//!   ▼
//! plugin::input  ──parse──▶  bridge::input::parse_godot_key
//!   │                              │
//!   ▼                              ▼
//! controller::process_single_key   KeyEvent
//!   │
//!   ├─1─▶ controller::sync::begin_entry  (pull Godot's edits, cursor, viewport)
//!   │
//!   ├─2─▶ VimSession<GodotHost>::process_key(KeyEvent)
//!   │         │
//!   │         ▼
//!   │     GodotHost::apply_effects  →  effects::dispatch (two-pass)
//!   │
//!   ├─3─▶ effects::dispatch  (two-pass: text mutations, then cursor/scroll/mode)
//!   │         │
//!   │         ▼
//!   │     bridge::port::TextEditorPort  →  Gd<CodeEdit> mutations
//!   │
//!   ├─4─▶ host::dispatch  (file I/O, clipboard, shell, custom commands)
//!   │
//!   └─5─▶ ui::coordinator::update(ui_snapshot())  →  status bar, cursor overlay
//! ```
//!
//! # Reading Guide
//!
//! To understand the codebase, follow the keystroke pipeline:
//! 1. [`bridge`] — how Godot types become engine types (start with `input.rs`, then `codec.rs`)
//! 2. [`controller`] — the orchestration loop (`process.rs` is the entry point)
//! 3. [`effects`] — how engine output becomes CodeEdit mutations (`dispatch.rs`)
//! 4. [`host`] — how the engine requests services from the shell (`dispatch.rs`)
//! 5. [`ui`] — how state becomes pixels (`coordinator.rs`, `snapshot.rs`)
//!
//! Cross-cutting modules (`config`, `settings`, `state`, `safety`) can be read
//! on demand as the pipeline modules reference them.

use godot::prelude::*;

// Pipeline modules (ordered by keystroke data flow: input -> engine -> effects -> host -> ui).
mod actions;
mod bridge;
mod controller;
mod effects;
mod ftplugin;
mod host;
mod multi_cursor;
mod ui;

// Cross-cutting concerns (referenced on demand by the pipeline modules above).
mod config;
mod logging;
mod navigation;
mod platform;
mod plugin;
mod safety;
mod scene_tree;
mod settings;
mod state;
mod types;

#[cfg(test)]
mod testing;

struct GodotVimExt;

#[gdextension]
// SAFETY: The gdext `#[gdextension]` macro requires an unsafe impl to register
// this crate as a GDExtension library. The safety contract holds because:
//   1. All Godot callbacks run on the main thread (no Send/Sync issues).
//   2. All `Gd<T>` references are scoped to their callback lifetimes.
//   3. Rust panics are caught by `safety::panic_guard` at every signal handler
//      boundary, preventing unwinding across the FFI.
unsafe impl ExtensionLibrary for GodotVimExt {
    fn on_stage_init(stage: InitStage) {
        // Scene is the earliest stage where Godot's print macros work;
        // calling godot_print! at Servers or Core stage panics.
        if stage == InitStage::Scene {
            logging::init();
        }
    }
}

#[cfg(test)]
mod tests {
    /// gdext refuses to start on a Godot older than the API it was compiled
    /// against (`godot-ffi/src/interface_init.rs`, whole version triple), so
    /// that API must be exactly the oldest Godot the manifest admits.
    #[test]
    fn godot_api_matches_compatibility_minimum() {
        let manifest = include_str!("../addons/godot_vim/godot_vim.gdextension");
        let minimum = manifest
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once('=')?;
                (key.trim() == "compatibility_minimum").then(|| value.trim().trim_matches('"'))
            })
            .expect("compatibility_minimum missing from godot_vim.gdextension");
        // Godot reads up to three dot-separated parts; a missing part is 0.
        let mut parts = minimum.split('.').map(|p| {
            p.parse::<u8>()
                .expect("compatibility_minimum is not a version")
        });
        let mut next = || parts.next().unwrap_or(0);
        let minimum = (next(), next(), next());

        assert_eq!(
            godot::init::GdextBuild::godot_static_version_triple(),
            minimum,
            "godot is built against a different API than compatibility_minimum; \
             set the matching api-4-N feature on the godot dependency"
        );
    }

    fn rust_sources() -> Vec<(std::path::PathBuf, String)> {
        fn visit(dir: &std::path::Path, out: &mut Vec<(std::path::PathBuf, String)>) {
            for entry in std::fs::read_dir(dir).expect("read src") {
                let path = entry.expect("dir entry").path();
                if path.is_dir() {
                    visit(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let src = std::fs::read_to_string(&path).expect("read file");
                    out.push((path, src));
                }
            }
        }
        let mut out = Vec::new();
        visit(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut out,
        );
        out
    }

    /// gdext 0.6 makes a non-tool class an inert placeholder in the editor,
    /// where every class of this plugin runs.
    #[test]
    fn every_godot_class_is_a_tool_class() {
        let mut missing = Vec::new();
        for (path, src) in rust_sources() {
            let mut lines = src.lines().enumerate();
            while let Some((i, line)) = lines.next() {
                if line.trim() == "#[derive(GodotClass)]" {
                    let class = lines.next().map_or("", |(_, l)| l.trim());
                    if !class.starts_with("#[class(tool") {
                        missing.push(format!("{}:{}", path.display(), i + 1));
                    }
                }
            }
        }
        assert!(
            missing.is_empty(),
            "add `tool` to these #[class(...)] attributes: {missing:?}"
        );
    }

    /// Godot binds `end_action` to `end_complex_operation` (text_edit.cpp
    /// `_bind_methods`), so a call closes whatever complex operation is open.
    #[test]
    fn no_end_action_in_src() {
        let needle = ["end", "_action("].concat();
        let users: Vec<String> = rust_sources()
            .into_iter()
            .filter(|(_, src)| src.contains(&needle))
            .map(|(path, _)| path.display().to_string())
            .collect();
        assert!(users.is_empty(), "{needle} in {users:?}");
    }

    /// An empty complex operation chains Godot's undo, so the one guard
    /// opens only after a non-empty change list.
    #[test]
    fn one_complex_op_guard_site_after_a_change_list() {
        let needle = ["ComplexOpGuard", "::new("].concat();
        let mut sites = Vec::new();
        for (path, src) in rust_sources() {
            let lines: Vec<&str> = src.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                if line.contains(&needle) {
                    let enclosing_if = lines[..i]
                        .iter()
                        .rev()
                        .map(|l| l.trim())
                        .find(|l| l.starts_with("if "))
                        .map(str::to_owned);
                    sites.push((format!("{}:{}", path.display(), i + 1), enclosing_if));
                }
            }
        }
        assert_eq!(sites.len(), 1, "{needle} sites: {sites:?}");
        assert_eq!(
            sites[0].1,
            Some("if !changes.is_empty() {".to_owned()),
            "{needle} at {}",
            sites[0].0
        );

        // The pass's operation is the one other owner: it opens right
        // before that guard, so it too opens only for a change.
        let dispatch = include_str!("effects/dispatch.rs");
        let guard_at = dispatch
            .lines()
            .position(|l| l.contains(&needle) && !l.trim_start().starts_with("//"))
            .expect("the guard site");
        let open_call = ["pass_undo::", "open_pass("].concat();
        assert_eq!(
            dispatch.lines().nth(guard_at - 1).map(str::trim),
            Some(format!("super::{open_call}pass_undo, editor);").as_str()),
        );
        let begin = [".begin_complex", "_operation()"].concat();
        let mut owners: Vec<String> = rust_sources()
            .into_iter()
            .filter(|(path, _)| !path.components().any(|c| c.as_os_str() == "testing"))
            .flat_map(|(path, src)| {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                src.lines()
                    .filter(|l| l.contains(&begin) && !l.trim_start().starts_with("//"))
                    .map(|_| name.clone().unwrap_or_default())
                    .collect::<Vec<_>>()
            })
            .collect();
        owners.sort();
        assert_eq!(
            owners,
            ["dispatch.rs", "pass_undo.rs", "port_impl.rs"],
            "{begin} callers"
        );
        let open_sites: Vec<String> = rust_sources()
            .into_iter()
            .filter(|(path, _)| !path.components().any(|c| c.as_os_str() == "testing"))
            .filter(|(_, src)| src.contains(&open_call))
            .map(|(path, _)| path.display().to_string())
            .collect();
        assert_eq!(open_sites.len(), 1, "open_pass callers: {open_sites:?}");
    }

    /// `pull` only observes Godot: it never opens an edit action or a
    /// complex operation, which would chain into Godot's undo.
    #[test]
    fn sync_opens_no_godot_action_or_complex_operation() {
        let src = include_str!("controller/sync.rs");
        for needle in [
            ["start", "_action("].concat(),
            ["end", "_action("].concat(),
            ["begin_complex", "_operation("].concat(),
            ["end_complex", "_operation("].concat(),
            ["ComplexOp", "Guard"].concat(),
        ] {
            assert!(!src.contains(&needle), "{needle} in controller/sync.rs");
        }
    }

    /// Godot's undo and redo are classified by reading alone: no edit
    /// action, no complex operation, and Godot's own undo or redo is never
    /// called from there.
    #[test]
    fn undo_route_opens_no_godot_action_and_calls_no_godot_undo() {
        let src = include_str!("controller/undo_route.rs");
        for needle in [
            ["start", "_action("].concat(),
            ["end", "_action("].concat(),
            ["begin_complex", "_operation("].concat(),
            ["end_complex", "_operation("].concat(),
            ["ComplexOp", "Guard"].concat(),
            [".un", "do("].concat(),
            [".re", "do("].concat(),
        ] {
            assert!(
                !src.contains(&needle),
                "{needle} in controller/undo_route.rs"
            );
        }
    }

    /// The route moves the undo tree and adopts Godot's text. It never
    /// reaches the editor to write: the caret and selection are the view
    /// step's, the saved tag and the resource the entry's end.
    #[test]
    fn undo_route_writes_nothing_to_godot() {
        let src = include_str!("controller/undo_route.rs");
        let production = src
            .split_once("\n#[cfg(test)]\nmod ")
            .map_or(src, |(head, _)| head);
        for needle in [
            ["port", "_mut("].concat(),
            ["write", "_resource("].concat(),
            ["tag_saved", "_version("].concat(),
            ["apply", "_effects("].concat(),
            ["notify_name", "_changed("].concat(),
        ] {
            assert!(
                !production.contains(&needle),
                "{needle} in controller/undo_route.rs"
            );
        }
    }

    /// Every engine entry catches up with Godot first: an engine call may
    /// stand only in a function that takes the open `Entry` or opens one
    /// with `begin_entry` above it. `controller.<call>` is the controller's
    /// own wrapper, which opens the entry. `src/testing` is test scaffolding.
    #[test]
    fn engine_entries_go_through_begin_entry() {
        let calls = [
            ".process_key(",
            ".process_timeout(",
            ".drain_and_process_one(",
            ".process_mouse_selection(",
            ".process_click(",
            ".complete_request(",
            ".feed_keys(",
        ];
        let is_fn_start = |line: &str| {
            let t = line.trim_start();
            ["fn ", "pub fn ", "pub(crate) fn ", "pub(super) fn "]
                .iter()
                .any(|p| t.starts_with(p))
        };
        let mut outside = Vec::new();
        for (path, src) in rust_sources() {
            if path.components().any(|c| c.as_os_str() == "testing") {
                continue;
            }
            let production = src
                .split_once("\n#[cfg(test)]\nmod ")
                .map_or(src.as_str(), |(head, _)| head);
            let lines: Vec<&str> = production.lines().collect();
            let mut signature = String::new();
            let mut opened = false;
            for (i, line) in lines.iter().enumerate() {
                if is_fn_start(line) {
                    signature = lines[i..]
                        .iter()
                        .take_while(|l| !l.contains('{'))
                        .chain(lines[i..].iter().find(|l| l.contains('{')))
                        .copied()
                        .collect();
                    opened = false;
                }
                let code = line.trim_start();
                if code.starts_with("//") {
                    continue;
                }
                if code.contains("begin_entry(") {
                    opened = true;
                }
                let calls_engine = calls
                    .iter()
                    .any(|c| code.contains(c) && !code.contains(&format!("controller{c}")));
                if calls_engine && !opened && !signature.contains("Entry<") {
                    outside.push(format!("{}:{}: {}", path.display(), i + 1, code));
                }
            }
        }
        assert!(
            outside.is_empty(),
            "engine calls outside an entry:\n{}",
            outside.join("\n")
        );
    }

    /// vim-core moves its primary cursor to the host's at a key, so each
    /// call that runs keys follows one that reports it, in the same function.
    #[test]
    fn engine_keys_run_after_the_primary_cursor_is_reported() {
        let calls = [
            ".process_key(",
            ".process_timeout(",
            ".drain_and_process_one(",
            ".complete_request(",
            ".cancel_request(",
        ];
        let reports = ["import_carets(", "report_primary("];
        let (mut seen, mut unreported) = (0, Vec::new());
        for (path, src) in rust_sources() {
            if path.components().any(|c| c.as_os_str() == "testing") {
                continue;
            }
            let production = src
                .split_once("\n#[cfg(test)]\nmod ")
                .map_or(src.as_str(), |(head, _)| head);
            let mut reported = false;
            for (i, line) in production.lines().enumerate() {
                let code = line.trim_start();
                if code.starts_with("//") {
                    continue;
                }
                if code.starts_with("fn ") || code.contains(" fn ") {
                    reported = false;
                }
                reported |= reports.iter().any(|r| code.contains(r));
                if calls
                    .iter()
                    .any(|c| code.contains(c) && !code.contains(&format!("controller{c}")))
                {
                    seen += 1;
                    if !std::mem::take(&mut reported) {
                        unreported.push(format!("{}:{}: {}", path.display(), i + 1, code));
                    }
                }
            }
        }
        assert!(unreported.is_empty(), "{}", unreported.join("\n"));
        assert_eq!(seen, 7, "the calls that run keys");
    }

    /// Undo nodes get their time in one place, `begin_entry`, before its pull
    /// records any.
    #[test]
    fn the_undo_time_is_set_once_before_the_pull() {
        let needle = ["set_undo", "_timestamp("].concat();
        let sites: Vec<String> = rust_sources()
            .into_iter()
            .filter(|(path, _)| !path.components().any(|c| c.as_os_str() == "testing"))
            .flat_map(|(path, src)| vec![path.display().to_string(); src.matches(&needle).count()])
            .collect();
        assert_eq!(sites.len(), 1, "{sites:?}");
        let src = include_str!("controller/sync.rs");
        let entry = &src[src.find("fn begin_entry<").expect("begin_entry")..];
        let set = entry.find(&needle).expect("the time is set");
        assert!(set < entry.find("= pull(").expect("the pull"));
    }

    /// A key is routed on the state its entry pulled: the entry opens
    /// before the overlay plan is built and before `route_key()` runs, the
    /// plan is built only from what the entry pulled, and `route_key()` is
    /// called only inside an open entry.
    #[test]
    fn the_overlay_plan_and_the_route_come_after_the_pull() {
        let production = |src: &'static str| {
            src.split_once("\n#[cfg(test)]\nmod ")
                .map_or(src, |(head, _)| head)
        };
        let body = |src: &'static str, name: &str| -> &'static str {
            let start = src
                .find(&format!("fn {name}("))
                .unwrap_or_else(|| panic!("fn {name} missing"));
            let line_start = src[..start].rfind('\n').map_or(0, |i| i + 1);
            let end = if src[line_start..start].starts_with(' ') {
                "\n    }\n"
            } else {
                "\n}\n"
            };
            let rest = &src[start..];
            &rest[..rest.find(end).expect("end of fn")]
        };
        let order = |src: &str, needles: &[&str]| {
            let at: Vec<usize> = needles
                .iter()
                .map(|n| src.find(n).unwrap_or_else(|| panic!("`{n}` missing")))
                .collect();
            assert!(
                at.windows(2).all(|w| w[0] < w[1]),
                "out of order: {needles:?} at {at:?}"
            );
        };

        let controller = production(include_str!("controller/mod.rs"));
        order(
            body(controller, "process_cycle"),
            &[
                "sync::begin_entry(",
                "plan(route::Pulled::read(",
                "editor_keys.arm(",
                "process::process_cycle_impl(",
            ],
        );
        let process = production(include_str!("controller/process.rs"));
        let cycle = body(process, "process_cycle_impl");
        assert!(cycle[..cycle.find('{').expect("body")].contains("Entry<"));
        order(cycle, &["route::route_key(", "session.process_key("]);

        for (path, src) in rust_sources() {
            let src = src
                .split_once("\n#[cfg(test)]\nmod ")
                .map_or(src.as_str(), |(head, _)| head);
            let lines: Vec<&str> = src.lines().collect();
            let mut signature = String::new();
            for (i, line) in lines.iter().enumerate() {
                let t = line.trim_start();
                if t.starts_with("//") {
                    continue;
                }
                if t.starts_with("fn ") || t.contains(" fn ") {
                    signature = lines[i..]
                        .iter()
                        .take_while(|l| !l.contains('{'))
                        .chain(lines[i..].iter().find(|l| l.contains('{')))
                        .copied()
                        .collect();
                }
                if t.contains("route::route_key(") {
                    assert!(
                        signature.contains("Entry<"),
                        "{}:{}: route_key outside an entry",
                        path.display(),
                        i + 1
                    );
                }
            }
        }

        let input = production(include_str!("plugin/input.rs"));
        let plan = body(input, "overlay_plan");
        assert!(plan.contains("pulled: crate::controller::route::Pulled"));
        for needle in [
            "OverlayFacts {",
            "OverlayPlan {",
            "get_code_completion_selected_index",
        ] {
            assert_eq!(
                input.matches(needle).count(),
                plan.matches(needle).count(),
                "`{needle}` outside overlay_plan: the plan must be built from the pull"
            );
        }
    }

    /// Line spacing and the code font reach the CodeEdit as a theme change
    /// or an editor settings change, so both handlers drop the cached rows
    /// and columns. Godot's signals cannot run under `cargo test`.
    #[test]
    fn the_theme_and_settings_handlers_measure_the_view_again() {
        let plugin = include_str!("plugin/mod.rs");
        let body = |name: &str| {
            let start = plugin
                .find(&format!("fn {name}(&mut self)"))
                .unwrap_or_else(|| panic!("{name} missing"));
            let rest = &plugin[start..];
            &rest[..rest.find("\n    }\n").expect("end of fn")]
        };
        for handler in ["on_editor_theme_changed", "on_editor_settings_notified"] {
            assert!(
                body(handler).contains(".invalidate_view_metrics();"),
                "{handler} does not invalidate the view metrics"
            );
        }
        let attach = include_str!("plugin/attach.rs");
        assert!(attach.contains("callable(\"on_editor_theme_changed\")"));
        assert!(
            attach.contains("connect_deferred(&mut editor, SIG_THEME_CHANGED, &theme_callable)")
        );
        assert!(plugin.contains("call_deferred(\"on_editor_settings_notified\""));
    }

    /// `godot::sys` is gdext's private API and is renamed without notice.
    #[test]
    fn godot_sys_is_used_only_by_safety_engine_loaded() {
        let needle = ["godot", "::sys::"].concat();
        let users: Vec<String> = rust_sources()
            .into_iter()
            .filter(|(path, src)| src.contains(&needle) && !path.ends_with("src/safety.rs"))
            .map(|(path, _)| path.display().to_string())
            .collect();
        assert!(
            users.is_empty(),
            "call crate::safety::engine_loaded() instead: {users:?}"
        );
    }
}
