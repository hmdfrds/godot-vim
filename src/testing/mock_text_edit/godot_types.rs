//! The mock's "Godot types" mode: the keys the script editor's CodeEdit types
//! itself, so a test sees what Godot would make of them. Enter, `o`, `O` and
//! Home go through the production ports ([`crate::bridge::godot_rules`]); a
//! printable (`CodeEdit::_handle_unicode_input_internal`), Backspace
//! (`_backspace_internal`), Tab and Shift+Tab (`do_indent`, `indent_lines`,
//! `unindent_lines`) and Delete (`TextEdit::_delete`) are modelled here, on
//! GDScript's delimiters (`CodeEdit::_update_delimiter_cache`,
//! `_is_in_delimiter`). `testing/corpus_tests.rs` checks all of it against
//! what vanilla Godot typed (`scripts/godot-suite/corpus/`), and
//! `scripts/check-godot-rules.sh` hashes the Godot functions it follows.
//!
//! Limits: one caret; overtype off; ASCII columns, as the rest of the mock;
//! the GDScript script editor only (no shader editor `/*` or `//`).

use super::{EditAction, MockTextEdit};
use crate::bridge::godot_rules::{self, is_whitespace, IndentRules, NewLine};
use crate::bridge::host_typing::{Stroke, TextKey, TypingPort};
use crate::bridge::port::TextEditorPort;
use crate::controller::bindings::LineOp;
use crate::types::CharLineCol;
use vim_core::keymap::KeyEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Region {
    String,
    Comment,
}

/// CodeEdit's `Delimiter`.
#[derive(Debug, Clone)]
struct Delimiter {
    region: Region,
    start: Vec<char>,
    end: Vec<char>,
    line_only: bool,
}

/// The CodeEdit settings Godot's typing reads.
#[derive(Debug, Clone)]
pub(crate) struct GodotTypes {
    pub(crate) auto_brace: bool,
    pub(crate) rules: IndentRules,
    /// Open and close keys, in Godot's lookup order.
    pairs: Vec<(Vec<char>, Vec<char>)>,
    delimiters: Vec<Delimiter>,
}

impl GodotTypes {
    /// The script editor on a GDScript file: CodeEdit's defaults, then
    /// `ScriptTextEditor::_set_theme_for_script` with
    /// `GDScriptLanguage`'s string, comment and doc comment delimiters.
    pub(crate) fn gdscript(spaces: bool, indent_size: usize) -> Self {
        let mut types = Self {
            auto_brace: true,
            rules: IndentRules {
                unit: if spaces {
                    " ".repeat(indent_size)
                } else {
                    "\t".to_owned()
                },
                indent_size,
                ..IndentRules::default()
            },
            pairs: Vec::new(),
            delimiters: Vec::new(),
        };
        for (open, close) in [("(", ")"), ("{", "}"), ("[", "]"), ("\"", "\""), ("'", "'")] {
            types.add_pair(open, close);
        }
        for (start, end) in [
            ("\"", "\""),
            ("'", "'"),
            ("\"\"\"", "\"\"\""),
            ("'''", "'''"),
        ] {
            types.add_delimiter(start, end, Region::String);
            if !types
                .pairs
                .iter()
                .any(|(o, _)| o.iter().copied().eq(start.chars()))
            {
                types.add_pair(start, end);
            }
        }
        types.add_delimiter("#", "", Region::Comment);
        types.add_delimiter("##", "", Region::Comment);
        types
    }

    fn spaces(&self) -> bool {
        self.rules.unit.starts_with(' ')
    }

    /// `CodeEdit::add_auto_brace_completion_pair`: after every longer key.
    fn add_pair(&mut self, open: &str, close: &str) {
        let len = open.chars().count();
        let at = self.pairs.iter().filter(|(o, _)| len < o.len()).count();
        self.pairs
            .insert(at, (open.chars().collect(), close.chars().collect()));
    }

    /// `CodeEdit::_add_delimiter`: before the first key no longer than it.
    fn add_delimiter(&mut self, start: &str, end: &str, region: Region) {
        let len = start.chars().count();
        let at = self
            .delimiters
            .iter()
            .take_while(|d| len < d.start.len())
            .count();
        self.delimiters.insert(
            at,
            Delimiter {
                region,
                start: start.chars().collect(),
                end: end.chars().collect(),
                line_only: end.is_empty(),
            },
        );
    }

    fn close_key(&self, open: &[char]) -> Option<&[char]> {
        self.pairs
            .iter()
            .find(|(o, _)| o == open)
            .map(|(_, c)| c.as_slice())
    }

