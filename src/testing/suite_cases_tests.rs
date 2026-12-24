//! `scripts/godot-suite/cases.jsonl`: the rows about Godot's undo state how
//! often it met Vim's undo history.

/// Every id has an `undo` field in its `end` snapshot, except those of
/// [`VANILLA_ROWS`].
const UNDO_ROWS: [&str; 29] = [
    "undo-ctrlz-then-u",
    "undo-u-then-ctrlz",
    "undo-menu-then-u",
    "undo-ctrlz-shiftz",
    "undo-ctrlz-redo",
    "undo-ctrlz-multi",
    "undo-ctrlz-after-rebase",
    "undo-too-far-mixed",
    "undo-c-s-z",
    "undo-visual-ctrlz",
    "undo-oppending-ctrlz",
    "undo-ctrlz-carets",
    "undo-saved-ctrlz",
    "issue40-block-ctrlz",
    "undo-macro-ctrlz",
    "undo-macro-insert",
    "undo-insert-arrow-ctrlz",
    "undo-insert-click-ctrlz",
    "undo-ctrlz-insert",
    "undo-ctrlo-ctrlz",
    "undo-ctrlz-partial",
    "undo-ctrlz-partial-twice",
    "undo-ctrlz-partial-redo",
    "undo-ctrlz-u-redo",
    "undo-saved-split",
    "ctrlz-in-fold",
    "undo-macro-completion",
    "undo-move",
    "undo-undojoin",
];

/// Compared with vanilla Godot, which has no counters.
const VANILLA_ROWS: [&str; 1] = ["ctrlz-in-fold"];

/// The object after `"name": ` directly inside the JSON object `obj`.
fn member<'a>(obj: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("\"{name}\": ");
    let (mut depth, mut in_string, mut escaped) = (0, false, false);
    let mut start = None;
    for (i, c) in obj.char_indices() {
        if in_string {
            in_string = c != '"' || escaped;
            escaped = c == '\\' && !escaped;
            continue;
        }
        match c {
            '"' => {
                if depth == 1 && obj[i..].starts_with(&key) {
                    let value = i + key.len();
                    start = Some(value).filter(|&v| obj[v..].starts_with('{'));
                }
                in_string = true;
            }
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth == 1 {
                    if let Some(s) = start {
                        return Some(&obj[s..=i]);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

#[test]
fn member_reads_nested_objects_past_strings() {
    let line = r#"{"id": "a", "text": "\"end\": {", "expect": {"undo": {"text": ["}"]}, "end": {"undo": {"n": 1}, "x": null}}}"#;
    let expect = member(line, "expect").unwrap();
    assert_eq!(member(expect, "undo"), Some(r#"{"text": ["}"]}"#));
    assert_eq!(
        member(expect, "end"),
        Some(r#"{"undo": {"n": 1}, "x": null}"#)
    );
    assert_eq!(member(r#"{"x": null, "y": {}}"#, "x"), None);
    assert_eq!(member(line, "end"), None);
}

#[test]
fn undo_rows_state_their_counters() {
    let cases = include_str!("../../scripts/godot-suite/cases.jsonl");
    for id in UNDO_ROWS {
        let head = format!("{{\"id\": \"{id}\", ");
        let lines: Vec<&str> = cases.lines().filter(|l| l.starts_with(&head)).collect();
        assert_eq!(lines.len(), 1, "{id}: one row");
        let counters = member(lines[0], "expect")
            .and_then(|expect| member(expect, "end"))
            .and_then(|end| member(end, "undo"));
        assert_eq!(
            counters.is_some(),
            !VANILLA_ROWS.contains(&id),
            "{id}: undo in the end snapshot"
        );
    }
    println!("{} undo rows", UNDO_ROWS.len());
}
