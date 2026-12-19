//! `TextEditorPort` — abstraction over Godot's CodeEdit for testability.
//!
//! Trait hierarchy:
//!
//! - **`TextEditorPort`** (39 methods): core text editing (required).
//! - **`FoldCapable`** (6 methods, default no-ops): code folding.
//! - **`IdeCapable`** (7 methods, default no-ops): autocomplete/hints.
//! - **`NavigationCapable`** (2 methods, default no-ops) — go-to-definition, hover docs.
//!
//! Production: `CodeEditPort` (in `port_impl.rs`) implements all four.
//! Tests: `MockTextEdit` implements `TextEditorPort` and `FoldCapable`; the
//! other extension traits mostly use their default no-op bodies.

use crate::types::CharLineCol;

/// Core text editor abstraction used by the effect dispatch layer.
///
/// Mirrors Godot's CodeEdit API with Rust-native types (`String`/`&str`
/// instead of `GString`). Only methods called through the trait abstraction
/// during effect dispatch are included — methods called directly on
/// `Gd<CodeEdit>` (e.g. `get_line_count`, `has_selection`) are intentionally
/// omitted to keep the mock surface small.
pub(crate) trait TextEditorPort {
    /// The mirror check after an edit batch.
    #[cfg(debug_assertions)]
    fn get_text(&self) -> String;
    fn get_line(&self, line: i32) -> String;

    /// Coordinate-addressed insert — no caret/selection involvement.
    fn insert_text(&mut self, text: &str, line: i32, col: i32);
    /// Coordinate-addressed removal — no caret/selection involvement.
    fn remove_text(&mut self, from_line: i32, from_col: i32, to_line: i32, to_col: i32);

    /// Caret-relative insert. Test-only; production uses `insert_text`.
    #[allow(dead_code)]
    fn insert_text_at_caret(&mut self, text: &str);
    #[allow(dead_code)]
    fn delete_selection(&mut self);

    fn set_caret_line(&mut self, line: i32);
    fn set_caret_column(&mut self, col: i32);
    fn get_caret_line(&self) -> i32;
    fn get_caret_column(&self) -> i32;

    /// Set caret line with `can_be_hidden=false`: a line inside a closed fold
    /// gives the first visible line below it (Godot does not unfold).
    fn set_caret_line_unfold(&mut self, line: i32);
    /// Set caret line with `can_be_hidden=true`: the caret stays on a line
    /// inside a closed fold, where vim-core keeps a target until the key
    /// ends and then opens the fold (`Effect::UnfoldLine`).
    fn set_caret_line_may_hide(&mut self, line: i32);
    /// Run `effects::cursor::follow_caret` again once the editor has laid
    /// out its lines. Godot grows the scrollbar's range only when it draws
    /// (`text_edit.cpp` `_update_scrollbars` from `NOTIFICATION_DRAW`), so
    /// after an unfold near the end the scroll is clamped until then; its
    /// own `CodeTextEditor::goto_line` defers the same way. The mock lays
    /// out at once and needs nothing.
    fn follow_caret_after_layout(&mut self, _scrolloff: i32) {}
    /// A line of the text inside a closed fold, which Godot draws no row
    /// for.
    fn is_line_hidden(&self, line: i32) -> bool {
        super::fold_rules::is_hidden(line, i32::MAX, |l, a| {
            self.get_next_visible_line_offset_from(l, a)
        })
    }
    fn adjust_viewport_to_caret(&mut self);

    /// `from` = selection origin (anchor), `to` = caret position (head).
    fn select(&mut self, from: CharLineCol, to: CharLineCol);
    fn deselect(&mut self);
    /// Like `select`, but targets a specific caret index (for multi-caret).
    fn select_for_caret(&mut self, from: CharLineCol, to: CharLineCol, caret_index: i32);

    /// Returns the new caret index, or -1 on failure.
    fn add_caret(&mut self, line: i32, col: i32) -> i32;
    fn remove_caret(&mut self, caret_idx: i32);
    fn remove_secondary_carets(&mut self);
    fn get_caret_count(&self) -> i32;

    /// Get caret line for a specific caret index (multi-cursor import).
    fn get_caret_line_for(&self, caret_idx: i32) -> i32;
    /// Get caret column for a specific caret index (multi-cursor import).
    fn get_caret_column_for(&self, caret_idx: i32) -> i32;

