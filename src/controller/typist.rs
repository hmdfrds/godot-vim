//! Who types Insert mode: Godot (host typing), or the engine with Godot's
//! rules, as 1.x did. `:vimdebug engineinsert` and the hidden Editor Setting
//! `plugins/GodotVim/debug/engine_insert` choose; the choice applies at the
//! next Insert entry, never inside one.

use vim_core::execution::{HostCapability, VimSession};

use super::sync::SyncHost;

/// The two sources of the choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TypistSwitch {
    /// The hidden setting: the engine types Insert.
    pub(crate) stored: bool,
    /// `:vimdebug engineinsert on|off`, which wins for the editor run once set.
    pub(crate) session: Option<bool>,
}

impl TypistSwitch {
    #[must_use]
    pub(crate) fn engine_insert(self) -> bool {
        self.session.unwrap_or(self.stored)
    }

    /// `:vimdebug engineinsert` with no argument.
    #[must_use]
    pub(crate) fn describe(self) -> String {
        let word = |on: bool| if on { "on" } else { "off" };
        let session = self.session.map_or("unset", word);
        format!(
            "engineinsert {} (session: {session}; setting {}: {}, stored per Godot minor)",
            word(self.engine_insert()),
            crate::settings::ENGINE_INSERT,
            word(self.stored)
        )
    }
}

/// `:vimdebug engineinsert [on|off]`, the part after `engineinsert`: the
/// message for the status bar, or the error.
pub(crate) fn command(state: &mut crate::state::ShellState, arg: &str) -> Result<String, String> {
    let on = match arg.trim() {
        "" => return Ok(state.typist().describe()),
        "on" => true,
        "off" => false,
        other => return Err(format!("E474: Invalid argument: {other}")),
    };
    state.typist_mut().session = Some(on);
    Ok(if on {
        "engineinsert on: the engine types Insert from the next Insert entry".to_owned()
    } else {
        "engineinsert off: Godot types Insert from the next Insert entry".to_owned()
    })
}

/// The `engineinsert` argument of a `:vimdebug` command line, if it is one.
pub(crate) fn command_arg(cmd: &str) -> Option<&str> {
    let rest = cmd.trim().strip_prefix("vimdebug")?.trim_start();
    let arg = rest.strip_prefix("engineinsert")?;
    (arg.is_empty() || arg.starts_with(' ')).then_some(arg)
}

/// Outside an Insert session: not in an insert-like mode, and not in the
/// Normal command of an Insert `<C-o>`, which returns to the same session.
fn outside_insert<H: SyncHost>(session: &VimSession<H>) -> bool {
    let engine = session.engine();
    let mode = engine.mode();
    !(mode.is_insert() || mode.is_replace()) && engine.state().return_to().is_none()
}

/// Set the engine's typist from the switch while no Insert session is open.
/// With host typing the host's capability decides, so a host without it is
/// never given it.
pub(crate) fn apply<H: SyncHost>(session: &mut VimSession<H>) {
    if !outside_insert(session) {
        return;
    }
    let engine_insert = session.host_mut().shell_state().typist().engine_insert();
    let caps = session.host().capabilities().with_implications();
    let native = caps.has(HostCapability::NativeInsert) && !engine_insert;
    let host_typing = caps.has(HostCapability::HostTyping) && !engine_insert;
    let engine = session.engine_mut();
    if engine.native_insert() != native || engine.host_typing() != host_typing {
        log::debug!("typist: native_insert {native}, host_typing {host_typing}");
        engine.set_native_insert(native);
        engine.set_host_typing(host_typing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_value_wins_once_set() {
        let mut switch = TypistSwitch {
            stored: true,
            session: None,
        };
        assert!(switch.engine_insert());
        switch.session = Some(false);
        assert!(!switch.engine_insert());
        switch.stored = false;
        switch.session = Some(true);
        assert!(switch.engine_insert());
    }

    #[test]
    fn describe_names_both_sources() {
        let switch = TypistSwitch {
            stored: true,
            session: Some(false),
        };
        assert_eq!(
            switch.describe(),
            "engineinsert off (session: off; setting plugins/GodotVim/debug/engine_insert: on, \
             stored per Godot minor)"
        );
    }
}
