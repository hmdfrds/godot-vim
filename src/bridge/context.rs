//! Godot CodeEdit fold, indent and Home provider adapters for vim-core's
//! `FoldProvider`, `IndentProvider` and `HomeProvider` traits.
//!
//! The owned variants are stored as fields inside `GodotHost` and used via
//! `VimHost::providers()`.

use godot::classes::CodeEdit;
use godot::prelude::*;
use vim_core::document::{FoldProvider, HomeProvider, IndentProvider, IndentResult, RuleText};
use vim_core::primitives::{Direction, LineNumber};
use vim_core::VimString;

use super::code_edit_ext::CodeEditExt;
use super::codec;
use super::fold_rules;
use super::godot_rules::{self, IndentRules, NewLine, NewLineIndent};

/// Owned fold provider for use as a field in [`GodotHost`].
///
/// `Gd::clone()` is a cheap refcount bump, so owning the handle has
/// negligible cost. The owned variant satisfies `VimHost::providers()`
/// which returns references tied to `&self`.
pub(crate) struct OwnedGodotFoldProvider {
    editor: Gd<CodeEdit>,
}

// SAFETY: same rationale as OwnedGodotIndentProvider — single-threaded Godot main thread.
unsafe impl Send for OwnedGodotFoldProvider {}

impl OwnedGodotFoldProvider {
    #[must_use]
    pub(crate) fn new(editor: Gd<CodeEdit>) -> Self {
        Self { editor }
    }
}

impl OwnedGodotFoldProvider {
    fn last_line(&self) -> i32 {
        self.editor.get_line_count() - 1
    }

    fn offset_from(&self, line: i32, amount: i32) -> i32 {
        self.editor.get_next_visible_line_offset_from(line, amount)
    }
}

impl FoldProvider for OwnedGodotFoldProvider {
    fn next_visible_line(&self, line: LineNumber, direction: Direction) -> LineNumber {
        let line_i32 = codec::usize_to_i32(usize::from(line));
        let offset = |l, a| self.offset_from(l, a);
        let result = match direction {
            Direction::Backward => fold_rules::next_visible_up(line_i32, self.last_line(), offset),
            _ => fold_rules::next_visible_down(line_i32, self.last_line(), offset),
        };
        LineNumber::from(codec::i32_to_usize(result))
    }

    fn is_folded(&self, line: LineNumber) -> bool {
        let line_i32 = codec::usize_to_i32(usize::from(line));
        fold_rules::is_hidden(line_i32, self.last_line(), |l, a| self.offset_from(l, a))
    }

    /// The default derives the end from the next visible line, which a
    /// fold ending on the last line does not have.
    fn enclosing_fold(&self, line: LineNumber) -> Option<(LineNumber, LineNumber)> {
        let line_i32 = codec::usize_to_i32(usize::from(line));
        let (start, end) =
            fold_rules::enclosing(line_i32, self.last_line(), |l, a| self.offset_from(l, a))?;
        Some((
            LineNumber::from(codec::i32_to_usize(start)),
            LineNumber::from(codec::i32_to_usize(end)),
        ))
    }

    fn screen_rows(&self, line: LineNumber) -> usize {
        let line_i32 = codec::usize_to_i32(usize::from(line));
        if line_i32 >= self.editor.get_line_count() {
            return 1;
        }
        1 + codec::i32_to_usize(self.editor.get_line_wrap_count(line_i32))
    }
}

/// Godot's own rules for Enter, `o`, `O` and Home typed by the engine, read
/// from the CodeEdit's settings and its comment state
/// ([`super::godot_rules`]).
pub(crate) struct OwnedGodotIndentProvider {
    editor: Gd<CodeEdit>,
    /// Godot's pairs, open to close, for the closer Enter moves below.
    close_keys: Vec<(String, String)>,
}

// SAFETY: OwnedGodotIndentProvider is only constructed and used on the main thread
// (Godot's scene tree callback path). The `Send` bound on `IndentProvider`
// exists for hosts that may transfer providers across threads; Godot's
// single-threaded model ensures no actual cross-thread transfer occurs.
unsafe impl Send for OwnedGodotIndentProvider {}

/// One line of a [`RuleText`] and where the rule applies in it.
struct RuleLine<'a> {
    text: &'a str,
    /// 0-based line number.
    number: usize,
    /// Byte offset of the line start in the rule text.
    start: usize,
    /// Char column of the cursor.
    col: usize,
    /// Godot's line equals `text`, so its comment state may be read.
    host_equal: bool,
}

impl<'a> RuleLine<'a> {
    fn of(at: &RuleText<'a>, editor: &Gd<CodeEdit>) -> Self {
        let cursor = at.cursor.min(at.text.len());
        let start = at.text[..cursor].rfind('\n').map_or(0, |i| i + 1);
        let end = at.text[cursor..]
            .find('\n')
            .map_or(at.text.len(), |i| cursor + i);
        let text = &at.text[start..end];
        let number = at.text[..start].matches('\n').count();
        let line = codec::usize_to_i32(number);
        let host_equal = end <= at.host_equal_before
            && line < editor.get_line_count()
            && editor.get_line(line) == text;
        Self {
            text,
            number,
            start,
            col: at.text[start..cursor].chars().count(),
            host_equal,
        }
    }
}

impl OwnedGodotIndentProvider {
    #[must_use]
    pub(crate) fn new(editor: Gd<CodeEdit>) -> Self {
        Self {
            editor,
            close_keys: Vec::new(),
        }
    }

