//! Config file path resolution.
//!
//! Resolves the active `.godot-vimrc` config file path using a two-tier
//! lookup: project-level (`res://`) overrides user-level (`user://`).

use godot::classes::FileAccess;
use godot::prelude::*;

const PROJECT_PATH: &str = "res://.godot-vimrc";
const USER_PATH: &str = "user://.godot-vimrc";

/// Where the active config path came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// Config File Path, an Editor Setting: every project.
    Setting,
    /// `res://.godot-vimrc`: shared through the project.
    Project,
    /// `user://.godot-vimrc`: this project's user data, this user only.
    User,
}

/// Resolved config path and provenance. A project-level file drives the
/// sandbox policy: project-level configs are untrusted by default.
#[derive(Debug)]
pub(crate) struct ResolvedConfig {
    pub(crate) path: String,
    pub(crate) origin: Origin,
}

impl ResolvedConfig {
    pub(crate) fn is_project_level(&self) -> bool {
        self.origin == Origin::Project
    }

    /// The file and who it affects, as the Mapping Dialog shows it.
    pub(crate) fn scope(&self) -> String {
        let who = match self.origin {
            Origin::Setting => "Config File Path, every project",
            Origin::Project => "shared with your team",
            Origin::User => "this project only",
        };
        format!("{} ({who})", self.path)
    }
}

/// Resolve the active config file path.
///
/// Priority: explicit EditorSettings override > `res://.godot-vimrc` > `user://.godot-vimrc`.
pub(crate) fn resolve(setting_override: &str) -> ResolvedConfig {
    let project_exists =
        setting_override.is_empty() && FileAccess::file_exists(&GString::from(PROJECT_PATH));
    let resolved = choose(setting_override, project_exists);
    log::debug!(
        "config::resolve: path='{}' origin={:?}",
        resolved.path,
        resolved.origin
    );
    resolved
}

fn choose(setting_override: &str, project_exists: bool) -> ResolvedConfig {
    let (path, origin) = if !setting_override.is_empty() {
        // User-configured override is treated as trusted (they chose the path).
        (setting_override, Origin::Setting)
    } else if project_exists {
        (PROJECT_PATH, Origin::Project)
    } else {
        (USER_PATH, Origin::User)
    };
    ResolvedConfig {
        path: path.to_owned(),
        origin,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scope_line_names_the_file_and_who_it_affects() {
        for (setting, project_exists, scope) in [
            ("", false, "user://.godot-vimrc (this project only)"),
            ("", true, "res://.godot-vimrc (shared with your team)"),
            (
                "/home/me/godot.vim",
                true,
                "/home/me/godot.vim (Config File Path, every project)",
            ),
        ] {
            assert_eq!(choose(setting, project_exists).scope(), scope);
        }
    }

    #[test]
    fn config_file_path_wins_and_is_never_project_level() {
        let resolved = choose("res://.godot-vimrc", true);
        assert_eq!(resolved.origin, Origin::Setting);
        assert!(!resolved.is_project_level());
        assert!(choose("", true).is_project_level());
        assert!(!choose("", false).is_project_level());
    }
}
