//! Config file path resolution.
//!
//! Resolves the active `.godot-vimrc` config file path using a two-tier
//! lookup: project-level (`res://`) overrides user-level (`user://`), unless
//! Project Vimrc is Disabled.

use godot::classes::FileAccess;
use godot::prelude::*;

use crate::settings::ProjectVimrc;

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
    /// `user://.godot-vimrc` because Project Vimrc is Disabled and a
    /// `res://.godot-vimrc` exists.
    UserOverDisabledProject,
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
            Origin::UserOverDisabledProject => {
                "this project only; res://.godot-vimrc is skipped: Project Vimrc is Disabled"
            }
        };
        format!("{} ({who})", self.path)
    }
}

/// Resolve the active config file path.
///
/// Priority: explicit EditorSettings override > `res://.godot-vimrc` > `user://.godot-vimrc`.
/// Under Project Vimrc Disabled the project file is skipped, so the user's
/// own file is read instead of nothing.
pub(crate) fn resolve(setting_override: &str, project_vimrc: ProjectVimrc) -> ResolvedConfig {
    let project_exists =
        setting_override.is_empty() && FileAccess::file_exists(&GString::from(PROJECT_PATH));
    let resolved = choose(setting_override, project_vimrc, project_exists);
    log::debug!(
        "config::resolve: path='{}' origin={:?}",
        resolved.path,
        resolved.origin
    );
    resolved
}

fn choose(
    setting_override: &str,
    project_vimrc: ProjectVimrc,
    project_exists: bool,
) -> ResolvedConfig {
    let (path, origin) = if !setting_override.is_empty() {
        // User-configured override is treated as trusted (they chose the path).
        (setting_override, Origin::Setting)
    } else if !project_exists {
        (USER_PATH, Origin::User)
    } else if project_vimrc == ProjectVimrc::Disabled {
        (USER_PATH, Origin::UserOverDisabledProject)
    } else {
        (PROJECT_PATH, Origin::Project)
    };
    ResolvedConfig {
        path: path.to_owned(),
        origin,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::policy::Tier;

    const ALL: [ProjectVimrc; 3] = [
        ProjectVimrc::Disabled,
        ProjectVimrc::Sandbox,
        ProjectVimrc::Trusted,
    ];

    #[test]
    fn the_scope_line_names_the_file_and_who_it_affects() {
        for (setting, project_vimrc, project_exists, scope) in [
            (
                "",
                ProjectVimrc::Sandbox,
                false,
                "user://.godot-vimrc (this project only)",
            ),
            (
                "",
                ProjectVimrc::Sandbox,
                true,
                "res://.godot-vimrc (shared with your team)",
            ),
            (
                "",
                ProjectVimrc::Trusted,
                true,
                "res://.godot-vimrc (shared with your team)",
            ),
            (
                "/home/me/godot.vim",
                ProjectVimrc::Sandbox,
                true,
                "/home/me/godot.vim (Config File Path, every project)",
            ),
            (
                "",
                ProjectVimrc::Disabled,
                false,
                "user://.godot-vimrc (this project only)",
            ),
            (
                "",
                ProjectVimrc::Disabled,
                true,
                "user://.godot-vimrc (this project only; res://.godot-vimrc is skipped: \
                 Project Vimrc is Disabled)",
            ),
        ] {
            assert_eq!(
                choose(setting, project_vimrc, project_exists).scope(),
                scope
            );
        }
    }

    #[test]
    fn config_file_path_wins_and_is_never_project_level() {
        for project_vimrc in ALL {
            let resolved = choose("res://.godot-vimrc", project_vimrc, true);
            assert_eq!(resolved.origin, Origin::Setting);
            assert!(!resolved.is_project_level());
            assert_eq!(
                Tier::of_file(resolved.is_project_level(), project_vimrc),
                Some(Tier::Trusted)
            );
        }
    }

    #[test]
    fn disabled_reads_the_users_own_file_instead_of_nothing() {
        let resolved = choose("", ProjectVimrc::Disabled, true);
        assert_eq!(resolved.path, USER_PATH);
        assert_eq!(resolved.origin, Origin::UserOverDisabledProject);
        // `load_vimrc` reads the active file only when it has a tier.
        assert_eq!(
            Tier::of_file(resolved.is_project_level(), ProjectVimrc::Disabled),
            Some(Tier::Trusted)
        );
        // The Mapping Dialog opens and writes the active file, and says so.
        assert!(resolved.scope().starts_with("user://.godot-vimrc ("));
    }

    #[test]
    fn sandbox_and_trusted_still_prefer_the_project_file() {
        for project_vimrc in [ProjectVimrc::Sandbox, ProjectVimrc::Trusted] {
            let resolved = choose("", project_vimrc, true);
            assert_eq!(resolved.path, PROJECT_PATH);
            assert!(resolved.is_project_level());
        }
        for project_vimrc in ALL {
            assert_eq!(choose("", project_vimrc, false).origin, Origin::User);
        }
    }
}