    fn is_string_delimiter(&self, c: char) -> bool {
        self.delimiters
            .iter()
            .any(|d| d.region == Region::String && d.start == [c])
    }

    /// `CodeEdit::_update_delimiter_cache` over the whole text: per line,
    /// column + 1 to the delimiter that starts there or -1 where it ends.
    fn delimiter_cache(&self, lines: &[String]) -> Vec<Vec<(usize, i32)>> {
        let mut cache: Vec<Vec<(usize, i32)>> = Vec::with_capacity(lines.len());
        for line in lines {
            let s: Vec<char> = line.chars().collect();
            let len = s.len();
            let mut row: Vec<(usize, i32)> = Vec::new();
            let mut in_region = cache.last().and_then(|r| r.last()).map_or(-1, |e| e.1);
            if len == 0 {
                if in_region != -1 {
                    row.push((0, in_region));
                }
                cache.push(row);
                continue;
            }
            let mut j = 0;
            while j < len {
                let mut from = j;
                while from < len && s[from] == '\\' {
                    from += 2;
                }
                let mut same_line = false;
                if in_region == -1 {
                    for (d, delim) in self.delimiters.iter().enumerate() {
                        let start = &delim.start;
                        if from + start.len() > len || s[from..from + start.len()] != start[..] {
                            continue;
                        }
                        same_line = true;
                        in_region = d as i32;
                        set(&mut row, from + 1, in_region);
                        from += start.len();
                        if delim.end.is_empty() || delim.line_only || from + delim.end.len() > len {
                            j = len;
                            if delim.line_only {
                                set(&mut row, len + 1, -1);
                            }
                        }
                        break;
                    }
                    if j == len || in_region == -1 {
                        j += 1;
                        continue;
                    }
                }
                let end = &self.delimiters[in_region as usize].end;
                let mut region_end = None;
                while from < len {
                    if len - from < end.len() {
                        break;
                    }
                    if !is_symbol(s[from]) {
                        from += 1;
                        continue;
                    }
                    if s[from] == '\\' {
                        from += 2;
                        continue;
                    }
                    if s[from..from + end.len()] == end[..] {
                        region_end = Some(from);
                        break;
                    }
                    from += 1;
                }
                j = from + end.len() - 1;
                let end_region = if region_end.is_none() { in_region } else { -1 };
                if !same_line || region_end.is_some() {
                    set(&mut row, j + 1, end_region);
                }
                in_region = -1;
                j += 1;
            }
            cache.push(row);
        }
        cache
    }

    /// `CodeEdit::_is_in_delimiter`: the delimiter `col` is in, or with no
    /// column the one the whole line is in, blanks aside.
    fn in_region(&self, lines: &[String], line: usize, col: Option<usize>, kind: Region) -> bool {
        let cache = self.delimiter_cache(lines);
        let is = |r: i32| r != -1 && self.delimiters[r as usize].region == kind;
        let mut region = if line == 0 {
            -1
        } else {
            cache[line - 1].last().map_or(-1, |e| e.1)
        };
        let mut in_region = is(region);
        let text: Vec<char> = lines[line].chars().collect();
        let entries = &cache[line];
        for (n, &(key, value)) in entries.iter().enumerate() {
            if let Some(col) = col {
                if key > col {
                    break;
                }
                in_region = is(value);
                region = if in_region { value } else { -1 };
                continue;
            }
            if !in_region {
                if !is(value) {
                    break;
                }
                region = value;
                if text[..key.saturating_sub(1)]
                    .iter()
                    .any(|&c| !is_whitespace(c))
                {
                    return false;
                }
            }
            if self.delimiters[region as usize].line_only {
                return true;
            }
            let mut end_col = key;
            if value != -1 {
                match entries.get(n + 1) {
                    None => return true,
                    Some(&(next, _)) => end_col = next,
                }
            }
            return text.iter().skip(end_col).all(|&c| is_whitespace(c));
        }
        in_region
    }
}

/// An `RBMap<int, int>` insert: the key kept sorted, a value replaced.
fn set(row: &mut Vec<(usize, i32)>, key: usize, value: i32) {
    match row.binary_search_by_key(&key, |e| e.0) {
        Ok(i) => row[i].1 = value,
        Err(i) => row.insert(i, (key, value)),
    }
}

/// Godot's `is_symbol` (`core/string/char_utils.h`).
fn is_symbol(c: char) -> bool {
    c != '_' && matches!(c, '!'..='/' | ':'..='@' | '['..='`' | '{'..='~' | '\t' | ' ')
}

