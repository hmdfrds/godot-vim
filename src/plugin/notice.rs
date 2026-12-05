//! The notice that panel keys are now opt-in, shown once per project to
//! users who had GodotVim before.

use godot::classes::editor_toaster::Severity;
use godot::classes::{EditorInterface, ProjectSettings};
use godot::prelude::*;

use super::GodotVimCore;
use crate::settings::notices;
use crate::settings::registration::{NOTICE_PENDING, NOTICE_STATE, PANEL_PRESET_NOTICE};

const TOAST: &str = "GodotVim: panel keys are now off by default. See Output for how to keep them.";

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
}

#[cfg(test)]
mod tests {
    use super::*;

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
