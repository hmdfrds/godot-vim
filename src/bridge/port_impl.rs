//! `TextEditorPort` implementation: `CodeEditPort` newtype over `Gd<CodeEdit>`.
//!
//! The newtype is necessary because implementing a trait directly on
//! `Gd<CodeEdit>` causes infinite recursion: trait method names shadow the
//! identically-named Godot-generated inherent methods, so `self.get_text()`
//! calls the trait method instead of the Godot FFI method. The newtype
//! breaks this ambiguity — `self.0.get_text()` always resolves to Godot.

use godot::classes::text_edit::EditAction;
use godot::classes::{CodeEdit, EditorInterface, InputEventShortcut};
use godot::prelude::*;

use super::code_edit_ext::CodeEditExt;
use super::port::{FoldCapable, IdeCapable, NavigationCapable, TextEditorPort};
use crate::bridge::godot_calls;

pub(crate) struct CodeEditPort<'a>(
    pub(crate) &'a mut Gd<CodeEdit>,
    pub(crate) &'a mut Vec<super::godot_host::PendingUiAction>,
);

// All TextEditorPort methods are 1:1 delegations to `self.0` (the Godot FFI).
// No comments on individual methods — see `port.rs` for the trait-level docs.

impl TextEditorPort for CodeEditPort<'_> {
    #[cfg(debug_assertions)]
    fn get_text(&self) -> String {
        crate::bridge::code_edit_ext::read_text(self.0).to_string()
    }

    fn get_line(&self, line: i32) -> String {
        self.0.get_line(line).to_string()
    }

    fn insert_text(&mut self, text: &str, line: i32, col: i32) {
        self.0.insert_text(&GString::from(text), line, col);
    }

    fn remove_text(&mut self, from_line: i32, from_col: i32, to_line: i32, to_col: i32) {
        self.0.remove_text(from_line, from_col, to_line, to_col);
    }

    fn insert_text_at_caret(&mut self, text: &str) {
        self.0.insert_text_at_caret(&GString::from(text));
    }

    fn delete_selection(&mut self) {
        self.0.delete_selection();
    }

    fn set_caret_line(&mut self, line: i32) {
        self.0.set_caret_line(line);
    }

    fn set_caret_column(&mut self, col: i32) {
        self.0.set_caret_column(col);
    }

    fn get_caret_line(&self) -> i32 {
        self.0.get_caret_line()
    }

    fn get_caret_column(&self) -> i32 {
        self.0.get_caret_column()
    }

    fn set_caret_line_unfold(&mut self, line: i32) {
        self.0
            .set_caret_line_ex(line)
            .can_be_hidden(false)
            .adjust_viewport(true)
            .done();
    }

    fn follow_caret_after_layout(&mut self, scrolloff: i32) {
        // Queued after the unfold's redraw, so it runs once the range grew.
        self.0.run_deferred_gd(move |mut editor| {
            if !editor.is_instance_valid() {
                return;
            }
            let mut actions = Vec::new();
            let mut port = CodeEditPort(&mut editor, &mut actions);
            crate::effects::cursor::follow_caret(&mut port, scrolloff);
        });
    }

    fn set_caret_line_may_hide(&mut self, line: i32) {
        self.0
            .set_caret_line_ex(line)
            .can_be_hidden(true)
            .adjust_viewport(false)
            .done();
    }

    fn adjust_viewport_to_caret(&mut self) {
        self.0.adjust_viewport_to_caret();
    }

    fn select(&mut self, from: crate::types::CharLineCol, to: crate::types::CharLineCol) {
        self.0.select(from.line, from.col, to.line, to.col);
    }

    fn deselect(&mut self) {
        self.0.deselect();
    }

    fn select_for_caret(
        &mut self,
        from: crate::types::CharLineCol,
        to: crate::types::CharLineCol,
        caret_index: i32,
    ) {
        self.0
            .select_ex(from.line, from.col, to.line, to.col)
            .caret_index(caret_index)
            .done();
    }

    fn add_caret(&mut self, line: i32, col: i32) -> i32 {
        self.0.add_caret(line, col)
    }

    fn remove_caret(&mut self, caret_idx: i32) {
        self.0.remove_caret(caret_idx);
    }

    fn remove_secondary_carets(&mut self) {
        self.0.remove_secondary_carets();
    }

    fn get_caret_count(&self) -> i32 {
        self.0.get_caret_count()
    }

    fn get_caret_line_for(&self, caret_idx: i32) -> i32 {
        self.0.get_caret_line_ex().caret_index(caret_idx).done()
    }

    fn get_caret_column_for(&self, caret_idx: i32) -> i32 {
        self.0.get_caret_column_ex().caret_index(caret_idx).done()
    }

    fn set_caret_line_for(&mut self, line: i32, caret_idx: i32) {
        self.0
            .set_caret_line_ex(line)
            .adjust_viewport(false)
            .caret_index(caret_idx)
            .done();
    }

    fn set_caret_column_for(&mut self, col: i32, caret_idx: i32) {
        self.0
            .set_caret_column_ex(col)
            .adjust_viewport(false)
            .caret_index(caret_idx)
            .done();
    }

    fn begin_complex_operation(&mut self) {
        self.0.begin_complex_operation();
    }

    fn end_complex_operation(&mut self) {
        self.0.end_complex_operation();
    }

    fn close_godot_action(&mut self) {
        self.0.start_action(EditAction::NONE);
    }

    fn begin_multicaret_edit(&mut self) {
        self.0.begin_multicaret_edit();
    }

    fn end_multicaret_edit(&mut self) {
        self.0.end_multicaret_edit();
    }

    fn get_v_scroll(&self) -> f64 {
        self.0.get_v_scroll()
    }

    fn get_first_visible_line(&self) -> i32 {
        self.0.get_first_visible_line()
    }

    fn get_visible_line_count(&self) -> i32 {
        self.0.get_visible_line_count()
    }

    fn get_caret_wrap_index(&self) -> i32 {
        self.0.get_caret_wrap_index()
    }

    fn get_line_wrap_count(&self, line: i32) -> i32 {
        self.0.get_line_wrap_count(line)
    }

    fn get_scroll_pos_for_line(&self, line: i32, wrap: i32) -> f64 {
        self.0
            .get_scroll_pos_for_line_ex(line)
            .wrap_index(wrap)
            .done()
    }

    fn get_next_visible_line_index_offset_from(
        &self,
        line: i32,
        wrap: i32,
        rows: i32,
    ) -> (i32, i32) {
        let walked = self
            .0
            .get_next_visible_line_index_offset_from(line, wrap, rows);
        (walked.x, walked.y)
    }

    fn set_line_as_first_visible(&mut self, line: i32, wrap: i32) {
        self.0
            .set_line_as_first_visible_ex(line)
            .wrap_index(wrap)
            .done();
    }

    fn set_h_scroll(&mut self, value: i32) {
        self.0.set_h_scroll(value);
    }

    fn get_h_scroll(&self) -> i32 {
        self.0.get_h_scroll()
    }

    fn get_next_visible_line_offset_from(&self, line: i32, visible_amount: i32) -> i32 {
        self.0
            .get_next_visible_line_offset_from(line, visible_amount)
    }
}