impl MockTextEdit {
    /// Godot types the keys this mock is given through [`TypingPort`] and
    /// [`Self::godot_new_line`], [`Self::godot_home`], [`Self::godot_delete`].
    pub(crate) fn with_godot_types(mut self, types: GodotTypes) -> Self {
        self.godot_types = Some(types);
        self
    }

    /// [`Self::with_godot_types`] on a mock in place.
    pub(crate) fn set_godot_types(&mut self, types: GodotTypes) {
        self.godot_types = Some(types);
    }

    fn types(&self) -> &GodotTypes {
        self.godot_types
            .as_ref()
            .expect("the mock types as Godot only with_godot_types")
    }

    fn chars_of(&self, line: i32) -> Vec<char> {
        self.lines[line as usize].chars().collect()
    }

    fn is_in_comment(&self, line: i32, col: Option<usize>) -> bool {
        self.types()
            .in_region(&self.lines, line as usize, col, Region::Comment)
    }

    fn is_in_string(&self, line: i32, col: usize) -> bool {
        self.types()
            .in_region(&self.lines, line as usize, Some(col), Region::String)
    }

    /// `_get_auto_brace_pair_open_at_pos`: the pair whose open key ends at `col`.
    fn pair_open_at(&self, line: i32, col: usize) -> Option<usize> {
        let s = self.chars_of(line);
        let col = col.min(s.len());
        self.types()
            .pairs
            .iter()
            .position(|(open, _)| col >= open.len() && s[col - open.len()..col] == open[..])
    }

    /// `_get_auto_brace_pair_close_at_pos`: the pair whose close key starts at `col`.
    fn pair_close_at(&self, line: i32, col: usize) -> Option<usize> {
        let s = self.chars_of(line);
        self.types().pairs.iter().position(|(_, close)| {
            col + close.len() <= s.len() && s[col..col + close.len()] == close[..]
        })
    }

    fn selected_text(&self) -> String {
        self.base_get_text(
            self.selection_from_line(0),
            self.selection_from_col(0),
            self.selection_to_line(0),
            self.selection_to_col(0),
        )
    }

    /// `TextEdit::_offset_carets_after` for caret 0.
    fn offset_caret(&mut self, old: (i32, i32), new: (i32, i32), at_begin: bool, at_end: bool) {
        let (height, size) = (new.0 - old.0, new.1 - old.1);
        if height == 0 && size == 0 {
            return;
        }
        let moves = |line: &mut i32, col: &mut i32, include: bool| {
            let after = *line > old.0 || (*line == old.0 && *col > old.1);
            if after || (include && *line == old.0 && *col == old.1) {
                *line += height;
                if *line == new.0 {
                    *col += size;
                }
            }
        };
        let caret = &mut self.carets[0];
        let selected = caret.selection.active;
        let caret_at_end = selected
            && (caret.line, caret.column)
                > (caret.selection.origin_line, caret.selection.origin_column);
        let (mut line, mut col) = (caret.line, caret.column);
        moves(
            &mut line,
            &mut col,
            if caret_at_end { at_end } else { at_begin },
        );
        caret.line = line;
        caret.column = col;
        if selected {
            let sel = &mut caret.selection;
            let (mut line, mut col) = (sel.origin_line, sel.origin_column);
            moves(
                &mut line,
                &mut col,
                if caret_at_end { at_begin } else { at_end },
            );
            sel.origin_line = line;
            sel.origin_column = col;
        }
    }

    /// `TextEdit::insert_text`.
    fn godot_insert_text(&mut self, text: &str, line: i32, col: i32, at_begin: bool, at_end: bool) {
        self.begin_complex_operation();
        let end = self.insert_text_record(line, col, text);
        self.offset_caret((line, col), end, at_begin, at_end);
        self.end_complex_operation();
    }

    /// `TextEdit::remove_text`: `collapse_carets`, then `_offset_carets_after`.
    fn godot_remove_text(&mut self, from: (i32, i32), to: (i32, i32)) {
        self.begin_complex_operation();
        self.remove_text_record(from.0, from.1, to.0, to.1);
        let inside = |p: (i32, i32)| p > from && p < to;
        let caret = &mut self.carets[0];
        let caret_in = inside((caret.line, caret.column));
        let origin_in = caret.selection.active
            && inside((caret.selection.origin_line, caret.selection.origin_column));
        if caret_in {
            (caret.line, caret.column) = from;
            if origin_in {
                caret.selection.active = false;
            }
        } else if origin_in {
            (caret.selection.origin_line, caret.selection.origin_column) = from;
        }
        self.offset_caret(to, from, true, true);
        self.end_complex_operation();
    }