    /// Set caret line for a specific caret index (multi-cursor sync).
    fn set_caret_line_for(&mut self, line: i32, caret_idx: i32);
    /// Set caret column for a specific caret index (multi-cursor sync).
    fn set_caret_column_for(&mut self, col: i32, caret_idx: i32);

    /// Groups subsequent edits into a single undo step. Nesting is supported.
    fn begin_complex_operation(&mut self);
    fn end_complex_operation(&mut self);
    /// `start_action(ACTION_NONE)`: closes Godot's open edit action, so its
    /// next edit starts a new undo step. A no-op when none is open.
    fn close_godot_action(&mut self);

    fn begin_multicaret_edit(&mut self);
    fn end_multicaret_edit(&mut self);

    // Vertical scrolling counts screen rows: a closed fold is one row, a
    // wrapped line one per wrap. Lines and carets count document lines.
    fn get_v_scroll(&self) -> f64;
    fn get_first_visible_line(&self) -> i32;
    /// Whole rows that fit in the view.
    fn get_visible_line_count(&self) -> i32;
    /// The primary caret's wrap row within its line.
    fn get_caret_wrap_index(&self) -> i32;
    fn get_line_wrap_count(&self, line: i32) -> i32;
    /// The row of wrap row `wrap` of `line`; a folded line gives the row
    /// after its fold.
    fn get_scroll_pos_for_line(&self, line: i32, wrap: i32) -> f64;
    /// Walks `rows` rows from (`line`, `wrap`) inclusive, up for negative
    /// `rows`: the lines walked, inclusive, and the wrap row reached.
    fn get_next_visible_line_index_offset_from(
        &self,
        line: i32,
        wrap: i32,
        rows: i32,
    ) -> (i32, i32);
    /// Puts (`line`, `wrap`) on the top row and ends a smooth scroll.
    fn set_line_as_first_visible(&mut self, line: i32, wrap: i32);
    fn set_h_scroll(&mut self, value: i32);
    fn get_h_scroll(&self) -> i32;

    /// How many document lines to skip to reach `visible_amount` visible lines
    /// from `line`. For editors without folds, returns `visible_amount.abs()`.
    fn get_next_visible_line_offset_from(&self, line: i32, visible_amount: i32) -> i32;
}

// Extension traits: optional capabilities with default no-op bodies so that
// test mocks implement only what they model.

/// Code folding. Default no-ops for editors without fold support.
pub(crate) trait FoldCapable: TextEditorPort {
    fn fold_line(&mut self, _line: i32) {}
    fn unfold_line(&mut self, _line: i32) {}
    /// A visible line whose next line is hidden: the header of a closed fold.
    fn is_line_folded(&self, _line: i32) -> bool {
        false
    }
    fn toggle_foldable_line(&mut self, _line: i32) {}
    fn fold_all_lines(&mut self) {}
    fn unfold_all_lines(&mut self) {}
}

/// IDE autocomplete/hint integration. Default no-ops for test mocks.
pub(crate) trait IdeCapable: TextEditorPort {
    fn cancel_code_completion(&mut self) {}
    fn dismiss_code_hint(&mut self) {}
    fn completion_popup_open(&self) -> bool {
        false
    }
    /// The selected option is a node or file path.
    fn completion_popup_holds_paths(&self) -> bool {
        false
    }
    fn caret_in_string(&self) -> bool {
        false
    }
    fn is_completion_prefix(&self, _ch: char) -> bool {
        false
    }
    fn request_code_completion(&mut self, _force: bool) {}
    /// Open the popup after Code Complete Delay unless something intervenes.
    fn arm_code_completion(&mut self) {}
}

/// LSP navigation: go-to-definition and hover documentation.
///
/// The production implementation (`CodeEditPort`) emits Godot signals
/// (`symbol_lookup`, `symbol_hovered`) that `ScriptTextEditor` listens on
/// to trigger the actual language server actions.
pub(crate) trait NavigationCapable: TextEditorPort {
    fn emit_symbol_lookup(&mut self, _symbol: &str, _line: i32, _col: i32) {}

    /// Show documentation tooltip for the symbol at the given position.
    fn show_documentation_tooltip(&mut self, _symbol: &str, _line: i32, _col: i32) {}
}
