//! The notice ledger: `godot_vim_notices.cfg` in Godot's editor config
//! directory, one section per notice id.
//!
//! Not an Editor Setting, and not project metadata: from Godot 4.6
//! `set_project_metadata` is written only at editor exit or Save All, so a
//! crash would repeat a notice. Every [`set`] loads, sets and saves at once.

use godot::classes::{ConfigFile, EditorInterface, Os};
use godot::global::Error;
use godot::prelude::*;

const FILE_NAME: &str = "godot_vim_notices.cfg";

fn path() -> Option<GString> {
    let paths = EditorInterface::singleton().get_editor_paths()?;
    Some(GString::from(&format!(
        "{}/{FILE_NAME}",
        paths.get_config_dir()
    )))
}

/// The value at `section`/`key`, or `None` when the file or the key is
/// missing.
pub(crate) fn get(section: &str, key: &str) -> Option<Variant> {
    let path = path()?;
    let mut file = ConfigFile::new_gd();
    if file.load(&path) != Error::OK {
        return None;
    }
    file.has_section_key(section, key)
        .then(|| file.get_value(section, key))
}

/// Write `value` at `section`/`key` and save the file. Whether it was saved.
pub(crate) fn set(section: &str, key: &str, value: &Variant) -> bool {
    let Some(path) = path() else {
        return false;
    };
    let mut file = ConfigFile::new_gd();
    // A missing file starts empty; any other load error would drop the
    // other notices' entries on save, so it is not written over.
    let loaded = file.load(&path);
    if loaded != Error::OK && loaded != Error::ERR_FILE_NOT_FOUND {
        log::warn!("notices: cannot read {path}: {loaded:?}");
        return false;
    }
    file.set_value(section, key, value);
    let saved = file.save(&path);
    if saved != Error::OK {
        log::warn!("notices: cannot write {path}: {saved:?}");
        return false;
    }
    true
}

/// The list at `section`/`key`, empty when absent.
pub(crate) fn get_list(section: &str, key: &str) -> Vec<String> {
    get(section, key)
        .and_then(|v| v.try_to::<PackedStringArray>().ok())
        .map(|list| list.as_slice().iter().map(GString::to_string).collect())
        .unwrap_or_default()
}

/// Add `items` to the list at `section`/`key`, keeping what another editor
/// may have added since it was read. Whether it was saved.
pub(crate) fn add_to_list(section: &str, key: &str, items: &[String]) -> bool {
    let list = merged(get_list(section, key), items);
    let packed: PackedStringArray = list.iter().map(GString::from).collect();
    set(section, key, &packed.to_variant())
}

fn merged(mut stored: Vec<String>, items: &[String]) -> Vec<String> {
    stored.extend(items.iter().cloned());
    stored.sort();
    stored.dedup();
    stored
}

/// Notices a key handler raises, once per project each.
///
/// A key handler only reads the ledger (once per section) and checks this
/// set; the writes wait for [`take_unsaved`](Self::take_unsaved), called
/// deferred. Two presses in one frame see the set, not the file.
#[derive(Debug, Default)]
pub(crate) struct KeyNotices {
    shown: std::collections::HashMap<&'static str, std::collections::HashSet<String>>,
    unsaved: Vec<(&'static str, String)>,
}

impl KeyNotices {
    /// Whether `id` is shown for the first time in this project. `stored`
    /// reads the ledger the first time `section` is asked about.
    pub(crate) fn first(
        &mut self,
        section: &'static str,
        id: &str,
        stored: impl FnOnce() -> Vec<String>,
    ) -> bool {
        let shown = self
            .shown
            .entry(section)
            .or_insert_with(|| stored().into_iter().collect());
        if !shown.insert(id.to_owned()) {
            return false;
        }
        self.unsaved.push((section, id.to_owned()));
        true
    }

    /// The ids shown since the last call, by section.
    pub(crate) fn take_unsaved(&mut self) -> Vec<(&'static str, Vec<String>)> {
        let mut by_section: Vec<(&'static str, Vec<String>)> = Vec::new();
        for (section, id) in self.unsaved.drain(..) {
            match by_section.iter_mut().find(|(s, _)| *s == section) {
                Some((_, ids)) => ids.push(id),
                None => by_section.push((section, vec![id])),
            }
        }
        by_section
    }
}

/// Whether the editor was started only to export, so nobody reads its
/// Output: such a run must not use up a once-only notice. `--import`
/// cannot be told apart: Godot keeps it out of the arguments it reports
/// (`main.cpp`, the `--import` branch of `Main::setup`).
pub(crate) fn is_export_run(args: &[String]) -> bool {
    args.iter().any(|arg| arg.starts_with("--export-"))
}

/// [`is_export_run`] on this editor's command line.
pub(crate) fn started_to_export() -> bool {
    let args: Vec<String> = Os::singleton()
        .get_cmdline_args()
        .as_slice()
        .iter()
        .map(GString::to_string)
        .collect();
    is_export_run(&args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_notice_is_first_once_and_reads_the_ledger_once() {
        let mut notices = KeyNotices::default();
        let mut reads = 0;
        let mut stored = || {
            reads += 1;
            vec!["<C-k>:vim".to_owned()]
        };
        assert!(!notices.first("contested_key", "<C-k>:vim", &mut stored));
        assert!(notices.first("contested_key", "<C-o>:vim", &mut stored));
        // The same frame's second press, before any write.
        assert!(!notices.first("contested_key", "<C-o>:vim", &mut stored));
        assert!(notices.first("contested_key", "<C-o>:godot", &mut stored));
        assert_eq!(reads, 1);
        assert_eq!(
            notices.take_unsaved(),
            [(
                "contested_key",
                vec!["<C-o>:vim".to_owned(), "<C-o>:godot".to_owned()]
            )]
        );
        assert!(notices.take_unsaved().is_empty());
        assert!(!notices.first("contested_key", "<C-o>:vim", || unreachable!()));
    }

    #[test]
    fn a_flush_keeps_what_the_ledger_already_holds() {
        assert_eq!(
            merged(vec!["b".into(), "a".into()], &["c".into(), "a".into()]),
            ["a", "b", "c"]
        );
    }

    #[test]
    fn an_export_run_does_not_use_up_a_notice() {
        let args = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(is_export_run(&args(&[
            "--headless",
            "--export-release",
            "Linux"
        ])));
        assert!(is_export_run(&args(&["--export-debug", "Linux", "out"])));
        assert!(is_export_run(&args(&["--export-pack", "Linux", "out.pck"])));
        assert!(!is_export_run(&args(&[
            "--headless",
            "--editor",
            "--path",
            "p"
        ])));
        assert!(!is_export_run(&args(&["-e"])));
    }
}