    /// `TextEdit::end_action`.
    fn finish_typing(&mut self) {
        if self.current_action != EditAction::None {
            self.pending_action_end = true;
        }
    }

    /// `CodeEdit::_handle_unicode_input_internal`.
    pub(crate) fn godot_type_char(&mut self, c: char) {
        self.start_action(EditAction::Typing);
        let had_selection = self.has_selection();
        let selection_text = if had_selection {
            self.selected_text()
        } else {
            String::new()
        };
        if had_selection {
            TextEditorPort::delete_selection(self);
        }
        let typed = c.to_string();
        if !self.types().auto_brace {
            self.insert_text_at_caret(&typed);
            self.finish_typing();
            return;
        }
        let (cl, cc) = (self.carets[0].line, self.carets[0].column as usize);
        if had_selection {
            self.insert_text_at_caret(&typed);
            if let Some(close) = self.types().close_key(&[c]).map(<[char]>::to_vec) {
                let close: String = close.into_iter().collect();
                self.insert_text_at_caret(&(selection_text + &close));
                let col = self.carets[0].column - 1;
                TextEditorPort::set_caret_column(self, col);
            }
            self.finish_typing();
            return;
        }
        let s = self.chars_of(cl);
        let post = if cc < s.len() {
            self.pair_close_at(cl, cc)
        } else {
            None
        };
        let mut moved = 1;
        let quote_after_word = self.types().is_string_delimiter(c)
            && cc > 0
            && !is_symbol(s[cc - 1])
            && post.is_none();
        if quote_after_word || (cc < s.len() && !is_symbol(s[cc])) {
            self.insert_text_at_caret(&typed);
        } else if let Some(close) = post
            .map(|p| self.types().pairs[p].1.clone())
            .filter(|close| close[0] == c)
        {
            moved = close.len();
        } else if self.is_in_comment(cl, Some(cc))
            || (self.is_in_string(cl, cc) && self.types().is_string_delimiter(c))
        {
            self.insert_text_at_caret(&typed);
        } else {
            self.insert_text_at_caret(&typed);
            if let Some(pre) = self.pair_open_at(cl, cc + 1) {
                let close: String = self.types().pairs[pre].1.iter().collect();
                self.insert_text_at_caret(&close);
            }
        }
        TextEditorPort::set_caret_column(self, (cc + moved) as i32);
        self.finish_typing();
    }

    /// `CodeEdit::_backspace_internal`.
    pub(crate) fn godot_backspace(&mut self) {
        if self.has_selection() {
            TextEditorPort::delete_selection(self);
            return;
        }
        let (to_line, mut to_col) = (self.carets[0].line, self.carets[0].column);
        if to_line == 0 && to_col == 0 {
            return;
        }
        self.begin_complex_operation();
        let mut from_line = if to_col > 0 { to_line } else { to_line - 1 };
        let mut from_col = if to_col == 0 {
            self.lines[from_line as usize].len() as i32
        } else {
            to_col - 1
        };
        if self.types().auto_brace && to_col > 0 {
            if let Some(idx) = self.pair_open_at(to_line, to_col as usize) {
                let (open, close) = self.types().pairs[idx].clone();
                from_col = to_col - open.len() as i32;
                if self.pair_close_at(to_line, to_col as usize) == Some(idx) {
                    to_col += close.len() as i32;
                }
            }
        }
        if self.types().spaces() && to_col != 0 {
            let first = self.first_non_whitespace(to_line);
            if first >= to_col {
                from_col = to_col - self.spaces_left(to_col);
                from_line = to_line;
            }
        }
        self.godot_remove_text((from_line, from_col), (to_line, to_col));
        TextEditorPort::set_caret_line(self, from_line);
        TextEditorPort::set_caret_column(self, from_col);
        self.end_complex_operation();
    }

    /// `TextEdit::_delete`, one character.
    pub(crate) fn godot_delete(&mut self) {
        if self.has_selection() {
            TextEditorPort::delete_selection(self);
            return;
        }
        let (line, col) = (self.carets[0].line, self.carets[0].column);
        let len = self.lines[line as usize].len() as i32;
        if line == self.lines.len() as i32 - 1 && col == len {
            return;
        }
        let next = if col < len {
            (line, col + 1)
        } else {
            (line + 1, 0)
        };
        self.godot_remove_text((line, col), next);
    }

