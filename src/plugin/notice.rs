//! Once-per-project notices to users who had GodotVim before: panel keys
//! are opt-in, and panel keys in the script editor are now Vim mappings.
//! The key notices a routed key earns, once per project, and the list of
//! keys an upgrade gave to Godot and what became of a stored debug setting,
//! once per Godot minor.

use godot::classes::editor_toaster::Severity;
use godot::classes::{EditorInterface, ProjectSettings};
use godot::prelude::*;
use vim_core::keymap::KeyEvent;
use vim_core::primitives::Mode;

use super::GodotVimCore;
use crate::actions::bind::EditorKey;
use crate::config::path::{Origin, ResolvedConfig};
use crate::config::policy::Tier;
use crate::controller::bindings::{Bindings, Combo};
use crate::controller::route::{GodotFacts, KeyNotice};
use crate::settings::notices;
use crate::settings::registration::{
    minor_notice_keys, EDITOR_NAV_NOTICE, ENGINE_INSERT_REMOVED_NOTICE, GODOT_UNDO_STORED_NOTICE,
    INSERT_ROUTING_NOTICE, NOTICE_PENDING, NOTICE_STATE, PANEL_PRESET_NOTICE,
};
use crate::settings::{ProjectVimrc, ENGINE_INSERT, GODOT_UNDO};

/// Ledger section of the contested-key notice: per project, the keys and
/// the side each went to (`<C-o>:vim`).
pub(crate) const CONTESTED_NOTICE: &str = "contested_key";
/// Ledger section of the redundant Passthrough Keys notice: per project,
/// the entries and modes (`<C-s>:Normal`).
pub(crate) const PASSTHROUGH_NOTICE: &str = "passthrough_redundant";

const PASSTHROUGH_PLACE: &str = "Passthrough Keys (Editor Settings > Plugins > Godot Vim > Input)";

const SANDBOX_NOTE: &str = "A sethandler line cannot help here: this project reads \
                            res://.godot-vimrc, and Project Vimrc (Editor Settings > Plugins > \
                            Godot Vim > Security) is Sandbox, which drops sethandler lines. Set \
                            it to Trusted to allow them, or to Disabled to read \
                            user://.godot-vimrc instead.";

/// Where a `sethandler` line the notices advise would be read: only one
/// vimrc is read (`config::path::resolve`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum SethandlerFile {
    /// The vimrc read, as the user knows it.
    Read(String),
    /// The project vimrc is read, and its Sandbox drops `sethandler`.
    Sandboxed,
}

impl SethandlerFile {
    fn of(config: &ResolvedConfig, project_vimrc: ProjectVimrc) -> Self {
        if Tier::of_file(config.is_project_level(), project_vimrc) == Some(Tier::Sandbox) {
            return Self::Sandboxed;
        }
        Self::Read(match config.origin {
            Origin::Setting => format!("{} (Config File Path)", config.path),
            Origin::Project | Origin::User | Origin::UserOverDisabledProject => config.path.clone(),
        })
    }

    /// `put "<line>" in <file>, or `, or nothing when the line is dropped.
    fn put(&self, line: &str) -> String {
        match self {
            Self::Read(file) => format!("put \"{line}\" in {file}, or "),
            Self::Sandboxed => String::new(),
        }
    }

    fn note(&self) -> String {
        match self {
            Self::Read(_) => String::new(),
            Self::Sandboxed => format!(" {SANDBOX_NOTE}"),
        }
    }
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Normal => "Normal",
        Mode::Insert => "Insert",
        Mode::Replace | Mode::VirtualReplace => "Replace",
        Mode::Visual(_) => "Visual",
        Mode::Select(_) => "Select",
        Mode::OperatorPending(_) => "Operator-pending",
        Mode::CommandLine => "Command-line",
        _ => "the current",
    }
}

