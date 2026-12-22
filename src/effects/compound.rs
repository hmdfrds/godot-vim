//! Actions the effect dispatch layer returns because they need
//! controller-level Godot access (window navigation).

/// Window navigation action produced by `Ctrl-W` window commands.
///
/// The controller handles these with Godot scene tree access
/// (via `navigation::window`) after dispatch completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowNavAction {
    MoveLeft,
    MoveRight,
    MoveUp,
    MoveDown,
    CycleNext,
    CyclePrev,
    CloseTab,
}

/// Actions that cannot be completed inline during dispatch.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CompoundAction {
    /// Window navigation requiring Godot scene tree access.
    WindowNav { action: WindowNavAction },
}
