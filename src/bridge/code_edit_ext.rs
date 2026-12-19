//! Safe accessors and fold-aware cursor movement for CodeEdit.
//!
//! **Safe accessors** — Godot's `get_indent_size()`, `get_tab_size()`,
//! `get_line_height()`, `get_visible_line_count()`, and `get_line_count()`
//! all return `i32` and can theoretically be zero or negative. Every call
//! site previously needed `.max(1)` and `codec::i32_to_usize()` to prevent
//! division-by-zero or underflow. These helpers centralize the clamping.
//!
//! **Fold-aware movement** — Vim's `j`/`k` motions treat a folded region as
//! a single line. Godot's `get_next_visible_line_offset_from` provides the
//! skip distance, but its semantics are non-obvious (see impl comments), so
//! `move_up_visible`/`move_down_visible` wrap it into a clear interface.

use godot::classes::code_edit::CodeCompletionKind;
use godot::classes::CodeEdit;
use godot::prelude::*;

use super::codec;

/// Safe accessors and fold-aware vertical movement on `Gd<CodeEdit>`.
///
/// ## Safe accessors
///
/// Five `safe_*` methods replace scattered `.max(1)` + `codec::i32_to_usize()`
/// chains throughout the codebase. Each clamps to at least 1 before converting,
/// preventing division-by-zero, zero-pixel heights, and usize underflow.
///
/// ## Fold-aware movement
///
/// Vim distinguishes two fold behaviors:
/// - **Line motions** (`j`, `k`): skip folded lines (fold = one visible line).
/// - **Jump motions** (`G`, `gg`, search, marks): unfold to reveal the target.
///
/// `bridge::fold_rules` handles the first case. For the
/// second the caret stays on the hidden target until the key ends, when
/// vim-core opens the fold (`Effect::UnfoldLine`).
/// The editor's whole text: every production read of it goes through here,
/// so `:perf` counts them all (`perf::Counts::text_reads`).
pub(crate) fn read_text<T: Inherits<godot::classes::TextEdit>>(edit: &Gd<T>) -> GString {
    crate::controller::perf::count(|c| c.text_reads += 1);
    edit.upcast_ref::<godot::classes::TextEdit>().get_text()
}

pub(crate) trait CodeEditExt {
    /// Indent size in characters, clamped to at least 1.
    fn safe_indent_size(&self) -> usize;
    /// Tab stop width in characters, clamped to at least 1.
    fn safe_tab_size(&self) -> usize;
    /// Line height in pixels, clamped to at least 1.
    fn safe_line_height(&self) -> i32;
    /// Number of visible lines in the viewport, clamped to at least 1.
    fn safe_visible_line_count(&self) -> usize;

    fn move_up_visible(&self, current_line: i32) -> i32;

    /// Godot returns -1 for the selected index when no popup is visible.
    fn completion_popup_open(&self) -> bool;
    /// The selected completion option is a node or file path.
    fn completion_popup_holds_paths(&self) -> bool;
}

impl CodeEditExt for Gd<CodeEdit> {
    fn safe_indent_size(&self) -> usize {
        codec::i32_to_usize(self.get_indent_size().max(1))
    }

    fn safe_tab_size(&self) -> usize {
        codec::i32_to_usize(self.get_tab_size().max(1))
    }

    fn safe_line_height(&self) -> i32 {
        self.get_line_height().max(1)
    }

    fn safe_visible_line_count(&self) -> usize {
        codec::i32_to_usize(self.get_visible_line_count().max(1))
    }

    fn move_up_visible(&self, current_line: i32) -> i32 {
        if current_line <= 0 {
            return 0;
        }
        // Godot's offset_from returns how many *document* lines to skip to
        // reach 1 visible line. Probing from (current-1) with direction -1
        // gives the distance to the previous visible line above.
        let offset = self.get_next_visible_line_offset_from(current_line - 1, -1);
        (current_line - offset).max(0)
    }

    fn completion_popup_open(&self) -> bool {
        self.get_code_completion_selected_index() >= 0
    }

    fn completion_popup_holds_paths(&self) -> bool {
        let index = self.get_code_completion_selected_index();
        if index < 0 {
            return false;
        }
        let kind = self
            .get_code_completion_option(index)
            .get("kind")
            .and_then(|k| k.try_to::<i64>().ok());
        [CodeCompletionKind::NODE_PATH, CodeCompletionKind::FILE_PATH]
            .iter()
            .any(|path| kind == Some(i64::from(path.ord())))
    }
}

#[cfg(test)]
mod tests {
    /// Files that may name `get_text` other than in [`super::read_text`],
    /// with the count and why.
    const GET_TEXT_SITES: &[(&str, usize)] = &[
        // `TreeItem::get_text(column)`, a row of the debugger's tree.
        ("actions/providers/debugger.rs", 1),
        // The wrapper itself.
        ("bridge/code_edit_ext.rs", 1),
        // `TextEditorPort::get_text` and its CodeEdit impl, which reads
        // through the wrapper.
        ("bridge/port.rs", 1),
        ("bridge/port_impl.rs", 1),
        // The wording of the `:perf` report and of `:perf gate`.
        ("controller/perf.rs", 2),
        // Calls of `TextEditorPort::get_text` or `EditorHost::get_text`.
        ("effects/dispatch.rs", 1),
        ("host/file.rs", 3),
        // `EditorHost::get_text` and its CodeEdit impl, which reads through
        // the wrapper.
        ("host/editor_host.rs", 2),
        // Three `LineEdit` fields and two `TreeItem` cells.
        ("ui/mapping_dialog.rs", 5),
    ];

    /// The `get_text` identifiers on lines that are not comments: a call by
    /// method, by path, by name in a string (`call("get_text")`) or under
    /// another name (`use .. get_text as ..`) all name it.
    fn get_text_names(src: &str) -> usize {
        src.lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .map(|l| {
                l.match_indices("get_text")
                    .filter(|(i, _)| {
                        let before = l[..*i].chars().next_back();
                        let after = l[i + "get_text".len()..].chars().next();
                        let ident =
                            |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                        !ident(before) && !ident(after)
                    })
                    .count()
            })
            .sum()
    }

    /// Every whole-text read is counted: a new read outside the wrapper
    /// would read past `:perf`'s gate.
    #[test]
    fn every_text_read_goes_through_read_text() {
        let mut found = Vec::new();
        for (name, src) in crate::testing::source_scan::crate_production_sources() {
            let count = get_text_names(&src);
            let allowed = GET_TEXT_SITES
                .iter()
                .find(|(n, _)| *n == name)
                .map_or(0, |(_, c)| *c);
            if count != allowed {
                found.push(format!("{name}: {count}, not {allowed}"));
            }
        }
        assert!(
            found.is_empty(),
            "read a CodeEdit's text with code_edit_ext::read_text: {found:?}"
        );
    }

    #[test]
    fn every_way_of_naming_get_text_counts() {
        assert_eq!(get_text_names("TextEdit::get_text(&**editor)"), 1);
        assert_eq!(get_text_names("editor.call(\"get_text\", &[])"), 1);
        assert_eq!(get_text_names("e.get_text()"), 1);
        assert_eq!(get_text_names("// e.get_text()"), 0);
        assert_eq!(
            get_text_names("e.get_text_for_line(0) + widget_get_text"),
            0
        );
    }
}