/// The contested-key notice. It leads with Passthrough Keys, the hand-over
/// a project vimrc's Sandbox cannot strip.
fn contested_text(
    key: &str,
    mode: Mode,
    shortcut: &str,
    to_vim: bool,
    file: &SethandlerFile,
) -> String {
    let mode = mode_name(mode);
    let note = file.note();
    if to_vim {
        let put = file.put(&format!("sethandler {key} a:host"));
        format!(
            "GodotVim: {key} is a Vim key and a Godot shortcut: {shortcut}. In {mode} mode it \
             went to Vim, because Vim Keys Priority is on. To give it to Godot, add {key} to \
             {PASSTHROUGH_PLACE}, or {put}turn Vim Keys Priority off for every such key.{note}"
        )
    } else {
        let put = file.put(&format!("sethandler {key} a:vim"));
        format!(
            "GodotVim: {key} is a Vim key and a Godot shortcut: {shortcut}. In {mode} mode it \
             went to Godot, because Vim Keys Priority is off. To keep it for Vim, {put}turn \
             Vim Keys Priority on.{note}"
        )
    }
}

fn redundant_text(key: &str, mode: Mode) -> String {
    let mode = mode_name(mode);
    format!(
        "GodotVim: {key} is in Passthrough Keys, but in {mode} mode Godot gets it without \
         the entry. The entry still applies in the other modes; remove it if you added it \
         only for {mode} mode."
    )
}

/// One line of the upgrade list.
fn upgrade_line(key: &str, name: &str) -> String {
    format!("  {key}: {name}")
}

fn upgrade_text(lines: &[String], file: &SethandlerFile) -> String {
    format!(
        "GodotVim 2.0: these Vim keys now go to Godot in the script editor, because a \
         shortcut you set in Editor Settings > Shortcuts binds them:\n{}\nTo keep one for \
         Vim, {}take it out of the shortcut.{} This list is shown once per Godot version.",
        lines.join("\n"),
        file.put("sethandler <key> a:vim"),
        file.note()
    )
}

const UPGRADE_TOAST: &str = "GodotVim 2.0: some Vim keys now go to Godot. See Output.";

const SWITCH_TOAST: &str = "GodotVim 2.1: a debug setting you stored has changed. See Output.";

fn engine_insert_removed_text() -> String {
    format!(
        "GodotVim 2.1: Insert typing now always goes through Godot. {ENGINE_INSERT}, which your \
         Editor Settings hold, is no longer read, and its :vimdebug command is gone. If Godot's \
         undo goes wrong, \":vimdebug godotundo off\" is the switch to try. This is shown once \
         per Godot version."
    )
}

fn godot_undo_stored_text() -> String {
    format!(
        "GodotVim 2.1: Godot's undo and redo now move Vim's undo history by default. \
         {GODOT_UNDO}, which your Editor Settings hold as \"off\" or \"shadow\", keeps the 2.0 \
         handling. \":vimdebug godotundo on\" tries the new one until you close the editor; \
         to keep it, set the setting to \"on\". This is shown once per Godot version."
    )
}

/// The stored debug settings' notices still to show, given the ledger's
/// flags at (section, key).
fn switch_notices_due(
    (pending_key, shown_key): &(String, String),
    flag: impl Fn(&str, &str) -> bool,
) -> Vec<&'static str> {
    [ENGINE_INSERT_REMOVED_NOTICE, GODOT_UNDO_STORED_NOTICE]
        .into_iter()
        .filter(|section| minor_notice_due(flag(section, pending_key), flag(section, shown_key)))
        .collect()
}

fn minor_flag(section: &str, key: &str) -> bool {
    notices::get(section, key).is_some_and(|v| v.try_to::<bool>().unwrap_or(false))
}

/// Whether this minor owes a notice kept per minor: registration marked it
/// pending and it was not shown on this minor yet.
const fn minor_notice_due(pending: bool, shown: bool) -> bool {
    pending && !shown
}

/// The upgrade list's lines: each user-assigned key `moved` says the
/// shortcut alone takes from the engine.
fn upgrade_lines(
    bindings: &Bindings,
    mut moved: impl FnMut(KeyEvent, GodotFacts) -> bool,
) -> Vec<String> {
    bindings
        .user_bindings()
        .into_iter()
        .filter_map(|(combo, name)| {
            let key = combo.key_event()?;
            let typed = [combo; 2];
            let godot = GodotFacts {
                user_assigned: true,
                godot_binds: true,
                user_typing: false,
                typing_binds: false,
                text_action: false,
                shortcut: bindings.shortcut_binds(&typed),
            };
            moved(key, godot).then(|| upgrade_line(key.to_vim_notation().as_ref(), name))
        })
        .collect()
}