    /// `TextEdit::_do_backspace` with `p_word`. A word break is a change
    /// between blanks, word characters and the rest, where Godot asks the
    /// text server.
    fn godot_backspace_word(&mut self) {
        let (line, col) = (self.carets[0].line, self.carets[0].column);
        if self.has_selection() || col == 0 {
            self.godot_backspace();
            return;
        }
        let s = self.chars_of(line);
        let mut at = col as usize;
        while at > 0 && is_whitespace(s[at - 1]) {
            at -= 1;
        }
        let end = at;
        while at > 0 && !is_whitespace(s[at - 1]) && is_symbol(s[at - 1]) == is_symbol(s[end - 1]) {
            at -= 1;
        }
        self.godot_remove_text((line, at as i32), (line, col));
    }

    /// `TextEdit::_delete` with `p_word`, words as in
    /// [`Self::godot_backspace_word`].
    fn godot_delete_word(&mut self) {
        let (line, col) = (self.carets[0].line, self.carets[0].column);
        let s = self.chars_of(line);
        let from = col as usize;
        if self.has_selection() || from + 1 >= s.len() {
            self.godot_delete();
            return;
        }
        let mut at = from;
        while at < s.len() && is_whitespace(s[at]) {
            at += 1;
        }
        let start = at;
        while at < s.len() && !is_whitespace(s[at]) && is_symbol(s[at]) == is_symbol(s[start]) {
            at += 1;
        }
        self.godot_remove_text((line, col), (line, at as i32));
    }

    /// `CodeEdit::move_lines_up` and `move_lines_down` for caret 0: the
    /// carets go with their lines, a selection's end at column 0 too.
    fn godot_move_lines(&mut self, down: bool) {
        let lines = self.caret_lines();
        let (from, to) = (*lines.start(), *lines.end());
        if from == 0 && !down || to == self.lines.len() as i32 - 1 && down {
            return;
        }
        let ends_below = self.has_selection() && self.selection_to_line(0) == to + 1;
        if ends_below && down && to + 1 == self.lines.len() as i32 - 1 {
            return;
        }
        self.begin_complex_operation();
        let (first, last) = if down { (from, to + 1) } else { (from - 1, to) };
        let mut moved = self.lines[first as usize..=last as usize].to_vec();
        if down {
            moved.rotate_right(1);
        } else {
            moved.rotate_left(1);
        }
        let end = self.lines[last as usize].len() as i32;
        self.remove_text_record(first, 0, last, end);
        self.insert_text_record(first, 0, &moved.join("\n"));
        let by = if down { 1 } else { -1 };
        let caret = &mut self.carets[0];
        caret.line += by;
        caret.selection.origin_line += by;
        self.end_complex_operation();
    }

    /// `CodeEdit::delete_lines` with `TextEdit::remove_line_at`.
    fn godot_delete_lines(&mut self) {
        let lines = self.caret_lines();
        let (from, to) = (*lines.start(), *lines.end());
        let (caret_line, caret_col) = (self.carets[0].line, self.carets[0].column);
        self.begin_complex_operation();
        TextEditorPort::deselect(self);
        let last = self.lines.len() as i32 - 1;
        let len = |s: &Self, line: i32| s.lines[line as usize].len() as i32;
        let (at, col) = if last == 0 {
            let end = len(self, 0);
            self.remove_text_record(0, 0, 0, end);
            (0, 0)
        } else if to == last {
            let (up, end) = (to - 1, len(self, to));
            let up_end = len(self, up);
            self.remove_text_record(up, up_end, to, end);
            if from < to {
                self.remove_text_record(from, 0, to - 1, up_end);
            }
            (
                from.min(self.lines.len() as i32 - 1),
                if from < to { 0 } else { up_end },
            )
        } else {
            self.remove_text_record(from, 0, to + 1, 0);
            (from, if caret_line == to { caret_col } else { 0 })
        };
        TextEditorPort::set_caret_line(self, at);
        TextEditorPort::set_caret_column(self, col);
        self.end_complex_operation();
    }

    /// `CodeEdit::duplicate_selection`.
    fn godot_duplicate_selection(&mut self) {
        if !self.has_selection() {
            self.godot_duplicate_lines();
            return;
        }
        let text = self.selected_text();
        let (line, col) = (self.selection_from_line(0), self.selection_from_col(0));
        self.godot_insert_text(&text, line, col, true, false);
    }

    /// `CodeEdit::duplicate_lines`.
    fn godot_duplicate_lines(&mut self) {
        let (from, to) = (self.selection_from_line(0), self.selection_to_line(0));
        let mut text = self.lines[from as usize..=to as usize].join("\n");
        text.push('\n');
        self.godot_insert_text(&text, from, 0, true, false);
    }

