//! `scripts/godot-suite/corpus/` holds what vanilla Godot typed for one
//! generated set of key sequences, one file per Godot version
//! (`scripts/godot-suite.sh --corpus`). A model of Godot's typing rules is
//! checked against it, so every file must hold the same sequences.

use std::path::{Path, PathBuf};

use vim_core::execution::{HostTypeOutcome, HostTypeRequest};
use vim_core::keymap::{Key, KeyEvent, Modifiers};

use super::mock_text_edit::GodotTypes;
use crate::bridge::godot_rules::NewLine;
use crate::bridge::host_typing::{line_start, type_key};
use crate::bridge::port::TextEditorPort;
use crate::testing::MockTextEdit;
use crate::types::CharLineCol;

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

/// Enough JSON for the corpus files.
#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn parse(text: &str) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let mut at = 0;
        let value = Self::value(&chars, &mut at);
        Self::blank(&chars, &mut at);
        assert_eq!(at, chars.len(), "trailing text in {text}");
        value
    }

    fn blank(c: &[char], at: &mut usize) {
        while *at < c.len() && c[*at].is_whitespace() {
            *at += 1;
        }
    }

    fn value(c: &[char], at: &mut usize) -> Self {
        Self::blank(c, at);
        match c[*at] {
            '{' => {
                *at += 1;
                let mut fields = Vec::new();
                loop {
                    Self::blank(c, at);
                    if c[*at] == '}' {
                        *at += 1;
                        return Self::Obj(fields);
                    }
                    let Self::Str(key) = Self::value(c, at) else {
                        panic!("object key at {at}");
                    };
                    Self::blank(c, at);
                    assert_eq!(c[*at], ':');
                    *at += 1;
                    fields.push((key, Self::value(c, at)));
                    Self::blank(c, at);
                    if c[*at] == ',' {
                        *at += 1;
                    }
                }
            }
            '[' => {
                *at += 1;
                let mut items = Vec::new();
                loop {
                    Self::blank(c, at);
                    if c[*at] == ']' {
                        *at += 1;
                        return Self::Arr(items);
                    }
                    items.push(Self::value(c, at));
                    Self::blank(c, at);
                    if c[*at] == ',' {
                        *at += 1;
                    }
                }
            }
            '"' => {
                *at += 1;
                let mut s = String::new();
                loop {
                    let ch = c[*at];
                    *at += 1;
                    match ch {
                        '"' => return Self::Str(s),
                        '\\' => {
                            let e = c[*at];
                            *at += 1;
                            s.push(match e {
                                'n' => '\n',
                                't' => '\t',
                                'r' => '\r',
                                'b' => '\u{8}',
                                'f' => '\u{c}',
                                'u' => {
                                    let hex: String = c[*at..*at + 4].iter().collect();
                                    *at += 4;
                                    char::from_u32(u32::from_str_radix(&hex, 16).expect("hex"))
                                        .expect("a BMP char")
                                }
                                other => other,
                            });
                        }
                        other => s.push(other),
                    }
                }
            }
            't' | 'f' | 'n' => {
                let word: String = c[*at..].iter().take_while(|c| c.is_alphabetic()).collect();
                *at += word.len();
                match word.as_str() {
                    "true" => Self::Bool(true),
                    "false" => Self::Bool(false),
                    "null" => Self::Null,
                    other => panic!("not JSON: {other}"),
                }
            }
            _ => {
                let num: String = c[*at..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))
                    .collect();
                *at += num.len();
                Self::Num(num.parse().expect("number"))
            }
        }
    }

    fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn at(&self, key: &str) -> &Self {
        self.get(key)
            .unwrap_or_else(|| panic!("no {key} in {self:?}"))
    }

    fn str(&self) -> &str {
        match self {
            Self::Str(s) => s,
            other => panic!("not a string: {other:?}"),
        }
    }

    fn int(&self) -> i32 {
        match self {
            Self::Num(n) => *n as i32,
            other => panic!("not a number: {other:?}"),
        }
    }

    fn arr(&self) -> &[Self] {
        match self {
            Self::Arr(items) => items,
            other => panic!("not an array: {other:?}"),
        }
    }

    fn ints(&self) -> Vec<i32> {
        self.arr().iter().map(Self::int).collect()
    }
}