    /// Godot's pairs, as `sync_auto_pairs` reads them.
    pub(crate) fn set_close_keys(&mut self, close_keys: Vec<(String, String)>) {
        self.close_keys = close_keys;
    }

    fn rules(&self) -> IndentRules {
        let indent_size = self.editor.safe_indent_size();
        IndentRules {
            unit: if self.editor.is_indent_using_spaces() {
                " ".repeat(indent_size)
            } else {
                "\t".to_owned()
            },
            indent_size,
            auto_indent: self.editor.is_auto_indent_enabled(),
            prefixes: self
                .editor
                .get_auto_indent_prefixes()
                .iter_shared()
                .filter_map(|p| p.to_string().chars().next())
                .collect(),
        }
    }

    fn new_line(&self, line: &RuleLine<'_>, at: NewLine) -> NewLineIndent {
        let number = codec::usize_to_i32(line.number);
        // A line Godot does not hold yet has no comment state to read.
        let in_comment = |col: Option<usize>| {
            line.host_equal
                && match col {
                    None => self.editor.is_in_comment(number) != -1,
                    Some(col) => {
                        self.editor
                            .is_in_comment_ex(number)
                            .column(codec::usize_to_i32(col))
                            .done()
                            != -1
                    }
                }
        };
        let close_key = |open: char| {
            let mut buf = [0u8; 4];
            let open: &str = open.encode_utf8(&mut buf);
            self.close_keys
                .iter()
                .find(|(o, _)| o == open)
                .map(|(_, close)| close.clone())
        };
        godot_rules::new_line(
            line.text,
            line.col,
            at,
            &self.rules(),
            &in_comment,
            &close_key,
        )
    }
}

fn simple(indent: NewLineIndent) -> IndentResult {
    IndentResult::Simple {
        indent: VimString::from(indent.indent.as_str()),
        append: None,
    }
}

impl IndentProvider for OwnedGodotIndentProvider {
    /// `o`: Godot's blank line below (`_new_line(false, false)`).
    fn indent_for_new_line(&self, line: LineNumber) -> IndentResult {
        let number = codec::usize_to_i32(usize::from(line));
        if number >= self.editor.get_line_count() {
            return simple(NewLineIndent {
                indent: String::new(),
                closing: None,
            });
        }
        let text = self.editor.get_line(number).to_string();
        let line = RuleLine {
            text: &text,
            number: usize::from(line),
            start: 0,
            col: 0,
            host_equal: true,
        };
        simple(self.new_line(&line, NewLine::Below))
    }

    /// Enter: `_new_line(true, false)`, a pair split over three lines.
    fn split_line(&self, at: RuleText<'_>) -> Option<IndentResult> {
        let line = RuleLine::of(&at, &self.editor);
        let result = self.new_line(&line, NewLine::Split);
        Some(match result.closing {
            Some(closing) => IndentResult::IndentOutdent {
                indent: VimString::from(result.indent.as_str()),
                append: None,
                closing_indent: VimString::from(closing.as_str()),
            },
            None => simple(result),
        })
    }

    /// `O`: `_new_line(false, true)`.
    fn indent_for_line_above(&self, at: RuleText<'_>) -> Option<IndentResult> {
        let line = RuleLine::of(&at, &self.editor);
        Some(simple(self.new_line(&line, NewLine::Above)))
    }
}

/// Godot's smart Home ([`godot_rules::smart_home`]) for Home typed by the
/// engine in Insert mode.
pub(crate) struct OwnedGodotHomeProvider {
    editor: Gd<CodeEdit>,
}

// SAFETY: as OwnedGodotIndentProvider: used on Godot's main thread only.
unsafe impl Send for OwnedGodotHomeProvider {}

impl OwnedGodotHomeProvider {
    #[must_use]
    pub(crate) fn new(editor: Gd<CodeEdit>) -> Self {
        Self { editor }
    }
}

impl HomeProvider for OwnedGodotHomeProvider {
    fn home(&self, at: RuleText<'_>) -> Option<usize> {
        let line = RuleLine::of(&at, &self.editor);
        let number = codec::usize_to_i32(line.number);
        let rows: Vec<usize> = if line.host_equal && self.editor.is_line_wrapped(number) {
            self.editor
                .get_line_wrapped_text(number)
                .as_slice()
                .iter()
                .map(|row| row.to_string().chars().count())
                .collect()
        } else {
            vec![line.text.chars().count()]
        };
        let col = godot_rules::smart_home(line.text, line.col, &rows);
        let bytes: usize = line.text.chars().take(col).map(char::len_utf8).sum();
        Some(line.start + bytes)
    }
}

#[cfg(test)]
const HANDLED_DIRECTIONS: &[vim_core::primitives::Direction] = &[
    vim_core::primitives::Direction::Forward,
    vim_core::primitives::Direction::Backward,
];

#[cfg(test)]
mod direction_coverage_tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn direction_dispatch_covers_all_variants() {
        let handled: HashSet<_> = HANDLED_DIRECTIONS.iter().copied().collect();
        let all: HashSet<_> = Direction::ALL.iter().copied().collect();
        let missing: Vec<_> = all.difference(&handled).collect();
        assert!(
            missing.is_empty(),
            "Unhandled Direction variants: {:?}",
            missing
        );
    }

    #[test]
    fn handled_directions_has_no_duplicates() {
        let mut seen = HashSet::new();
        for kind in HANDLED_DIRECTIONS {
            assert!(
                seen.insert(kind),
                "Duplicate in HANDLED_DIRECTIONS: {:?}",
                kind
            );
        }
    }
}
