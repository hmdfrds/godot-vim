//! Godot's own rules for the keys the engine still types: a new line
//! (`CodeEdit::_new_line`) and Home (`TextEdit::_move_caret_to_line_start`),
//! as pure functions over one line, so Enter, `o`, `O` and Home typed by the
//! engine (live or in a replay) give what Godot gives.

/// The CodeEdit settings `_new_line` reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IndentRules {
    /// `indent_text`: one level, a Tab or `indent_size` spaces.
    pub(crate) unit: String,
    pub(crate) indent_size: usize,
    pub(crate) auto_indent: bool,
    pub(crate) prefixes: Vec<char>,
}

impl Default for IndentRules {
    /// CodeEdit's defaults with GDScript's prefixes.
    fn default() -> Self {
        Self {
            unit: "\t".to_owned(),
            indent_size: 4,
            auto_indent: true,
            prefixes: vec![':', '{', '[', '('],
        }
    }
}

/// Where `_new_line` opens the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NewLine {
    /// Enter: the line splits at the caret (`ui_text_newline`).
    Split,
    /// A blank line below, the caret line kept whole (`o`).
    Below,
    /// A blank line above (`O`, `ui_text_newline_above`).
    Above,
}

/// What `_new_line` puts on the new line, and on the line after it when
/// Enter splits a pair such as `{}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NewLineIndent {
    pub(crate) indent: String,
    pub(crate) closing: Option<String>,
}

/// `CodeEdit::_new_line` (`scene/gui/code_edit.cpp`, the same from
/// 4.5-stable to 4.7.1-stable) for one caret at char column `cc` of `line`.
/// `in_comment(None)` is `is_in_comment(line)`, the whole line;
/// `in_comment(Some(col))` the column. `close_key` is
/// Godot's closer for an opening key, if it has one.
pub(crate) fn new_line(
    line: &str,
    cc: usize,
    at: NewLine,
    rules: &IndentRules,
    in_comment: &dyn Fn(Option<usize>) -> bool,
    close_key: &dyn Fn(char) -> Option<String>,
) -> NewLineIndent {
    let chars: Vec<char> = line.chars().collect();
    let cc = match at {
        NewLine::Split => cc.min(chars.len()),
        NewLine::Below | NewLine::Above => chars.len(),
    };
    let size = rules.indent_size.max(1);

    // Spaces count in whole levels; a Tab or a full level adds `unit`.
    let mut indent = String::new();
    let mut space_count = 0;
    let mut line_col = 0;
    while line_col < cc {
        match chars[line_col] {
            '\t' => {
                indent.push_str(&rules.unit);
                space_count = 0;
            }
            ' ' => {
                space_count += 1;
                if space_count == size {
                    indent.push_str(&rules.unit);
                    space_count = 0;
                }
            }
            _ => break,
        }
        line_col += 1;
    }
    if at == NewLine::Above || !rules.auto_indent || cc == 0 || in_comment(None) {
        return NewLineIndent {
            indent,
            closing: None,
        };
    }

    let mut should_indent = false;
    let mut indent_char = ' ';
    while line_col < cc {
        let c = chars[line_col];
        if rules.prefixes.contains(&c) && !in_comment(Some(line_col)) {
            should_indent = true;
            indent_char = c;
            line_col += 1;
            continue;
        }
        // Trailing blanks or a comment after the prefix keep it; the `+ 1`
        // skips the comment delimiter itself, as Godot does.
        if should_indent && !is_whitespace(c) && !in_comment(Some(line_col + 1)) {
            should_indent = false;
        }
        line_col += 1;
    }
    if !should_indent {
        return NewLineIndent {
            indent,
            closing: None,
        };
    }
    let base = indent.clone();
    indent.push_str(&rules.unit);
    // Only a split takes the closer below; `o` leaves it on its line.
    let closing = (at == NewLine::Split)
        .then(|| close_key(indent_char))
        .flatten()
        .filter(|close| !close.is_empty())
        .filter(|close| {
            chars[cc..]
                .iter()
                .copied()
                .take(close.chars().count())
                .eq(close.chars())
        })
        .map(|_| base);
    NewLineIndent { indent, closing }
}

/// `TextEdit::_move_caret_to_line_start` (`scene/gui/text_edit.cpp`, the
/// same from 4.5-stable to 4.7.1-stable): the char column Home moves to from
/// `col`. `rows` are the char lengths of the line's wrapped rows (one row
/// when it does not wrap).
pub(crate) fn smart_home(line: &str, col: usize, rows: &[usize]) -> usize {
    let mut row_start = 0;
    let mut wrap_index = 0;
    let mut end = 0;
    // `get_line_wrap_index_at_column`: the first row that ends past `col`.
    for (i, len) in rows.iter().enumerate() {
        wrap_index = i;
        end += len;
        if end > col {
            break;
        }
    }
    for len in rows.iter().take(wrap_index) {
        row_start += len;
    }
    if col == row_start || wrap_index == 0 {
        let first = line.chars().take_while(|&c| is_whitespace(c)).count();
        if col == first {
            0
        } else {
            first
        }
    } else {
        row_start
    }
}