    /// `CodeEdit::do_indent`.
    pub(crate) fn godot_do_indent(&mut self) {
        if self.has_selection() {
            self.godot_indent_lines();
            return;
        }
        if !self.types().spaces() {
            self.insert_text_at_caret("\t");
            return;
        }
        self.begin_complex_operation();
        let add = self.spaces_right(self.carets[0].column);
        if add > 0 {
            self.insert_text_at_caret(&" ".repeat(add as usize));
        }
        self.end_complex_operation();
    }

    /// `CodeEdit::indent_lines`.
    pub(crate) fn godot_indent_lines(&mut self) {
        self.begin_complex_operation();
        for line in self.caret_lines() {
            if self.lines[line as usize].is_empty() {
                continue;
            }
            let add = if self.types().spaces() {
                " ".repeat(self.spaces_right(self.first_non_whitespace(line)) as usize)
            } else {
                "\t".to_owned()
            };
            self.godot_insert_text(&add, line, 0, false, false);
        }
        self.end_complex_operation();
    }

    /// `CodeEdit::unindent_lines`.
    pub(crate) fn godot_unindent_lines(&mut self) {
        self.begin_complex_operation();
        for line in self.caret_lines() {
            let text = &self.lines[line as usize];
            if text.starts_with('\t') {
                self.godot_remove_text((line, 0), (line, 1));
            } else if text.starts_with(' ') {
                let n = self.spaces_left(self.first_non_whitespace(line));
                self.godot_remove_text((line, 0), (line, n));
            }
        }
        self.end_complex_operation();
    }

    /// `CodeEdit::_new_line` through the production port.
    pub(crate) fn godot_new_line(&mut self, at: NewLine) {
        self.begin_complex_operation();
        let (cl, cc) = (self.carets[0].line, self.carets[0].column as usize);
        let line = self.lines[cl as usize].clone();
        let in_comment = |col: Option<usize>| self.is_in_comment(cl, col);
        let close_key = |open: char| {
            self.types()
                .close_key(&[open])
                .map(|close| close.iter().collect::<String>())
        };
        let result =
            godot_rules::new_line(&line, cc, at, &self.types().rules, &in_comment, &close_key);
        match at {
            NewLine::Split => {
                let mut ins = format!("\n{}", result.indent);
                if let Some(closing) = &result.closing {
                    ins.push('\n');
                    ins.push_str(closing);
                }
                self.insert_text_at_caret(&ins);
                if result.closing.is_some() {
                    let up = self.carets[0].line - 1;
                    TextEditorPort::set_caret_line(self, up);
                    let len = self.lines[up as usize].len() as i32;
                    TextEditorPort::set_caret_column(self, len);
                }
            }
            NewLine::Below | NewLine::Above => {
                let above = at == NewLine::Above;
                let (ins, col) = if above {
                    (format!("{}\n", result.indent), 0)
                } else {
                    (format!("\n{}", result.indent), line.len() as i32)
                };
                self.godot_insert_text(&ins, cl, col, above, above);
                TextEditorPort::deselect(self);
                TextEditorPort::set_caret_line(self, if above { cl } else { cl + 1 });
                let len = self.lines[self.carets[0].line as usize].len() as i32;
                TextEditorPort::set_caret_column(self, len);
            }
        }
        self.end_complex_operation();
    }

    /// Smart Home through the production port, the caret line's wrapped
    /// rows as the mock wraps it.
    pub(crate) fn godot_home(&mut self) {
        let (line, col) = (self.carets[0].line, self.carets[0].column as usize);
        let text = self.lines[line as usize].clone();
        let width = self.wrap_width.max(0) as usize;
        let rows: Vec<usize> = if width == 0 || text.len() <= width {
            vec![text.len()]
        } else {
            text.as_bytes().chunks(width).map(<[u8]>::len).collect()
        };
        TextEditorPort::deselect(self);
        let home = godot_rules::smart_home(&text, col, &rows);
        TextEditorPort::set_caret_column(self, home as i32);
    }

    fn first_non_whitespace(&self, line: i32) -> i32 {
        self.lines[line as usize]
            .chars()
            .take_while(|&c| is_whitespace(c))
            .count() as i32
    }

    /// `_calculate_spaces_till_next_left_indent`.
    fn spaces_left(&self, col: i32) -> i32 {
        let size = self.types().rules.indent_size as i32;
        match col % size {
            0 => size,
            n => n,
        }
    }

