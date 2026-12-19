//! The crate's production source, for the source ratchets: every `.rs` file
//! under `src/` except the test modules, each with its inline test modules
//! cut out by brace matching, so code after a test module is still scanned.

use std::collections::HashSet;
use std::path::Path;

/// The byte after a string, char, or comment starting at `i`, or `None`
/// when `i` starts plain code.
fn skip_literal(b: &[u8], i: usize) -> Option<usize> {
    let at = |k: usize| b.get(k).copied();
    match (at(i)?, at(i + 1)) {
        (b'/', Some(b'/')) => Some(
            b[i..]
                .iter()
                .position(|&c| c == b'\n')
                .map_or(b.len(), |p| i + p),
        ),
        (b'/', Some(b'*')) => {
            let (mut depth, mut k) = (1usize, i + 2);
            while k < b.len() && depth > 0 {
                if b[k..].starts_with(b"/*") {
                    depth += 1;
                    k += 2;
                } else if b[k..].starts_with(b"*/") {
                    depth -= 1;
                    k += 2;
                } else {
                    k += 1;
                }
            }
            Some(k)
        }
        (b'"', _) => {
            let mut k = i + 1;
            while k < b.len() && b[k] != b'"' {
                k += if b[k] == b'\\' { 2 } else { 1 };
            }
            Some(k + 1)
        }
        (b'r', Some(b'"' | b'#')) if i == 0 || !is_ident(b[i - 1]) => {
            let hashes = b[i + 1..].iter().take_while(|&&c| c == b'#').count();
            if at(i + 1 + hashes) != Some(b'"') {
                return None;
            }
            let mut close = vec![b'"'];
            close.extend(std::iter::repeat_n(b'#', hashes));
            let body = i + 2 + hashes;
            Some(
                b[body..]
                    .windows(close.len())
                    .position(|w| w == close.as_slice())
                    .map_or(b.len(), |p| body + p + close.len()),
            )
        }
        // A char literal; `'a` alone is a lifetime.
        (b'\'', Some(b'\\')) => Some(
            b[i + 2..]
                .iter()
                .position(|&c| c == b'\'')
                .map_or(b.len(), |p| i + 3 + p),
        ),
        (b'\'', Some(_)) => {
            let ch = std::str::from_utf8(&b[i + 1..])
                .ok()
                .and_then(|s| s.chars().next())
                .map_or(1, char::len_utf8);
            (at(i + 1 + ch) == Some(b'\'')).then_some(i + 2 + ch)
        }
        _ => None,
    }
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// The end of the `#[cfg(test)] mod ..` item starting at `start`, or `None`
/// when the attribute is on another item, which stays.
fn test_module_end(b: &[u8], start: usize) -> Option<usize> {
    let ws = |mut k: usize| {
        while b.get(k).is_some_and(u8::is_ascii_whitespace) {
            k += 1;
        }
        k
    };
    let mut k = ws(start + b"#[cfg(test)]".len());
    // Further attributes.
    while b[k..].starts_with(b"#[") {
        let mut depth = 0usize;
        while k < b.len() {
            match b[k] {
                b'[' => depth += 1,
                b']' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            k += 1;
        }
        k = ws(k + 1);
    }
    if b[k..].starts_with(b"pub") {
        k += 3;
        if b.get(k) == Some(&b'(') {
            k += b[k..].iter().position(|&c| c == b')')? + 1;
        }
        k = ws(k);
    }
    if !b[k..].starts_with(b"mod") || b.get(k + 3).is_some_and(|&c| is_ident(c)) {
        return None;
    }
    k = ws(k + 3);
    while b.get(k).is_some_and(|&c| is_ident(c)) {
        k += 1;
    }
    k = ws(k);
    match b.get(k)? {
        b';' => Some(k + 1),
        b'{' => {
            let mut depth = 0usize;
            while k < b.len() {
                if let Some(next) = skip_literal(b, k) {
                    k = next;
                    continue;
                }
                match b[k] {
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(k + 1);
                        }
                    }
                    _ => {}
                }
                k += 1;
            }
            Some(b.len())
        }
        _ => None,
    }
}