/// Godot's `is_whitespace` (`core/string/char_utils.h`).
pub(crate) fn is_whitespace(c: char) -> bool {
    matches!(
        c,
        ' ' | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200b}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{9}'..='\u{d}'
            | '\u{85}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spaces(n: usize) -> IndentRules {
        IndentRules {
            unit: " ".repeat(n),
            indent_size: n,
            ..IndentRules::default()
        }
    }

    fn no_comment(_: Option<usize>) -> bool {
        false
    }

    fn pairs(c: char) -> Option<String> {
        match c {
            '(' => Some(")".into()),
            '[' => Some("]".into()),
            '{' => Some("}".into()),
            _ => None,
        }
    }

    fn split(line: &str, cc: usize, rules: &IndentRules) -> NewLineIndent {
        new_line(line, cc, NewLine::Split, rules, &no_comment, &pairs)
    }

    fn simple(indent: &str) -> NewLineIndent {
        NewLineIndent {
            indent: indent.to_owned(),
            closing: None,
        }
    }

    /// Godot's own cases, `tests/scene/test_code_edit.h` "new line": the
    /// line keeps its indent, a prefix adds a level, a pair splits.
    #[test]
    fn godots_new_line_cases() {
        let tabs = IndentRules::default();
        assert_eq!(
            split("test{}", 5, &tabs),
            NewLineIndent {
                indent: "\t".into(),
                closing: Some(String::new()),
            }
        );
        assert_eq!(
            split("test{}", 5, &spaces(4)),
            NewLineIndent {
                indent: "    ".into(),
                closing: Some(String::new()),
            }
        );
        assert_eq!(split("\ttest:", 6, &tabs), simple("\t\t"));
        assert_eq!(split("\ttest", 5, &tabs), simple("\t"));
        assert_eq!(split("test{}", 6, &tabs), simple(""), "after the closer");
        assert_eq!(split("\tvar a = [", 10, &tabs).indent, "\t\t");
    }

    /// A level of spaces counts once it is whole: two spaces under size 4
    /// give no indent, and a Tab drops the spaces before it.
    #[test]
    fn partial_space_levels_are_dropped() {
        assert_eq!(split("  x", 3, &spaces(4)), simple(""));
        assert_eq!(split("      x", 7, &spaces(4)), simple("    "));
        assert_eq!(split("  \tx", 4, &IndentRules::default()), simple("\t"));
    }

    #[test]
    fn a_prefix_counts_only_at_the_end() {
        let tabs = IndentRules::default();
        assert_eq!(split("if x: y", 7, &tabs), simple(""));
        assert_eq!(split("if x:  ", 7, &tabs), simple("\t"));
        assert_eq!(split("f(a)", 4, &tabs), simple(""));
    }

    #[test]
    fn comments_take_no_level() {
        let tabs = IndentRules::default();
        let whole = |c: Option<usize>| c.is_none();
        assert_eq!(
            new_line("# todo:", 7, NewLine::Split, &tabs, &whole, &pairs),
            simple("")
        );
        // `if x: # note`: the comment from column 6 keeps the `:`.
        let tail = |c: Option<usize>| c.is_some_and(|c| c >= 7);
        assert_eq!(
            new_line("if x: # note", 12, NewLine::Split, &tabs, &tail, &pairs),
            simple("\t")
        );
    }

    #[test]
    fn above_and_below_and_no_auto_indent() {
        let tabs = IndentRules::default();
        let at = |line, at| new_line(line, 0, at, &tabs, &no_comment, &pairs);
        assert_eq!(at("\tif x:", NewLine::Above), simple("\t"));
        assert_eq!(at("\tif x:", NewLine::Below), simple("\t\t"));
        assert_eq!(at("\tf()", NewLine::Below), simple("\t"));
        let off = IndentRules {
            auto_indent: false,
            ..IndentRules::default()
        };
        assert_eq!(split("\tif x:", 6, &off), simple("\t"));
    }

    /// Godot's `test_code_edit.h` / `test_text_edit.h` Home cases: first
    /// non-blank, then column 0, then back.
    #[test]
    fn home_toggles_between_the_first_non_blank_and_column_0() {
        assert_eq!(smart_home("\t\tfoo", 5, &[5]), 2);
        assert_eq!(smart_home("\t\tfoo", 2, &[5]), 0);
        assert_eq!(smart_home("\t\tfoo", 0, &[5]), 2);
        assert_eq!(smart_home("\t\tfoo", 1, &[5]), 2);
        assert_eq!(smart_home("foo", 2, &[3]), 0);
    }

    #[test]
    fn home_on_a_wrapped_row_goes_to_the_row_start() {
        let line = "\tabcdefghij";
        assert_eq!(smart_home(line, 9, &[6, 5]), 6);
        assert_eq!(smart_home(line, 6, &[6, 5]), 1);
        assert_eq!(smart_home(line, 3, &[6, 5]), 1);
    }
}
