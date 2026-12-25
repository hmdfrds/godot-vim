//! Lifecycle manager for all Vim UI overlays on a `CodeEdit`.
//!
//! Each overlay (cursor, status bar, line numbers, search highlights, etc.) is
//! a separate Godot node or plain-Rust struct. This coordinator owns them all
//! behind `Option<Gd<T>>` slots so that attach/detach is atomic: either all
//! overlays exist, or none do. The `update()` method is called once per
//! keystroke with a `UiSnapshot` and fans out to each subsystem.

use godot::classes::control::{LayoutPreset, MouseFilter};
use godot::classes::text_edit::CaretType;
use godot::classes::{CodeEdit, Control, Node};
use godot::obj::NewAlloc;
use godot::prelude::*;
use vim_core::VimString;

use vim_core::primitives::{CommandLinePrompt, CursorStyle, Direction, Mode};

use super::block_visual::BlockVisualOverlay;
use super::cursor_shape::{compute_cursor_geometry, VimCursor};
use super::highlight_yank::HighlightYankOverlay;
use super::inccommand::InccommandOverlay;
use super::line_numbers::LineNumberManager;
use super::native_caret::NativeCaretColor;
use super::operator_debugger::DebugRangeOverlay;
use super::search_hl::SearchHighlighter;
use super::soft_keyboard::SoftKeyboard;
use super::status_bar::{self, VimStatusBar};
use super::virtual_text::VirtualTextOverlay;
use super::CursorColorMap;
use crate::types::{CharLineCol, StatusMessage, UiSnapshot};

// ─────────────────────────────────────────────────────────────────────────────
// Overlay-validity guard
// ─────────────────────────────────────────────────────────────────────────────

/// Run `body` only when the overlay slot is Some AND its node is still alive.
/// Foreign-editor frees auto-free our overlay CHILDREN while these Option<Gd<T>>
/// slots still hold dangling handles; calling bind_mut()/set_visible() on them
/// panics with "... after it has been freed". This guard makes every access safe.
macro_rules! with_valid_overlay {
    ($slot:expr, |$node:ident| $body:expr) => {
        if let Some(ref mut $node) = $slot {
            if $node.is_instance_valid() {
                $body
            } else {
                log::warn!("overlay access skipped: instance freed");
            }
        }
    };
}

