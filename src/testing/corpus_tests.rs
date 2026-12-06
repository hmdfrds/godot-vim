//! `scripts/godot-suite/corpus/` holds what vanilla Godot typed for one
//! generated set of key sequences, one file per Godot version
//! (`scripts/godot-suite.sh --corpus`). A model of Godot's typing rules is
//! checked against it, so every file must hold the same sequences.

use std::path::Path;

/// The value after `"name":` in one JSON object line, up to its end.
fn field<'a>(line: &'a str, name: &str) -> &'a str {
    let key = format!("\"{name}\":");
    let start = line
        .find(&key)
        .unwrap_or_else(|| panic!("no {name} in {line}"))
        + key.len();
    let rest = &line[start..];
    let end = if let Some(body) = rest.strip_prefix('"') {
        let mut escaped = false;
        let close = body
            .char_indices()
            .find(|&(_, c)| {
                let hit = c == '"' && !escaped;
                escaped = c == '\\' && !escaped;
                hit
            })
            .map(|(i, _)| i)
            .unwrap_or_else(|| panic!("unclosed {name} in {line}"));
        close + 2
    } else if rest.starts_with('[') {
        rest.find(']').expect("closing bracket") + 1
    } else {
        rest.find([',', '}']).expect("end of number")
    };
    &rest[..end]
}

#[test]
fn typing_corpus_holds_the_same_sequences_for_every_godot() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/godot-suite/corpus");
    let mut first: Option<(String, Vec<String>)> = None;
    let mut files = 0;
    for entry in std::fs::read_dir(&dir).expect("read corpus/") {
        let path = entry.expect("corpus entry").path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.ends_with(".jsonl"), "{name} is not a corpus file");
        let text = std::fs::read_to_string(&path).expect("read corpus file");
        let mut lines = text.lines();
        let header = lines.next().expect("header line");
        let count: usize = field(header, "count").parse().expect("count");
        assert!(count <= 2000, "{name}: {count} sequences, at most 2000");
        assert_eq!(
            field(header, "godot"),
            format!("\"{}\"", name.trim_end_matches(".jsonl")),
            "{name}: header names another Godot"
        );
        let inputs: Vec<String> = lines
            .enumerate()
            .map(|(i, l)| {
                assert_eq!(field(l, "n"), i.to_string(), "{name}: sequence order");
                for f in ["edit", "caret"] {
                    field(l, f);
                }
                format!("{} {} {}", field(l, "f"), field(l, "at"), field(l, "keys"))
            })
            .collect();
        assert_eq!(inputs.len(), count, "{name}: sequences against the header");
        let seed_here = field(header, "seed").to_owned();
        match &first {
            None => first = Some((seed_here, inputs)),
            Some((seed, want)) => {
                assert_eq!(&seed_here, seed, "{name}: another seed");
                assert!(
                    want == &inputs,
                    "{name}: other sequences than the first file"
                );
            }
        }
        files += 1;
    }
    assert!(files > 0, "no corpus file in {}", dir.display());
}
