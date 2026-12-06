//! Once-per-project notices to users who had GodotVim before: panel keys
//! are opt-in, and panel keys in the script editor are now Vim mappings.

use godot::classes::editor_toaster::Severity;
use godot::classes::{EditorInterface, ProjectSettings};
use godot::prelude::*;

use super::GodotVimCore;
use crate::actions::bind::EditorKey;
use crate::settings::notices;
use crate::settings::registration::{
    EDITOR_NAV_NOTICE, NOTICE_PENDING, NOTICE_STATE, PANEL_PRESET_NOTICE,
};

const TOAST: &str = "GodotVim: panel keys are now off by default. See Output for how to keep them.";

const EDITOR_NAV_TOAST: &str =
    "GodotVim: panel keys in the script editor are now Vim mappings. See Output.";

fn editor_nav_text(keys: &[EditorKey]) -> String {
    let list: Vec<String> = keys
        .iter()
        .map(|key| format!("{} runs {}", key.lhs.to_vim_notation(), key.action))
        .collect();
    let first = keys
        .first()
        .map_or_else(|| "<C-h>".into(), |key| key.lhs.to_vim_notation());
    format!(
        "GodotVim: in the script editor, panel keys now go through Vim. Typed in Normal \
         mode, each runs its action as a Vim mapping: {}. A count typed before the key is \
         used up, a macro records the key and replays Vim's own, and a Normal-mode mapping \
         of your own that starts with the key wins. :panelmap lists them; \
         \"panelunmap panel {first}\" takes the key back for Vim and Godot. Visual, \
         Operator-pending, Insert and the other modes are unchanged.",
        list.join(", ")
    )
}

/// Whether the script editor notice is shown after this load: the ledger
/// owes it, this project has not shown it, and the load gave the editor at
/// least one panel key as a mapping.
const fn editor_nav_notice_due(pending: bool, shown_here: bool, installed: usize) -> bool {
    pending && !shown_here && installed > 0
}

fn panel_preset_text(config_path: &str) -> String {
    format!(
        "GodotVim: panel keys are now off by default (Ctrl+H/J/K/L between docks, \
         and Vim keys such as j and k inside docks). To keep them in this project, \
         add the line \"panelmap preset\" to {config_path}, or tick \"Panel keys\" \
         in the Mapping Dialog. The opt-in is per project: a vimrc in res:// or \
         user:// applies to one project only. To opt in for every project, set \
         Config File Path (Editor Settings > Plugins > GodotVim > Mapping), which \
         replaces a project's res://.godot-vimrc."
    )
}

/// Whether this project is shown the notice now: the ledger owes it, this
/// project has not shown it, and the config file has no live preset line.
/// Judged on the file's text rather than the loaded config, so a session
/// spent disabled, which never sources the config, decides the same way.
fn panel_notice_due(pending: bool, shown_here: bool, config_text: Option<&str>) -> bool {
    pending
        && !shown_here
        && !config_text.is_some_and(crate::config::panelmap::has_live_preset_line)
}

impl GodotVimCore {
    /// Runs in `enter_tree` whether GodotVim is enabled or not.
    pub(super) fn show_panel_preset_notice(&mut self) {
        if notices::started_to_export() {
            return;
        }
        let pending = notices::get(PANEL_PRESET_NOTICE, NOTICE_STATE)
            .is_some_and(|state| state.to_string() == NOTICE_PENDING);
        if !pending {
            return;
        }
        let project = ProjectSettings::singleton()
            .globalize_path("res://")
            .to_string();
        let shown_here = notices::get(PANEL_PRESET_NOTICE, &project)
            .is_some_and(|shown| shown.try_to::<bool>().unwrap_or(false));
        let config = self.resolve_config_path();
        let text = crate::config::writer::read_file(&config.path);
        if !panel_notice_due(pending, shown_here, text.as_deref()) {
            return;
        }
        godot_warn!("{}", panel_preset_text(&config.path));
        if let Some(mut toaster) = EditorInterface::singleton().get_editor_toaster() {
            toaster
                .push_toast_ex(TOAST)
                .severity(Severity::WARNING)
                .done();
        }
        notices::set(PANEL_PRESET_NOTICE, &project, &true.to_variant());
    }

