//! Which lines a closed fold hides, read from Godot's
//! `get_next_visible_line_offset_from` walk (`text_edit.cpp`): the lines
//! walked from `line` until `amount` visible lines were seen, `line`
//! included, stopping at either end of the text. The Godot fold provider,
//! the port and the mock all answer through these rules.

/// A line inside a closed fold. Counted upward: a fold header is never the
/// last line, while counting down from a hidden last line stops at it.
pub(crate) fn is_hidden(line: i32, last: i32, offset_from: impl Fn(i32, i32) -> i32) -> bool {
    line > 0 && line <= last && offset_from(line, -1) > 1
}

/// The header of the closed fold that hides `line`.
fn header(line: i32, offset_from: impl Fn(i32, i32) -> i32) -> i32 {
    line - offset_from(line, -1) + 1
}

/// The first visible line after `line` going down, or the last line when
/// a closed fold hides every line from `line` to the end.
pub(crate) fn next_visible_down(
    line: i32,
    last: i32,
    offset_from: impl Fn(i32, i32) -> i32 + Copy,
) -> i32 {
    if is_hidden(line, last, offset_from) {
        line + offset_from(line, 1) - 1
    } else {
        line
    }
}

/// The header of the fold that hides `line`, or `line` when it shows.
pub(crate) fn next_visible_up(
    line: i32,
    last: i32,
    offset_from: impl Fn(i32, i32) -> i32 + Copy,
) -> i32 {
    if is_hidden(line, last, offset_from) {
        header(line, offset_from)
    } else {
        line
    }
}

/// The hidden lines of the closed fold that hides `line`, first and last.
pub(crate) fn enclosing(
    line: i32,
    last: i32,
    offset_from: impl Fn(i32, i32) -> i32 + Copy,
) -> Option<(i32, i32)> {
    if !is_hidden(line, last, offset_from) {
        return None;
    }
    let start = header(line, offset_from) + 1;
    let below = line + offset_from(line, 1) - 1;
    let end = if is_hidden(below, last, offset_from) {
        below
    } else {
        below - 1
    };
    Some((start, end))
}