impl FoldCapable for CodeEditPort<'_> {
    fn fold_line(&mut self, line: i32) {
        self.0.fold_line(line);
    }

    fn unfold_line(&mut self, line: i32) {
        self.0.unfold_line(line);
    }

    fn is_line_folded(&self, line: i32) -> bool {
        self.0.is_line_folded(line)
    }

    fn toggle_foldable_line(&mut self, line: i32) {
        self.0.toggle_foldable_line(line);
    }

    fn fold_all_lines(&mut self) {
        self.0.fold_all_lines();
    }

    fn unfold_all_lines(&mut self) {
        self.0.unfold_all_lines();
    }
}

impl IdeCapable for CodeEditPort<'_> {
    fn cancel_code_completion(&mut self) {
        self.0.cancel_code_completion();
    }

    fn dismiss_code_hint(&mut self) {
        super::godot_calls::dismiss_code_hint(self.0);
    }

    fn completion_popup_open(&self) -> bool {
        self.0.completion_popup_open()
    }

    fn completion_popup_holds_paths(&self) -> bool {
        self.0.completion_popup_holds_paths()
    }

    fn caret_in_string(&self) -> bool {
        let line = self.0.get_caret_line();
        let column = self.0.get_caret_column();
        self.0.is_in_string_ex(line).column(column).done() != -1
    }

    /// The script editor's set is hardcoded by `CodeTextEditor`
    /// (editor/gui/code_editor.cpp), not configured per language.
    fn is_completion_prefix(&self, ch: char) -> bool {
        let mut buf = [0u8; 4];
        let ch = ch.encode_utf8(&mut buf);
        self.0
            .get_code_completion_prefixes()
            .iter_shared()
            .any(|p| p.to_string() == *ch)
    }

    fn request_code_completion(&mut self, force: bool) {
        crate::plugin::own_request(|| self.0.request_code_completion_ex().force(force).done());
    }

    fn arm_code_completion(&mut self) {
        let line = self.0.get_caret_line();
        self.1
            .push(super::godot_host::PendingUiAction::ArmCompletion { line });
    }
}