    /// Runs after each load of the active config. A load that gave the
    /// editor no key leaves the question open for a later one.
    pub(super) fn show_editor_nav_notice(&mut self, installed: &[EditorKey]) {
        if self.editor_nav_notice_done || installed.is_empty() || notices::started_to_export() {
            return;
        }
        let pending = notices::get(EDITOR_NAV_NOTICE, NOTICE_STATE)
            .is_some_and(|state| state.to_string() == NOTICE_PENDING);
        let project = ProjectSettings::singleton()
            .globalize_path("res://")
            .to_string();
        let shown_here = notices::get(EDITOR_NAV_NOTICE, &project)
            .is_some_and(|shown| shown.try_to::<bool>().unwrap_or(false));
        self.editor_nav_notice_done = true;
        if !editor_nav_notice_due(pending, shown_here, installed.len()) {
            return;
        }
        godot_warn!("{}", editor_nav_text(installed));
        if let Some(mut toaster) = EditorInterface::singleton().get_editor_toaster() {
            toaster
                .push_toast_ex(EDITOR_NAV_TOAST)
                .severity(Severity::WARNING)
                .done();
        }
        notices::set(EDITOR_NAV_NOTICE, &project, &true.to_variant());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vim_core::keymap::KeyEvent;

    fn preset_keys() -> Vec<EditorKey> {
        [
            ('h', "godotvim.focus.left"),
            ('j', "godotvim.focus.down"),
            ('k', "godotvim.focus.up"),
            ('l', "godotvim.focus.right"),
        ]
        .into_iter()
        .map(|(c, action)| EditorKey {
            lhs: KeyEvent::ctrl(c),
            action,
        })
        .collect()
    }

    #[test]
    fn the_editor_nav_notice_is_owed_once_and_only_when_a_key_moved() {
        assert!(editor_nav_notice_due(true, false, 4));
        // This project showed it already.
        assert!(!editor_nav_notice_due(true, true, 4));
        // A fresh install, or settings already at revision 3.
        assert!(!editor_nav_notice_due(false, false, 4));
        // Zero config, or every panel key covered by the user's own mapping:
        // nothing moved.
        assert!(!editor_nav_notice_due(true, false, 0));
    }

    #[test]
    fn the_editor_nav_text_names_every_key_and_the_way_back() {
        let text = editor_nav_text(&preset_keys());
        for needle in [
            "<C-h> runs godotvim.focus.left",
            "<C-j> runs godotvim.focus.down",
            "<C-k> runs godotvim.focus.up",
            "<C-l> runs godotvim.focus.right",
            ":panelmap",
            "\"panelunmap panel <C-h>\"",
            "Typed in Normal mode",
            "Visual, Operator-pending, Insert",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        assert!(!text.contains('\u{2014}'), "{text}");
    }

    const WITH_LINE: &str = "set so=5\npanelmap preset\n";
    const WITHOUT_LINE: &str = "set so=5\n\" panelmap preset\n";

    #[test]
    fn an_existing_user_without_the_line_is_told_once_per_project() {
        assert!(panel_notice_due(true, false, Some(WITHOUT_LINE)));
        assert!(panel_notice_due(true, false, None));
        // This project already showed it.
        assert!(!panel_notice_due(true, true, Some(WITHOUT_LINE)));
    }

    #[test]
    fn nothing_is_owed_without_a_pending_ledger_entry() {
        // At revision 2 already, or a fresh install: registration wrote no
        // `pending` (`registration::panel_notice_due`).
        assert!(!panel_notice_due(false, false, Some(WITHOUT_LINE)));
        assert!(!panel_notice_due(false, false, None));
    }

    #[test]
    fn a_live_preset_line_needs_no_notice() {
        assert!(!panel_notice_due(true, false, Some(WITH_LINE)));
        assert!(!panel_notice_due(
            true,
            false,
            Some("set so=5 | panelmap preset")
        ));
    }

    #[test]
    fn a_session_spent_disabled_with_a_live_preset_line_gets_no_notice() {
        // A disabled session never sources the config, so no binding index
        // says the preset is on; the file's text alone decides.
        assert!(!panel_notice_due(
            true,
            false,
            Some("  :panelmap   preset\t")
        ));
    }

    #[test]
    fn the_text_names_the_line_the_checkbox_the_scope_and_config_file_path() {
        let text = panel_preset_text("user://.godot-vimrc");
        for needle in [
            "\"panelmap preset\" to user://.godot-vimrc",
            "\"Panel keys\" in the Mapping Dialog",
            "per project",
            "Config File Path",
            "replaces a project's res://.godot-vimrc",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
    }
}