#[test]
fn json_reads_what_the_corpus_holds() {
    let v = Json::parse(r#"{"a": [1, -2], "s": "x\"\\\n\u00e9", "t": true, "n": null}"#);
    assert_eq!(v.at("a").ints(), [1, -2]);
    assert_eq!(v.at("s").str(), "x\"\\\né");
    assert_eq!(v.at("t"), &Json::Bool(true));
    assert_eq!(v.at("n"), &Json::Null);
}

fn corpus_files() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/godot-suite/corpus");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read corpus/")
        .map(|e| e.expect("corpus entry").path())
        .collect();
    files.sort();
    files
}

/// The keys of a corpus sequence, in Vim notation.
fn corpus_keys(keys: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = keys;
    while !rest.is_empty() {
        let named = rest
            .strip_prefix('<')
            .and_then(|r| r.find('>'))
            .map(|end| &rest[..end + 2]);
        let token = named.unwrap_or_else(|| &rest[..rest.chars().next().unwrap().len_utf8()]);
        out.push(token.to_owned());
        rest = &rest[token.len()..];
    }
    out
}

/// One key as Godot's script editor takes it: the keys a host types go
/// through the production transport into the mock's model of Godot, Enter
/// through the production port.
fn godot_types_key(mock: &mut MockTextEdit, key: &str) {
    let event = match key {
        "<CR>" => return mock.godot_new_line(NewLine::Split),
        "<Home>" => return mock.godot_home(),
        "<Del>" => return mock.godot_delete(),
        "<C-CR>" => KeyEvent::new(Key::Enter, Modifiers::CTRL),
        "<C-S-CR>" => KeyEvent::new(Key::Enter, Modifiers::CTRL | Modifiers::SHIFT),
        "<BS>" => KeyEvent::new(Key::Backspace, Modifiers::NONE),
        "<Tab>" => KeyEvent::new(Key::Tab, Modifiers::NONE),
        "<S-Tab>" => KeyEvent::new(Key::Tab, Modifiers::SHIFT),
        "<Space>" => KeyEvent::char(' '),
        c if c.chars().count() == 1 => KeyEvent::char(c.chars().next().unwrap()),
        other => panic!("no corpus key {other}"),
    };
    let text = mock.get_text();
    let outcome = type_key(mock, true, &HostTypeRequest::Key(event), |_| {}, &|line| {
        line_start(&text, line)
    });
    assert!(
        matches!(outcome, HostTypeOutcome::Typed(_)),
        "{key}: {outcome:?}"
    );
}

/// What the mock made of one sequence differs from what vanilla Godot did.
fn replay_mismatch(fixtures: &[Json], record: &Json) -> Option<String> {
    let fixture = &fixtures[record.at("f").int() as usize];
    let text = fixture.at("text").str();
    let spaces = fixture.at("spaces") == &Json::Bool(true);
    let mut mock = MockTextEdit::new(text).with_godot_types(GodotTypes::gdscript(spaces, 4));
    let at = record.at("at").ints();
    match at[..] {
        [line, col] => {
            mock.set_caret_line(line);
            mock.set_caret_column(col);
        }
        [ol, oc, cl, cc] => mock.select(CharLineCol::new(ol, oc), CharLineCol::new(cl, cc)),
        _ => panic!("at: {at:?}"),
    }
    for key in corpus_keys(record.at("keys").str()) {
        godot_types_key(&mut mock, &key);
    }

    let edit = record.at("edit").arr();
    let mut want: Vec<String> = text.split('\n').map(str::to_owned).collect();
    let (first, count) = (edit[0].int() as usize, edit[1].int() as usize);
    let rows = edit[2].arr().iter().map(|r| r.str().to_owned());
    want.splice(first..first + count, rows);
    let want_sel = record.get("sel").map(Json::ints);

    let got: Vec<String> = mock.get_text().split('\n').map(str::to_owned).collect();
    let got_caret = vec![mock.get_caret_line(), mock.get_caret_column()];
    let got_sel = mock.carets_with_selection()[0]
        .2
        .map(|(line, col)| vec![line, col]);
    (got != want || got_caret != record.at("caret").ints() || got_sel != want_sel).then(|| {
        format!(
            "n {} keys {:?} at {at:?}:\n  godot {want:?} caret {:?} sel {want_sel:?}\n  mock  {got:?} caret {got_caret:?} sel {got_sel:?}",
            record.at("n").int(),
            record.at("keys").str(),
            record.at("caret").ints(),
        )
    })
}