/// `src` without its `#[cfg(test)] mod` items, inline or declared.
#[must_use]
pub(crate) fn production(src: &str) -> String {
    let b = src.as_bytes();
    let (mut out, mut i, mut kept) = (String::with_capacity(src.len()), 0usize, 0usize);
    while i < b.len() {
        if let Some(next) = skip_literal(b, i) {
            i = next;
            continue;
        }
        if b[i..].starts_with(b"#[cfg(test)]") {
            if let Some(end) = test_module_end(b, i) {
                out.push_str(&src[kept..i]);
                kept = end;
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&src[kept.min(src.len())..]);
    out
}

/// The module paths (`testing`, `plugin/file_ops/tests`) that `src` at
/// `file` declares as `#[cfg(test)] mod name;`.
fn declared_test_modules(file: &str, src: &str) -> Vec<String> {
    let dir = match file.rsplit_once('/') {
        Some((dir, "mod.rs")) => dir.to_owned(),
        None if file == "lib.rs" || file == "main.rs" => String::new(),
        _ => file.trim_end_matches(".rs").to_owned(),
    };
    let b = src.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if let Some(next) = skip_literal(b, i) {
            i = next;
            continue;
        }
        if b[i..].starts_with(b"#[cfg(test)]") {
            if let Some(end) = test_module_end(b, i) {
                if b[end - 1] == b';' {
                    let decl = &src[i..end - 1];
                    let name = decl
                        .rsplit(|c: char| c.is_whitespace())
                        .next()
                        .unwrap_or("");
                    found.push(if dir.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{dir}/{name}")
                    });
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    found
}

/// Every production file under `src/` as `(path from src, production
/// source)`. A file is a test module when its module, or a module above it,
/// is declared under `#[cfg(test)]`.
#[must_use]
pub(crate) fn crate_production_sources() -> Vec<(String, String)> {
    fn visit(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).expect("read src") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                visit(&path, root, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let name = path.strip_prefix(root).expect("under src");
                let name = name.to_string_lossy().replace('\\', "/");
                out.push((name, std::fs::read_to_string(&path).expect("read file")));
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    visit(&root, &root, &mut files);
    let test_modules: HashSet<String> = files
        .iter()
        .flat_map(|(name, src)| declared_test_modules(name, src))
        .collect();
    let is_test = |name: &str| {
        let module = name.trim_end_matches(".rs").trim_end_matches("/mod");
        let mut path = String::new();
        module.split('/').any(|part| {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            test_modules.contains(&path)
        })
    };
    files
        .into_iter()
        .filter(|(name, _)| !is_test(name))
        .map(|(name, src)| {
            let src = production(&src);
            (name, src)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_after_a_test_module_is_production() {
        let src = "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn t() { let s = \"}\"; let c = '}'; }\n}\nfn b() {}\n";
        assert_eq!(production(src), "fn a() {}\n\nfn b() {}\n");
    }

    #[test]
    fn a_test_only_item_other_than_a_module_stays() {
        let src = "#[cfg(test)]\nfn helper() {}\n";
        assert_eq!(production(src), src);
    }

    #[test]
    fn declared_test_modules_are_found_with_their_path() {
        let src = "#[cfg(test)]\nmod tests;\n#[cfg(test)]\n#[allow(dead_code)]\npub(crate) mod mock;\nmod real;\n";
        assert_eq!(
            declared_test_modules("plugin/file_ops.rs", src),
            ["plugin/file_ops/tests", "plugin/file_ops/mock"]
        );
        assert_eq!(
            declared_test_modules("lib.rs", "#[cfg(test)]\nmod testing;\n"),
            ["testing"]
        );
    }

    #[test]
    fn the_test_modules_are_left_out() {
        let names: Vec<String> = crate_production_sources()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert!(names.iter().any(|n| n == "lib.rs"));
        assert!(!names.iter().any(|n| n.starts_with("testing/")));
        assert!(!names.iter().any(|n| n == "plugin/file_ops/tests.rs"));
    }
}