    /// `_calculate_spaces_till_next_right_indent`.
    fn spaces_right(&self, col: i32) -> i32 {
        let size = self.types().rules.indent_size as i32;
        size - col % size
    }

    /// `get_line_ranges_from_carets` for caret 0.
    fn caret_lines(&self) -> std::ops::RangeInclusive<i32> {
        let (from, mut to) = (self.selection_from_line(0), self.selection_to_line(0));
        if self.has_selection() && self.selection_to_col(0) == 0 {
            to -= 1;
        }
        from..=to
    }
}

impl TypingPort for MockTextEdit {
    fn can_type(&self) -> bool {
        self.godot_types.is_some() && self.carets.len() == 1
    }

    fn line_count(&self) -> i32 {
        self.lines.len() as i32
    }

    fn line(&self, line: i32) -> String {
        self.lines[line as usize].clone()
    }

    fn caret(&self) -> (i32, i32) {
        (self.carets[0].line, self.carets[0].column)
    }

    fn select(&mut self, origin: (i32, i32), caret: (i32, i32)) {
        TextEditorPort::select(
            self,
            CharLineCol::new(origin.0, origin.1),
            CharLineCol::new(caret.0, caret.1),
        );
    }

    fn push_char(&mut self, c: char) -> bool {
        if let Some(left) = &mut self.pushes_handled {
            if *left == 0 {
                return false;
            }
            *left -= 1;
        }
        self.godot_type_char(c);
        true
    }

    fn backspace(&mut self) {
        self.godot_backspace();
    }

    fn indent(&mut self) {
        self.godot_do_indent();
    }

    fn unindent(&mut self) {
        self.godot_unindent_lines();
    }

    fn text(&self) -> String {
        self.get_text()
    }

    /// Godot's defaults off macOS (input_map.cpp, script_text_editor.cpp).
    fn bound(&self, key: KeyEvent) -> Option<Stroke> {
        Some(match &*key.to_vim_notation() {
            "<C-BS>" => Stroke::Text(TextKey::BackspaceWord),
            "<C-Del>" => Stroke::Text(TextKey::DeleteWord),
            "<C-CR>" => Stroke::Text(TextKey::NewLineBelow),
            "<C-S-CR>" => Stroke::Text(TextKey::NewLineAbove),
            "<M-Up>" => Stroke::Line(LineOp::MoveUp),
            "<M-Down>" => Stroke::Line(LineOp::MoveDown),
            "<C-S-k>" => Stroke::Line(LineOp::Delete),
            "<C-S-d>" => Stroke::Line(LineOp::DuplicateSelection),
            "<C-M-Down>" => Stroke::Line(LineOp::DuplicateLines),
            _ => return None,
        })
    }

    fn push_text_key(&mut self, action: TextKey, _: KeyEvent) -> bool {
        if let Some(left) = &mut self.pushes_handled {
            if *left == 0 {
                return false;
            }
            *left -= 1;
        }
        match action {
            TextKey::BackspaceWord => self.godot_backspace_word(),
            TextKey::DeleteWord => self.godot_delete_word(),
            TextKey::NewLineBelow => self.godot_new_line(NewLine::Below),
            TextKey::NewLineAbove => self.godot_new_line(NewLine::Above),
        }
        true
    }

    fn line_op(&mut self, op: LineOp) {
        match op {
            LineOp::MoveUp => self.godot_move_lines(false),
            LineOp::MoveDown => self.godot_move_lines(true),
            LineOp::Delete => self.godot_delete_lines(),
            LineOp::DuplicateSelection => self.godot_duplicate_selection(),
            LineOp::DuplicateLines => self.godot_duplicate_lines(),
        }
    }

    fn accept(&mut self) {}
}

/// `OwnedGodotIndentProvider` on the mock: Enter, `o` and `O` the engine
/// types get Godot's rules, read from the rule text as production does.
impl vim_core::document::IndentProvider for MockTextEdit {
    fn indent_for_new_line(
        &self,
        line: vim_core::primitives::LineNumber,
    ) -> vim_core::document::IndentResult {
        let number = usize::from(line);
        let text = self.lines.get(number).cloned().unwrap_or_default();
        let indent = if number < self.lines.len() {
            self.rule_new_line(&text, number, 0, true, NewLine::Below)
                .indent
        } else {
            String::new()
        };
        vim_core::document::IndentResult::Simple {
            indent: vim_core::VimString::from(indent.as_str()),
            append: None,
        }
    }