/// Helper alternative for sites where the macro causes borrow-checker conflicts.
/// Returns `Some(&mut Gd<T>)` only when the slot is occupied and the node is live.
fn valid_mut<T: godot::prelude::GodotClass>(slot: &mut Option<Gd<T>>) -> Option<&mut Gd<T>> {
    match slot {
        Some(g) if g.is_instance_valid() => Some(g),
        Some(_) => {
            log::warn!("overlay access skipped: instance freed");
            None
        }
        None => None,
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Sub-structs
// ─────────────────────────────────────────────────────────────────────────────

/// Editor properties we override on attach and must restore on detach.
#[derive(Default)]
struct SavedEditorState {
    caret_type: Option<CaretType>,
}

/// Per-frame dirty cache. Prevents redundant overlay repaints by comparing
/// the current snapshot against the previous one.
struct DirtyCache {
    last_mode: Option<Mode>,
    /// Stores the full value (not just is_none) so an unchanged persistent
    /// message like `Info("3 lines yanked")` doesn't trigger a repaint every
    /// keystroke.
    last_message: StatusMessage,
    last_recording: Option<char>,
    last_pending_command: Option<VimString>,
    last_pending_keys: Option<VimString>,
    last_cursor_count: usize,
    cached_visual_head: Option<CharLineCol>,
}

impl Default for DirtyCache {
    fn default() -> Self {
        Self {
            last_mode: None,
            last_message: StatusMessage::None,
            last_recording: None,
            last_pending_command: None,
            last_pending_keys: None,
            last_cursor_count: 1,
            cached_visual_head: None,
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// UiCoordinator
// ─────────────────────────────────────────────────────────────────────────────

/// Remove orphaned overlay nodes from a previous attach that didn't clean up
/// (panic during attach, hot-reload, crash recovery). One pass over the
/// editor's children covers all plugin-registered overlay types.
fn remove_orphaned_overlays(editor: &Gd<CodeEdit>) {
    const OVERLAY_CLASSES: &[&str] = &[
        "VimCursor",
        "VimStatusBar",
        "InccommandOverlay",
        "DebugRangeOverlay",
        "VirtualTextOverlay",
        "HighlightYankOverlay",
        "BlockVisualOverlay",
        "LineNumberManager",
    ];
    let editor_node = editor.clone().upcast::<Node>();
    for child in editor_node.get_children().iter_shared() {
        let class_name = child.get_class().to_string();
        if OVERLAY_CLASSES.contains(&class_name.as_str()) {
            log::warn!(
                "ui::attach: removing orphaned {} (instance #{})",
                class_name,
                child.instance_id().to_i64()
            );
            let mut orphan = child;
            if let Some(mut parent) = orphan.get_parent() {
                parent.remove_child(&orphan);
            }
            orphan.queue_free();
        }
    }
}

pub(crate) struct UiCoordinator {
    status_bar: Option<Gd<VimStatusBar>>,
    cursor: Option<Gd<VimCursor>>,
    line_numbers: Option<Gd<LineNumberManager>>,
    /// Plain Rust -- not a Godot node. Drives CodeEdit's built-in search API.
    search_hl: SearchHighlighter,
    inccommand: Option<Gd<InccommandOverlay>>,
    saved: SavedEditorState,
    native_caret: NativeCaretColor,
    soft_keyboard: SoftKeyboard,
    /// When false, the native Godot caret is used instead of VimCursor.
    /// Toggled by user settings; requires swapping caret_color overrides.
    cursor_enabled: bool,
    cache: DirtyCache,
    debug_overlay: Option<Gd<DebugRangeOverlay>>,
    virtual_text: Option<Gd<VirtualTextOverlay>>,
    highlight_yank: Option<Gd<HighlightYankOverlay>>,
    block_visual: Option<Gd<BlockVisualOverlay>>,
    shaped_cache: super::cursor_shape::ShapedTextCache,
}

impl UiCoordinator {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            status_bar: None,
            cursor: None,
            line_numbers: None,
            search_hl: SearchHighlighter::new(),
            inccommand: None,
            saved: SavedEditorState::default(),
            native_caret: NativeCaretColor::default(),
            soft_keyboard: SoftKeyboard::default(),
            cursor_enabled: true,
            cache: DirtyCache::default(),
            debug_overlay: None,
            virtual_text: None,
            highlight_yank: None,
            block_visual: None,
            shaped_cache: super::cursor_shape::ShapedTextCache::new(),
        }
    }

    /// Inject all UI overlays into `editor`. Also hides the native caret and
    /// cleans up orphaned overlay nodes from a previous session that didn't
    /// detach cleanly (e.g. editor reload, crash recovery).
    pub(crate) fn attach(&mut self, editor: &mut Gd<CodeEdit>) {
        log::debug!("ui::attach: editor=#{}", editor.instance_id().to_i64());

        // ── 0. Remove orphaned overlays from previous attach ──────────
        remove_orphaned_overlays(editor);

        // ── 1. Status bar ────────────────────────────────────────────────
        let bar = VimStatusBar::new_alloc();
        status_bar::inject_status_bar(editor, &bar);
        self.status_bar = Some(bar);

        // ── 2. Cursor ────────────────────────────────────────────────────
        let mut cursor = VimCursor::new_alloc();
        editor.add_child(&cursor.clone().upcast::<Node>());
        // Snap immediately -- without this the cursor lerps from (0,0).
        // This geometry is computed with no visual override (no snapshot exists
        // yet), a different provenance from the keystroke and scroll sites.
        // That is safe only because `positioned` is still false here, which
        // forces set_target's animate branch regardless of `logical`.
        if let Some(geom) = compute_cursor_geometry(&mut self.shaped_cache, editor, None) {
            let mut vim_cursor = cursor.bind_mut();
            vim_cursor.set_target(&geom);
            vim_cursor.force_snap();
        }
        self.cursor = Some(cursor);
        self.cursor_enabled = true;

        // ── 3. Hide native caret ─────────────────────────────────────────
        // Saves the existing override (or None for theme-inherited) so detach
        // can restore the original behavior without leaking our transparent
        // override into future theme changes.
        self.native_caret.attach(editor);

        // ── 3b. Cache caret type ───────────────────────────────────────
        self.saved.caret_type = Some(editor.get_caret_type());
        self.soft_keyboard.attach(editor);

        // ── 4. Line numbers ─────────────────────────────────────────────
        let mut line_numbers = LineNumberManager::new_alloc();
        editor.add_child(&line_numbers.clone().upcast::<Node>());
        line_numbers.bind_mut().attach(editor.clone());
        self.line_numbers = Some(line_numbers);

        // ── 5. Inccommand overlay ────────────────────────────────────────
        self.inccommand = Some(create_overlay::<InccommandOverlay>(editor, 50));

        // ── 6. Debug range overlay ───────────────────────────────────────
        self.debug_overlay = Some(create_overlay::<DebugRangeOverlay>(editor, 60));

        // ── 7. Virtual text overlay ────────────────────────────────────────
        self.virtual_text = Some(create_overlay::<VirtualTextOverlay>(editor, 51));

        // ── 8. Highlight yank overlay ──────────────────────────────────────
        let mut hy_overlay = create_overlay::<HighlightYankOverlay>(editor, 52);
        hy_overlay.set_process(false);
        self.highlight_yank = Some(hy_overlay);

        // ── 9. Block visual selection overlay ──────────────────────────────
        self.block_visual = Some(create_overlay::<BlockVisualOverlay>(editor, 49));
    }

    /// Remove all overlays and restore the editor to its pre-attach state.
    pub(crate) fn detach(&mut self, editor: &mut Gd<CodeEdit>) {
        log::debug!("ui::detach: editor=#{}", editor.instance_id().to_i64());
        // ── 1. Line numbers ──────────────────────────────────────────────
        with_valid_overlay!(self.line_numbers, |ln| {
            ln.bind_mut().detach();
        });
        remove_and_free(&mut self.line_numbers);

        // ── 2. Cursor ────────────────────────────────────────────────────
        remove_and_free(&mut self.cursor);

        self.native_caret.detach(editor);

        if let Some(captured) = self.saved.caret_type.take() {
            let caret_type = godot_caret_type(editor).unwrap_or(captured);
            editor.set_caret_type(caret_type);
        }
        self.soft_keyboard.detach(editor);

        // ── 2b. Inccommand overlay ───────────────────────────────────────
        remove_and_free(&mut self.inccommand);

        // ── 2c. Debug range overlay ─────────────────────────────────────
        remove_and_free(&mut self.debug_overlay);

        // ── 2d. Virtual text overlay ───────────────────────────────────────
        remove_and_free(&mut self.virtual_text);

        // ── 2e. Highlight yank overlay ─────────────────────────────────────
        remove_and_free(&mut self.highlight_yank);

        // ── 2f. Block visual overlay ──────────────────────────────────────
        remove_and_free(&mut self.block_visual);

        // ── 3. Status bar ────────────────────────────────────────────────
        // The recording-indicator tween runs in an infinite loop. It must be
        // killed before freeing the node, or Godot keeps stepping it against
        // a freed panel (use-after-free in the tween list).
        with_valid_overlay!(self.status_bar, |bar| {
            bar.bind_mut().stop_recording_animation();
        });
        remove_and_free(&mut self.status_bar);

        // ── 4. Search highlighting ──────────────────────────────────────
        self.search_hl.clear(editor);

        // ── 5. Clear cached UI state ────────────────────────────────────
        self.cache = DirtyCache::default();
    }

    /// Hard reset after the parent editor has been freed externally.
    ///
    /// The editor (parent node) is already gone, so Godot auto-freed all child
    /// overlay nodes. We drop the stale `Gd<T>` references here to avoid holding
    /// dangling instance IDs, and reset the dirty cache so the next `update()`
    /// after reattach repaints unconditionally.
    pub(crate) fn reset_cached_state(&mut self) {
        self.cache = DirtyCache::default();
        self.saved = SavedEditorState::default();
        self.native_caret = NativeCaretColor::default();
        self.soft_keyboard = SoftKeyboard::default();
        self.cursor_enabled = true;
        self.search_hl = SearchHighlighter::new();
        self.status_bar.take();
        self.cursor.take();
        self.line_numbers.take();
        self.inccommand.take();
        self.debug_overlay.take();
        self.virtual_text.take();
        self.highlight_yank.take();
        self.block_visual.take();
    }

    /// Refresh all overlays from the latest engine snapshot. Called once per
    /// keystroke.
    pub(crate) fn update(&mut self, snap: &UiSnapshot, editor: &mut Gd<CodeEdit>) {
        // Force re-shaping so character widths reflect any text changes.
        // Cost: ~4 FFI calls per keystroke (free + create + add_string +
        // tab_align on one line). Negligible.
        self.shaped_cache.invalidate();

        // ── 1. Status bar ────────────────────────────────────────────────
        // Always repaint while command line is active (every character typed
        // changes display). Otherwise dirty-check individual fields.
        let mode_changed = self.cache.last_mode != Some(snap.mode);
        let message_changed = self.cache.last_message != snap.message;
        let recording_changed = self.cache.last_recording != snap.recording_register;
        let pending_changed = self.cache.last_pending_command.as_deref()
            != Some(snap.pending_command.as_str())
            || self.cache.last_pending_keys.as_deref() != Some(snap.pending_keys.as_str());
        let cursors_changed = self.cache.last_cursor_count != snap.cursor_count;
        let cmdline_active = snap.cmdline.prompt.is_some();
        let vimdebug_active = snap.vimdebug.is_active();

        if mode_changed
            || message_changed
            || recording_changed
            || pending_changed
            || cursors_changed
            || cmdline_active
            || vimdebug_active
        {
            with_valid_overlay!(self.status_bar, |bar| {
                bar.bind_mut().update(snap);
            });
            self.cache.last_mode = Some(snap.mode);
            self.cache.last_message = snap.message.clone();
            self.cache.last_recording = snap.recording_register;
            self.cache.last_pending_command = Some(snap.pending_command.clone());
            self.cache.last_pending_keys = Some(snap.pending_keys.clone());
            self.cache.last_cursor_count = snap.cursor_count;
        }

        // ── 2. Cursor ────────────────────────────────────────────────────
        self.cache.cached_visual_head = snap.visual_head;
        // Bind geometry before the overlay borrow so the borrow checker can
        // see self.shaped_cache and self.cursor as separate field borrows.
        let cursor_geom = compute_cursor_geometry(&mut self.shaped_cache, editor, snap.visual_head);
        if let Some(cursor) = valid_mut(&mut self.cursor) {
            let mut vim_cursor = cursor.bind_mut();
            // Always push mode even without geometry, so the shape doesn't
            // get stuck (e.g. beam lingering after insert-repeat exit).
            vim_cursor.set_style(snap.cursor_style, snap.mode);
            // visual_head: in visual mode, Godot's caret is at the exclusive
            // selection end, but Vim's cursor should render at the head.
            if let Some(geom) = cursor_geom {
                vim_cursor.set_target(&geom);
                drop(vim_cursor);
                cursor.set_visible(self.cursor_enabled);
            } else {
                drop(vim_cursor);
                cursor.set_visible(false);
            }
        }

        // ── 2b. Native caret for multi-cursor, transparent for single ───
        // Multi-cursor: restore native caret color so Godot renders secondary
        // cursors. VimCursor overlay covers the primary (acceptable overlap).
        // Single cursor: transparent (VimCursor handles rendering).
        self.native_caret
            .update(editor, snap.cursor_count, self.cursor_enabled);
        if snap.cursor_count > 1 {
            editor.set_caret_type(mode_to_native_caret(snap.mode));
        }

        // ── 2c. Native caret type (when custom cursor is disabled) ──────
        if !self.cursor_enabled {
            editor.set_caret_type(mode_to_native_caret(snap.mode));
        }

        // ── 2d. On-screen keyboard (Android) ─────────────────────────────
        self.soft_keyboard.update(editor, snap.mode);

        // ── 3. Search highlighting ──────────────────────────────────────
        // Incremental search (`incsearch`): while typing in `/` or `?`, use
        // the live cmdline input so matches highlight in real-time.
        let incsearch_pattern;
        let is_incsearch = matches!(
            snap.cmdline.prompt,
            Some(CommandLinePrompt::SearchForward) | Some(CommandLinePrompt::SearchBackward)
        );
        let effective_search = match snap.cmdline.prompt {
            Some(CommandLinePrompt::SearchForward) if !snap.cmdline.input.is_empty() => {
                incsearch_pattern = (snap.cmdline.input.clone(), Direction::Forward);
                Some(&incsearch_pattern)
            }
            Some(CommandLinePrompt::SearchBackward) if !snap.cmdline.input.is_empty() => {
                incsearch_pattern = (snap.cmdline.input.clone(), Direction::Backward);
                Some(&incsearch_pattern)
            }
            _ => snap.search_pattern.as_ref(),
        };
        // Incsearch with typed input overrides `:noh` -- Vim always shows
        // matches while typing. But an empty `/` prompt must NOT re-show
        // old highlights that were cleared by `:noh`.
        let has_incsearch_input = is_incsearch && !snap.cmdline.input.is_empty();
        let hlsearch = snap.hlsearch_enabled || has_incsearch_input;
        if let Some((pattern, _)) = effective_search {
            log::trace!(
                "ui::update: search={} hlsearch={}",
                pattern.as_str(),
                hlsearch
            );
        }
        self.search_hl.update(editor, effective_search, hlsearch);

        // ── 4. Line numbers: the mode here, the rest signal-driven ──────
        self.set_line_numbers(snap.line_numbers);

        // ── 5. Inccommand preview ────────────────────────────────────────
        // No gate on the Inccommand setting here: the engine emits a preview
        // only while its own `inccommand` option is on, and that option is
        // what `:set inccommand` changes. Gating on the setting as well threw
        // away the preview of a `:set inccommand=nosplit` made while the
        // setting was Off.
        if let Some(ref positions) = snap.substitute_preview {
            if positions.is_empty() {
                self.clear_substitute_preview();
            } else {
                self.update_substitute_preview(positions, editor);
            }
        } else if mode_changed && !snap.mode.is_command_line() {
            // Safety net: clear stale preview on command-line exit even if
            // the engine didn't explicitly emit ClearSubstitutePreview.
            self.clear_substitute_preview();
        }

        // ── 6. Highlight yank ───────────────────────────────────────────
        if let Some(ref yank) = snap.highlight_yank {
            if yank.duration_ms > 0 {
                with_valid_overlay!(self.highlight_yank, |overlay| {
                    overlay.bind_mut().show_yank(
                        yank.start,
                        yank.end,
                        yank.duration_ms,
                        yank.shape,
                        editor,
                    );
                });
            }
        }

        // ── 7. Block visual overlay ──────────────────────────────────────
        if let Some(ref bv) = snap.block_visual {
            with_valid_overlay!(self.block_visual, |overlay| {
                overlay.bind_mut().update_block(
                    bv.anchor_line,
                    bv.anchor_col,
                    bv.head_line,
                    bv.head_col,
                    editor,
                );
            });
        } else {
            self.clear_block_visual();
        }

        // ── 8. Debug range overlay ───────────────────────────────────────
        match snap.vimdebug.range() {
            Some(range) => {
                with_valid_overlay!(self.debug_overlay, |overlay| {
                    overlay
                        .bind_mut()
                        .show_range(range.start, range.end, editor);
                });
            }
            // Only clear when vimdebug is fully inactive, not just range-less.
            None if !snap.vimdebug.is_active() => {
                self.clear_debug_overlay();
            }
            _ => {}
        }
    }

    /// Lightweight cursor-only refresh for scroll/draw signal handlers.
    /// Keeps the overlay in sync with the viewport between keystrokes.
    pub(crate) fn update_cursor_position(&mut self, editor: &Gd<CodeEdit>) {
        // Bind geometry before the overlay borrow so the borrow checker can
        // see self.shaped_cache and self.cursor as separate field borrows.
        let geom = compute_cursor_geometry(
            &mut self.shaped_cache,
            editor,
            self.cache.cached_visual_head,
        );
        if let Some(cursor) = valid_mut(&mut self.cursor) {
            if let Some(geom) = geom {
                cursor.bind_mut().set_target(&geom);
                cursor.set_visible(self.cursor_enabled);
            } else {
                cursor.set_visible(false);
            }
        }
    }

    /// Push user settings into all relevant overlays. Called on attach
    /// and whenever settings are reloaded at runtime.
    pub(crate) fn apply_settings(
        &mut self,
        snapshot: &crate::settings::SettingsSnapshot,
        current_mode: Mode,
        editor: &mut Gd<CodeEdit>,
    ) {
        with_valid_overlay!(self.cursor, |cursor| {
            let mut vim_cursor = cursor.bind_mut();
            vim_cursor.set_color_map(CursorColorMap {
                normal: snapshot.cursor.normal,
                insert: snapshot.cursor.insert,
                visual: snapshot.cursor.visual,
                replace: snapshot.cursor.replace,
                operator: snapshot.cursor.operator,
                command: snapshot.cursor.command,
            });
            // Force repaint now so color is correct before the next keystroke.
            vim_cursor.set_style(CursorStyle::for_mode(current_mode), current_mode);

            // Blink speed: derive from Godot's native caret_blink settings.
            let blink_speed = if editor.is_caret_blink_enabled() {
                let interval = editor.get_caret_blink_interval() as f64;
                if interval > 0.0 {
                    std::f64::consts::PI / interval
                } else {
                    0.0
                }
            } else {
                0.0
            };
            vim_cursor.set_animation(snapshot.cursor.lerp_speed, blink_speed);
            vim_cursor.set_dimensions(2.0, snapshot.cursor.underline_height as f32);
        });

        // ── Cursor enable/disable toggle ────────────────────────────────
        // Swaps between the custom VimCursor overlay and Godot's native caret.
        // The native caret was made transparent on attach; toggling requires
        // restoring/re-hiding the caret_color override.
        if snapshot.cursor.enabled != self.cursor_enabled {
            if !snapshot.cursor.enabled {
                with_valid_overlay!(self.cursor, |cursor| {
                    cursor.set_visible(false);
                });
                self.native_caret.set_vim_cursor(editor, false);
                editor.set_caret_type(mode_to_native_caret(current_mode));
            } else {
                self.native_caret.set_vim_cursor(editor, true);
                with_valid_overlay!(self.cursor, |cursor| {
                    cursor.set_visible(true);
                });
            }
            self.cursor_enabled = snapshot.cursor.enabled;
        }

        with_valid_overlay!(self.status_bar, |bar| {
            bar.bind_mut().apply_colors(&snapshot.status_bar);
        });
    }

    /// Draw the gutter for the attached editor's `number` and
    /// `relativenumber`. A no-op when they have not changed.
    pub(crate) fn set_line_numbers(&mut self, view: crate::types::LineNumberView) {
        with_valid_overlay!(self.line_numbers, |ln| {
            ln.bind_mut().set_mode(view.mode, view.explicit);
        });
    }

    /// Put back the caret type and hidden or shown line numbers after Godot
    /// re-applied its settings to every tab, which resets both
    /// (`CodeTextEditor::update_editor_settings`).
    pub(crate) fn reassert_after_godot_settings(
        &mut self,
        editor: &mut Gd<CodeEdit>,
        mode: Mode,
        cursor_count: usize,
    ) {
        if !self.cursor_enabled || cursor_count > 1 {
            editor.set_caret_type(mode_to_native_caret(mode));
        }
        with_valid_overlay!(self.line_numbers, |ln| {
            ln.bind_mut().reread_settings();
        });
    }

    pub(crate) fn update_substitute_preview(
        &mut self,
        positions: &[crate::types::MatchRange],
        editor: &Gd<CodeEdit>,
    ) {
        with_valid_overlay!(self.inccommand, |overlay| {
            overlay.bind_mut().update_matches(positions, editor);
        });
    }

    pub(crate) fn clear_substitute_preview(&mut self) {
        with_valid_overlay!(self.inccommand, |overlay| {
            overlay.bind_mut().clear_highlights();
        });
    }

    /// Recompute inccommand pixel rects from stored logical positions.
    ///
    /// Called from scroll/resize/draw signal handlers to keep highlights
    /// aligned with the viewport between keystrokes. No-op when no preview
    /// is active.
    pub(crate) fn recompute_inccommand_rects(&mut self, editor: &Gd<CodeEdit>) {
        with_valid_overlay!(self.inccommand, |overlay| {
            overlay.bind_mut().recompute_rects(editor);
        });
    }

    pub(crate) fn clear_debug_overlay(&mut self) {
        with_valid_overlay!(self.debug_overlay, |overlay| {
            overlay.bind_mut().clear_highlights();
        });
    }

    pub(crate) fn clear_block_visual(&mut self) {
        with_valid_overlay!(self.block_visual, |overlay| {
            overlay.bind_mut().clear_highlights();
        });
    }

    /// Recompute block visual overlay pixel rects from stored logical positions.
    ///
    /// Called from scroll/resize/draw signal handlers to keep the block
    /// selection highlight aligned with the viewport between keystrokes.
    pub(crate) fn recompute_block_visual_rects(&mut self, editor: &Gd<CodeEdit>) {
        with_valid_overlay!(self.block_visual, |overlay| {
            overlay.bind_mut().recompute_rects(editor);
        });
    }
}

impl Drop for UiCoordinator {
    fn drop(&mut self) {
        // Diagnostic only -- we can't queue_free() here because the parent
        // node may already be freed, making these Gd references dangling.
        if self.status_bar.is_some()
            || self.cursor.is_some()
            || self.line_numbers.is_some()
            || self.inccommand.is_some()
            || self.debug_overlay.is_some()
            || self.virtual_text.is_some()
            || self.highlight_yank.is_some()
            || self.block_visual.is_some()
        {
            log::warn!(
                "UiCoordinator dropped with overlays still attached — detach() was not called"
            );
        }
    }
}

/// Take a node out of `slot`, detach from parent, and `queue_free()`.
/// Callers needing pre-teardown cleanup (e.g. stopping tweens) must do so
/// via `slot.as_mut()` before calling this.
fn remove_and_free<T: GodotClass + Inherits<Node>>(slot: &mut Option<Gd<T>>) {
    if let Some(node) = slot.take() {
        let mut gd_node = node.upcast::<Node>();
        if !gd_node.is_instance_valid() {
            return; // child auto-freed with the editor; just drop the dangling Gd
        }
        if let Some(mut parent) = gd_node.get_parent() {
            parent.remove_child(&gd_node);
        }
        gd_node.queue_free();
    }
}

/// Allocate an overlay Control, stretch to parent rect, make it mouse-
/// transparent, set z-index, and add as child of the editor.
fn create_overlay<T: NewAlloc + Inherits<Control> + Inherits<Node>>(
    editor: &mut Gd<CodeEdit>,
    z_index: i32,
) -> Gd<T> {
    let overlay = T::new_alloc();
    // gdext's Deref dispatch only works on concrete types, so upcast to
    // Control to access inherited configuration methods.
    let mut control = overlay.clone().upcast::<Control>();
    control.set_anchors_preset(LayoutPreset::FULL_RECT);
    control.set_mouse_filter(MouseFilter::IGNORE);
    control.set_z_index(z_index);
    editor.add_child(&overlay.clone().upcast::<Node>());
    overlay
}

/// 0 line, 1 block; applied per tab (code_editor.cpp@4.5:1112).
const CARET_TYPE_SETTING: &str = "text_editor/appearance/caret/type";

/// Godot's live `text_editor/appearance/caret/type` for a CodeEdit that
/// CodeTextEditor manages, which applies that setting to it; `None` for any
/// other CodeEdit, which keeps the type it had at attach.
fn godot_caret_type(editor: &Gd<CodeEdit>) -> Option<CaretType> {
    if !super::line_numbers::is_managed_by_code_text_editor(editor) {
        return None;
    }
    let settings = godot::classes::EditorInterface::singleton().get_editor_settings()?;
    // Godot reads it with `operator int()`, and a value set from a script
    // may be stored as a float.
    let value = settings.get_setting(CARET_TYPE_SETTING);
    let value = value
        .try_to::<i64>()
        .ok()
        .or_else(|| value.try_to::<f64>().ok().map(|f| f as i64))?;
    match value {
        0 => Some(CaretType::LINE),
        1 => Some(CaretType::BLOCK),
        _ => None,
    }
}

/// Fallback when VimCursor is disabled: Insert -> line, everything else -> block.
fn mode_to_native_caret(mode: Mode) -> CaretType {
    match mode {
        Mode::Insert => CaretType::LINE,
        _ => CaretType::BLOCK,
    }
}
