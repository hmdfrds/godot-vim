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