    fn split_line(
        &self,
        at: vim_core::document::RuleText<'_>,
    ) -> Option<vim_core::document::IndentResult> {
        let (text, number, col, host_equal) = self.rule_line(&at);
        let result = self.rule_new_line(text, number, col, host_equal, NewLine::Split);
        Some(match result.closing {
            Some(closing) => vim_core::document::IndentResult::IndentOutdent {
                indent: vim_core::VimString::from(result.indent.as_str()),
                append: None,
                closing_indent: vim_core::VimString::from(closing.as_str()),
            },
            None => vim_core::document::IndentResult::Simple {
                indent: vim_core::VimString::from(result.indent.as_str()),
                append: None,
            },
        })
    }

    fn indent_for_line_above(
        &self,
        at: vim_core::document::RuleText<'_>,
    ) -> Option<vim_core::document::IndentResult> {
        let (text, number, col, host_equal) = self.rule_line(&at);
        let result = self.rule_new_line(text, number, col, host_equal, NewLine::Above);
        Some(vim_core::document::IndentResult::Simple {
            indent: vim_core::VimString::from(result.indent.as_str()),
            append: None,
        })
    }
}

impl MockTextEdit {
    /// The cursor's line in `at`: text, number, char column, and whether
    /// the mock's line equals it (`RuleLine::of`).
    fn rule_line<'a>(
        &self,
        at: &vim_core::document::RuleText<'a>,
    ) -> (&'a str, usize, usize, bool) {
        let cursor = at.cursor.min(at.text.len());
        let start = at.text[..cursor].rfind('\n').map_or(0, |i| i + 1);
        let end = at.text[cursor..]
            .find('\n')
            .map_or(at.text.len(), |i| cursor + i);
        let text = &at.text[start..end];
        let number = at.text[..start].matches('\n').count();
        let host_equal =
            end <= at.host_equal_before && self.lines.get(number).is_some_and(|l| l == text);
        (
            text,
            number,
            at.text[start..cursor].chars().count(),
            host_equal,
        )
    }

    fn rule_new_line(
        &self,
        text: &str,
        number: usize,
        col: usize,
        host_equal: bool,
        at: NewLine,
    ) -> godot_rules::NewLineIndent {
        let in_comment = |c: Option<usize>| host_equal && self.is_in_comment(number as i32, c);
        let close_key = |open: char| {
            self.types()
                .close_key(&[open])
                .map(|close| close.iter().collect::<String>())
        };
        godot_rules::new_line(text, col, at, &self.types().rules, &in_comment, &close_key)
    }

    /// Whether the mock types as Godot, so its rules are the indent provider.
    pub(crate) fn types_as_godot(&self) -> bool {
        self.godot_types.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn godot(text: &str, line: i32, col: i32) -> MockTextEdit {
        let mut mock = MockTextEdit::new(text).with_godot_types(GodotTypes::gdscript(false, 4));
        mock.set_caret_line(line);
        mock.set_caret_column(col);
        mock
    }

    #[test]
    fn home_goes_through_the_smart_home_port() {
        let mut mock = godot("\t\tfoo", 0, 5);
        mock.godot_home();
        assert_eq!(mock.get_caret_column(), 2);
        mock.godot_home();
        assert_eq!(mock.get_caret_column(), 0);
    }

    #[test]
    fn a_line_below_and_above_take_godots_indent() {
        let mut mock = godot("\tif x:", 0, 2);
        mock.godot_new_line(NewLine::Below);
        assert_eq!(mock.get_text(), "\tif x:\n\t\t");
        assert_eq!((mock.get_caret_line(), mock.get_caret_column()), (1, 2));
        let mut mock = godot("\tif x:", 0, 2);
        mock.godot_new_line(NewLine::Above);
        assert_eq!(mock.get_text(), "\t\n\tif x:");
        assert_eq!((mock.get_caret_line(), mock.get_caret_column()), (0, 1));
    }

    /// A `#` inside a string is no comment; one after it is.
    #[test]
    fn delimiters_follow_gdscript() {
        let mock = godot("var s = \"a # b\" # c", 0, 0);
        assert!(!mock.is_in_comment(0, Some(12)));
        assert!(mock.is_in_string(0, 12));
        assert!(mock.is_in_comment(0, Some(18)));
        assert!(!mock.is_in_comment(0, None), "code before the comment");
        assert!(godot("\t# all", 0, 0).is_in_comment(0, None));
    }

    #[test]
    fn a_triple_quote_pairs_before_a_single_one() {
        let mut mock = godot("\t\"\"", 0, 3);
        mock.godot_type_char('"');
        assert_eq!(mock.get_text(), "\t\"\"\"\"\"\"");
        assert_eq!(mock.get_caret_column(), 4);
    }
}