impl NavigationCapable for CodeEditPort<'_> {
    fn emit_symbol_lookup(&mut self, symbol: &str, line: i32, col: i32) {
        self.0.emit_signal(
            "symbol_lookup",
            &[symbol.to_variant(), line.to_variant(), col.to_variant()],
        );
    }

    fn show_documentation_tooltip(&mut self, symbol: &str, line: i32, col: i32) {
        // Tier 1 (Godot 4.7+): Synthesize an InputEventShortcut for
        // SHOW_TOOLTIP_AT_CARET. The shortcut "script_text_editor/show_tooltip"
        // is only registered in Godot 4.7+; its presence acts as implicit
        // version detection. When ScriptTextEditor receives this shortcut, it
        // calls _show_symbol_tooltip(p_shortcut=true), which:
        //   - Bypasses the is_anything_pressed() guard in make_tooltip
        //   - Positions the tooltip at the caret (not the mouse)
        //   - Works on Wayland/X11/macOS/Windows identically
        // Pattern proven by trigger_script_editor_close() in editor_host.rs.
        let editor_iface = EditorInterface::singleton();
        if let Some(mut settings) = editor_iface.get_editor_settings() {
            if let Some(shortcut) =
                godot_calls::get_shortcut(&mut settings, godot_calls::SHORTCUT_SHOW_TOOLTIP)
            {
                if let Some(mut viewport) = editor_iface
                    .get_base_control()
                    .and_then(|ctrl| ctrl.get_viewport())
                {
                    let mut event: Gd<InputEventShortcut> = InputEventShortcut::new_gd();
                    event.set_shortcut(&shortcut);
                    viewport.call_deferred("push_input", &[event.to_variant(), false.to_variant()]);
                    log::debug!("show_documentation_tooltip: shortcut synthesis for '{symbol}'");
                    return;
                }
            }
        }

        // Tier 2 (Godot ≤4.6): Deferred tooltip emission.
        // Compute the warp position but do NOT warp or emit a signal here.
        // Instead, push a PendingUiAction::ShowTooltip for the plugin layer
        // to pick up after dispatch completes.
        let rect_local = self.0.get_rect_at_line_column(line, col);

        let warp_pos = if rect_local.position.x == -1 && rect_local.position.y == -1 {
            log::trace!("show_documentation_tooltip: off-screen sentinel, no warp_pos");
            None
        } else {
            let pos_local =
                Vector2::new(rect_local.position.x as f32, rect_local.position.y as f32);
            let transform = self.0.get_global_transform();
            let pos_global = transform * pos_local;

            if !pos_global.x.is_nan() && !pos_global.y.is_nan() {
                let warp_x = super::codec::f32_to_i32_sat(pos_global.x);
                let warp_y =
                    super::codec::f32_to_i32_sat(pos_global.y + rect_local.size.y as f32 / 2.0);
                Some(Vector2i::new(warp_x, warp_y))
            } else {
                None
            }
        };

        self.1
            .push(super::godot_host::PendingUiAction::ShowTooltip {
                symbol: symbol.to_string(),
                line,
                col,
                warp_pos,
            });

        log::debug!(
            "show_documentation_tooltip: stored pending tooltip for '{symbol}' \
             (shortcut unavailable — plugin layer will emit)"
        );
    }
}