/// The sequences each corpus file holds at least (`corpus.gd` `COUNT`).
const CORPUS_FLOOR: i32 = 2000;

/// Every sequence each Godot typed, replayed on the mock typing as Godot:
/// the text, the caret and the selection left must be Godot's.
#[test]
fn the_mock_types_every_corpus_sequence_as_godot_did() {
    let mut replayed = 0;
    for path in corpus_files() {
        let text = std::fs::read_to_string(&path).expect("read corpus file");
        let mut lines = text.lines();
        let header = Json::parse(lines.next().expect("header"));
        let settings = header.at("settings");
        assert_eq!(
            settings,
            &Json::Obj(vec![(
                "text_editor/completion/code_complete_enabled".into(),
                Json::Bool(false)
            )]),
            "{}: the model assumes the editor's defaults otherwise",
            path.display()
        );
        let fixtures = header.at("fixtures").arr();
        let count = header.at("count").int();
        let records: Vec<Json> = lines.map(Json::parse).collect();
        assert_eq!(
            records.len(),
            count as usize,
            "{}: sequences",
            path.display()
        );
        assert!(
            count >= CORPUS_FLOOR,
            "{}: {count} sequences",
            path.display()
        );
        let mismatches: Vec<String> = records
            .iter()
            .filter_map(|record| replay_mismatch(fixtures, record))
            .collect();
        assert!(
            mismatches.is_empty(),
            "{}: {} sequences differ, the first:\n{}",
            path.display(),
            mismatches.len(),
            mismatches[..mismatches.len().min(8)].join("\n")
        );
        replayed += 1;
    }
    assert!(replayed >= 4, "{replayed} corpus files");
}

/// The `suite: true` rows of CI's Godot matrix.
fn ci_suite_godots() -> Vec<String> {
    let ci = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml"),
    )
    .expect("read ci.yml");
    let mut out = Vec::new();
    let mut godot = None;
    for line in ci.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("- godot: ") {
            godot = Some(v.to_owned());
        } else if line == "suite: true" {
            out.extend(godot.take());
        }
    }
    out
}

/// Each Godot CI runs the suite on has its corpus, which the model must
/// type, and stored hashes of the Godot functions the rules follow
/// (`scripts/check-godot-rules.sh`): a new Godot comes with both.
#[test]
fn every_ci_godot_has_a_corpus_and_stored_rule_hashes() {
    let godots = ci_suite_godots();
    assert!(godots.len() >= 4, "suite rows: {godots:?}");
    let files: Vec<String> = corpus_files()
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    let rules = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/godot-rules.txt"),
    )
    .expect("read godot-rules.txt");
    let functions = rules.lines().filter(|l| l.starts_with("fn ")).count();
    for godot in godots {
        assert!(
            files.contains(&format!("{godot}.jsonl")),
            "no corpus for {godot}: scripts/godot-suite.sh --corpus on it"
        );
        let stored = rules
            .lines()
            .filter(|l| l.starts_with(&format!("hash {godot} ")))
            .count();
        assert_eq!(
            stored, functions,
            "{godot}: {stored} of {functions} rule hashes stored (scripts/check-godot-rules.sh)"
        );
    }
}