fn project_path() -> String {
    ProjectSettings::singleton()
        .globalize_path("res://")
        .to_string()
}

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
         Config File Path (Editor Settings > Plugins > Godot Vim > Mapping), which \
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

    /// The notice the key just routed earned, printed the first time this
    /// project sees it. The ledger write is deferred: a key handler never
    /// saves the file.
    pub(super) fn note_key_notice(
        &mut self,
        (key, mode, notice): (KeyEvent, Mode, KeyNotice),
        typed: &[Combo; 2],
    ) {
        if notices::started_to_export() {
            return;
        }
        let key = key.to_vim_notation().to_string();
        let (section, id, text) = match notice {
            KeyNotice::Contested { to_vim } => {
                let shortcut = self
                    .godot_keys
                    .as_ref()
                    .and_then(|keys| keys.shortcut_name(typed))
                    .unwrap_or("unnamed")
                    .to_owned();
                let side = if to_vim { "vim" } else { "godot" };
                (
                    CONTESTED_NOTICE,
                    format!("{key}:{side}"),
                    contested_text(&key, mode, &shortcut, to_vim, &self.sethandler_file()),
                )
            }
            KeyNotice::RedundantPassthrough => (
                PASSTHROUGH_NOTICE,
                format!("{key}:{}", mode_name(mode)),
                redundant_text(&key, mode),
            ),
        };
        if !self
            .key_notices
            .first(section, &id, || notices::get_list(section, &project_path()))
        {
            return;
        }
        godot_print!("{text}");
        self.queue_notice_flush();
    }

    fn sethandler_file(&self) -> SethandlerFile {
        SethandlerFile::of(&self.resolve_config_path(), self.project_vimrc())
    }

    fn queue_notice_flush(&mut self) {
        if !self.key_notice_flush_queued {
            self.key_notice_flush_queued = true;
            self.base_mut().call_deferred("flush_key_notices", &[]);
        }
    }

    pub(super) fn write_key_notices(&mut self) {
        self.key_notice_flush_queued = false;
        let minor = std::mem::take(&mut self.minor_notices_unsaved);
        if !minor.is_empty() {
            let (_, shown_key) = minor_notice_keys();
            for section in minor {
                notices::set(section, &shown_key, &true.to_variant());
            }
        }
        let unsaved = self.key_notices.take_unsaved();
        if unsaved.is_empty() {
            return;
        }
        let project = project_path();
        for (section, ids) in unsaved {
            notices::add_to_list(section, &project, &ids);
        }
    }

    /// At a key typed in the attached editor: the keys the user's
    /// shortcuts now give to Godot, once per Godot minor after an upgrade
    /// from 1.x. Waits for a key with the engine at rest in Normal mode. Not
    /// at attach: an `--import` run attaches to the reopened script, types
    /// no key, and Godot keeps `--import` out of the arguments it reports.
    /// The ledger write is deferred, as the key notices' is.
    pub(super) fn show_upgrade_list(&mut self) {
        if self.upgrade_list_done || notices::started_to_export() {
            return;
        }
        let (pending_key, shown_key) = minor_notice_keys();
        let flag = |key: &str| minor_flag(INSERT_ROUTING_NOTICE, key);
        if !minor_notice_due(flag(&pending_key), flag(&shown_key)) {
            self.upgrade_list_done = true;
            return;
        }
        let Some(controller) = &self.controller else {
            return;
        };
        let bindings = self
            .godot_keys
            .get_or_insert_with(crate::controller::bindings::read);
        let mut at_rest = true;
        let lines = upgrade_lines(bindings, |key, godot| {
            controller.moved_by_shortcut(key, godot).unwrap_or_else(|| {
                at_rest = false;
                false
            })
        });
        if !at_rest {
            return;
        }
        self.upgrade_list_done = true;
        if !lines.is_empty() {
            godot_warn!("{}", upgrade_text(&lines, &self.sethandler_file()));
            if let Some(mut toaster) = EditorInterface::singleton().get_editor_toaster() {
                toaster
                    .push_toast_ex(UPGRADE_TOAST)
                    .severity(Severity::WARNING)
                    .done();
            }
        }
        self.minor_notices_unsaved.push(INSERT_ROUTING_NOTICE);
        self.queue_notice_flush();
    }

    /// What became of a debug setting the user stored, once per Godot minor.
    /// At a key, with a deferred write, as
    /// [`show_upgrade_list`](Self::show_upgrade_list) is.
    pub(super) fn show_stored_switch_notices(&mut self) {
        if self.switch_notices_done || notices::started_to_export() {
            return;
        }
        self.switch_notices_done = true;
        let due = switch_notices_due(&minor_notice_keys(), minor_flag);
        if due.is_empty() {
            return;
        }
        for &section in &due {
            let text = if section == ENGINE_INSERT_REMOVED_NOTICE {
                engine_insert_removed_text()
            } else {
                godot_undo_stored_text()
            };
            godot_warn!("{text}");
        }
        if let Some(mut toaster) = EditorInterface::singleton().get_editor_toaster() {
            toaster
                .push_toast_ex(SWITCH_TOAST)
                .severity(Severity::WARNING)
                .done();
        }
        self.minor_notices_unsaved.extend(due);
        self.queue_notice_flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::undo_route::GodotUndoMode;
    use crate::settings::registration::{
        minor_notice_keys_for, stored_switch_notices, SETTINGS_REVISION,
    };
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

    fn config(path: &str, origin: Origin) -> ResolvedConfig {
        ResolvedConfig {
            path: path.to_owned(),
            origin,
        }
    }

    fn user_file() -> SethandlerFile {
        SethandlerFile::of(
            &config("user://.godot-vimrc", Origin::User),
            ProjectVimrc::Sandbox,
        )
    }

    #[test]
    fn the_contested_notice_leads_with_passthrough_keys_and_points_to_user_vimrc() {
        let text = contested_text(
            "<C-o>",
            Mode::Normal,
            "\"Open Scene...\" (editor/open_scene)",
            true,
            &user_file(),
        );
        let passthrough = text.find("Passthrough Keys").expect(&text);
        let sethandler = text.find("\"sethandler <C-o> a:host\"").expect(&text);
        assert!(passthrough < sethandler, "{text}");
        for needle in [
            "<C-o> is a Vim key and a Godot shortcut: \"Open Scene...\" (editor/open_scene). In",
            "In Normal mode it went to Vim",
            "in user://.godot-vimrc, or turn Vim Keys Priority off",
            "(Editor Settings > Plugins > Godot Vim > Input)",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        let back = contested_text("<C-o>", Mode::Insert, "Open Scene...", false, &user_file());
        for needle in [
            "In Insert mode it went to Godot",
            "\"sethandler <C-o> a:vim\"",
        ] {
            assert!(back.contains(needle), "{needle}: {back}");
        }
        for t in [&text, &back, &redundant_text("<C-s>", Mode::Normal)] {
            assert!(!t.contains('\u{2014}'), "{t}");
        }
    }

    #[test]
    fn the_upgrade_list_names_the_moved_keys() {
        use crate::controller::bindings::{ActionRead, ShortcutRead};
        let combo = |code: godot::global::Key| {
            Combo::new(code.ord().into(), false, true, false, false, false)
        };
        let shortcuts = [ShortcutRead {
            name: "script_text_editor/toggle_comment".into(),
            label: "Toggle Comment".into(),
            events: vec![combo(godot::global::Key::K), combo(godot::global::Key::J)],
            original: Some(vec![combo(godot::global::Key::K)]),
        }];
        let actions = [ActionRead {
            name: "ui_text_select_all".into(),
            events: [
                godot::global::Key::A,
                godot::global::Key::B,
                godot::global::Key::X,
            ]
            .map(combo)
            .into(),
            added: vec![combo(godot::global::Key::B), combo(godot::global::Key::X)],
        }];
        let bindings = Bindings::build(&shortcuts, None, &actions, &[]);
        let mut asked = Vec::new();
        let lines = upgrade_lines(&bindings, |key, godot| {
            assert!(godot.user_assigned);
            asked.push(key);
            key != KeyEvent::ctrl('x')
        });
        assert_eq!(
            lines,
            [
                "  <C-j>: \"Toggle Comment\" (script_text_editor/toggle_comment)",
                "  <C-b>: ui_text_select_all",
            ]
        );
        assert_eq!(asked.len(), 3);
        let text = upgrade_text(&lines, &user_file());
        assert!(text.contains("once per Godot version"), "{text}");
        assert!(
            text.contains("\"sethandler <key> a:vim\" in user://.godot-vimrc"),
            "{text}"
        );
    }

    /// Only one vimrc is read: the notices name it, and say when its
    /// Sandbox would drop the line they advise.
    #[test]
    fn the_notices_name_the_vimrc_that_is_read() {
        let read = |path: &str, origin, project_vimrc| {
            SethandlerFile::of(&config(path, origin), project_vimrc)
        };
        let user = "user://.godot-vimrc";
        let project = "res://.godot-vimrc";
        for (file, named) in [
            (read(user, Origin::User, ProjectVimrc::Sandbox), user),
            (
                read(
                    user,
                    Origin::UserOverDisabledProject,
                    ProjectVimrc::Disabled,
                ),
                user,
            ),
            (
                read("/home/me/godot.vim", Origin::Setting, ProjectVimrc::Sandbox),
                "/home/me/godot.vim (Config File Path)",
            ),
            (
                read(project, Origin::Project, ProjectVimrc::Trusted),
                project,
            ),
        ] {
            assert_eq!(file, SethandlerFile::Read(named.to_owned()));
            let texts = [
                contested_text("<C-o>", Mode::Normal, "Open Scene...", true, &file),
                contested_text("<C-o>", Mode::Normal, "Open Scene...", false, &file),
                upgrade_text(&["  <C-a>: x".to_owned()], &file),
            ];
            for (text, line) in texts.iter().zip(["a:host", "a:vim", "a:vim"]) {
                assert!(
                    text.contains(&format!("{line}\" in {named}, or ")),
                    "{text}"
                );
                assert!(!text.contains("Sandbox"), "{text}");
            }
        }

        let sandboxed = read(project, Origin::Project, ProjectVimrc::Sandbox);
        assert_eq!(sandboxed, SethandlerFile::Sandboxed);
        let give = contested_text("<C-o>", Mode::Normal, "Open Scene...", true, &sandboxed);
        let keep = contested_text("<C-o>", Mode::Normal, "Open Scene...", false, &sandboxed);
        let list = upgrade_text(&["  <C-a>: x".to_owned()], &sandboxed);
        assert!(give.contains("add <C-o> to Passthrough Keys (Editor Settings > Plugins > Godot Vim > Input), or turn Vim Keys Priority off"), "{give}");
        assert!(
            keep.contains("To keep it for Vim, turn Vim Keys Priority on."),
            "{keep}"
        );
        assert!(
            list.contains("To keep one for Vim, take it out of the shortcut."),
            "{list}"
        );
        for text in [&give, &keep, &list] {
            assert!(!text.contains("put \"sethandler"), "{text}");
            for needle in [
                "this project reads res://.godot-vimrc",
                "Project Vimrc (Editor Settings > Plugins > Godot Vim > Security) is Sandbox",
                "Set it to Trusted",
            ] {
                assert!(text.contains(needle), "{needle}: {text}");
            }
        }
    }

    /// An `--import` run attaches but types no key: the list waits for a
    /// key, and its ledger write for the deferred flush.
    #[test]
    fn the_upgrade_list_is_shown_at_a_key_not_at_attach() {
        let production = |src: &'static str| {
            src.split_once("\n#[cfg(test)]\nmod ")
                .map_or(src, |(head, _)| head)
        };
        let input = production(include_str!("input.rs"));
        let route = &input[input
            .find("fn route_editor_key(")
            .expect("route_editor_key")..];
        let route = &route[..route.find("\n    }\n").expect("end")];
        let shown = route
            .find("self.show_upgrade_list();")
            .expect("called per key");
        assert!(shown < route.find("controller.process_cycle(").expect("the pass"));
        assert!(route.contains("self.show_stored_switch_notices();"));
        let attach = production(include_str!("attach.rs"));
        let own = production(include_str!("notice.rs"));
        for name in ["show_upgrade_list", "show_stored_switch_notices"] {
            assert!(!attach.contains(name));
            let show = &own[own.find(&format!("fn {name}(")).expect(name)..];
            let show = &show[..show.find("\n    }\n").expect("end")];
            assert!(!show.contains("notices::set("), "{show}");
        }
    }

    /// What one user's config dir holds: the ledger all Godot minors share,
    /// and each minor's stored revision.
    #[derive(Default)]
    struct Profile {
        ledger: std::collections::HashSet<(String, String)>,
        revisions: std::collections::HashMap<String, i64>,
    }

    impl Profile {
        /// An editor start on `minor` and a key typed: the notices shown.
        fn start(
            &mut self,
            minor: &str,
            engine_insert: bool,
            godot_undo: &str,
        ) -> Vec<&'static str> {
            let keys = minor_notice_keys_for(minor);
            // 2.0 left every minor at revision 3.
            let revision = self.revisions.entry(minor.to_owned()).or_insert(3);
            for section in
                stored_switch_notices(*revision, engine_insert, GodotUndoMode::parse(godot_undo))
            {
                self.ledger.insert((section.to_owned(), keys.0.clone()));
            }
            *revision = SETTINGS_REVISION;
            let due = switch_notices_due(&keys, |section, key| {
                self.ledger.contains(&(section.to_owned(), key.to_owned()))
            });
            for &section in &due {
                self.ledger.insert((section.to_owned(), keys.1.clone()));
            }
            due
        }
    }

    #[test]
    fn a_stored_engine_insert_is_answered_once_per_minor() {
        let mut user = Profile::default();
        assert_eq!(user.start("4.6", true, ""), [ENGINE_INSERT_REMOVED_NOTICE]);
        assert!(user.start("4.6", true, "").is_empty(), "a second start");
        assert_eq!(user.start("4.7", true, ""), [ENGINE_INSERT_REMOVED_NOTICE]);
        assert!(user.start("4.7", true, "").is_empty());
        // Stored false, or absent.
        assert!(user.start("4.8", false, "").is_empty());
    }

    #[test]
    fn a_stored_godot_undo_that_keeps_the_old_handling_is_named_once() {
        for word in ["off", "shadow"] {
            let mut user = Profile::default();
            assert_eq!(user.start("4.6", false, word), [GODOT_UNDO_STORED_NOTICE]);
            assert!(user.start("4.6", false, word).is_empty(), "{word}");
        }
        for word in ["on", "", "other"] {
            assert!(Profile::default().start("4.6", false, word).is_empty());
        }
        assert_eq!(
            Profile::default().start("4.6", true, "shadow"),
            [ENGINE_INSERT_REMOVED_NOTICE, GODOT_UNDO_STORED_NOTICE]
        );
    }

    #[test]
    fn the_stored_switch_texts_name_the_setting_and_the_undo_switch() {
        let removed = engine_insert_removed_text();
        for needle in [
            "Insert typing now always goes through Godot",
            "plugins/GodotVim/debug/engine_insert",
            "no longer read",
            "\":vimdebug godotundo off\"",
        ] {
            assert!(removed.contains(needle), "{needle}: {removed}");
        }
        let undo = godot_undo_stored_text();
        for needle in [
            "move Vim's undo history by default",
            "plugins/GodotVim/debug/godot_undo",
            "keeps the 2.0 handling",
        ] {
            assert!(undo.contains(needle), "{needle}: {undo}");
        }
    }

    #[test]
    fn the_upgrade_list_is_owed_once_per_minor() {
        assert!(minor_notice_due(true, false));
        assert!(!minor_notice_due(true, true));
        assert!(!minor_notice_due(false, false), "a fresh install");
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
