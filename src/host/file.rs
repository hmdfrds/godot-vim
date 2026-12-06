//! File I/O host request handlers: `:w`, `:q`, `:wq`, `:e`, `:r`.
//!
//! All editor-facing handlers accept `impl EditorHost` for testability without
//! a running Godot instance. `handle_read_file` is standalone (no editor needed).
//!
//! Godot paths (`res://`, `user://`) are routed through `ResourceSaver`/`FileAccess`;
//! external filesystem paths use `std::fs` directly. Security: the `FileAccessScope`
//! policy restricts which path types are permitted, and symlink writes require `:w!`.

use vim_core::execution::{HostRequestId, HostResult};
use vim_core::VimString;

use super::editor_host::{EditorHost, TabFile};
use super::error::HostError;
use super::{host_failure, host_success};
use crate::settings::FileAccessScope;
use crate::types::ForceOverride;

const MAX_READ_FILE_SIZE: usize = 10 * 1024 * 1024; // 10 MB

/// Validate that a path is a well-formed Godot virtual path (`res://` or `user://`).
///
/// Security-critical: rejects path traversal (`..`), self-references (`.`),
/// URL-encoded sequences (`%`), backslash separators, and null bytes. Any of
/// these could escape the virtual filesystem sandbox when Godot resolves the path.
pub(super) fn is_godot_path(path: &str) -> bool {
    let virtual_path = if let Some(rest) = path.strip_prefix("res://") {
        rest
    } else if let Some(rest) = path.strip_prefix("user://") {
        rest
    } else {
        return false;
    };
    if virtual_path.contains('%') || virtual_path.contains('\\') || virtual_path.contains('\0') {
        return false;
    }
    !virtual_path
        .split('/')
        .any(|segment| segment == ".." || segment == ".")
}

/// Enforce file access scope: `ProjectOnly` restricts to `res://`/`user://` paths.
pub(crate) fn validate_path_scope(path: &str, scope: FileAccessScope) -> Result<(), HostError> {
    if scope == FileAccessScope::Unrestricted {
        return Ok(());
    }
    if is_godot_path(path) {
        return Ok(());
    }
    Err(HostError::CantOpenFile {
        path: VimString::from(path),
        detail: Some(VimString::from(
            "Access denied — path is outside the project. \
             Set security/file_access_scope to Unrestricted in Editor Settings to allow.",
        )),
    })
}

/// Pre-read size check for filesystem paths (not Godot virtual paths, which
/// are checked via `FileAccess::get_length()` in `EditorHost::read_file`).
pub(super) fn check_fs_file_size(path: &str) -> Result<(), HostError> {
    match std::fs::metadata(path) {
        Ok(meta) => {
            let size = usize::try_from(meta.len()).unwrap_or(usize::MAX);
            if size > MAX_READ_FILE_SIZE {
                Err(HostError::CantOpenFile {
                    path: VimString::from(path),
                    detail: Some(VimString::from(format!(
                        "File too large (>10MB): {} bytes",
                        size
                    ))),
                })
            } else {
                Ok(())
            }
        }
        // Metadata failure is fine — let the subsequent read produce the real error.
        Err(_) => Ok(()),
    }
}

/// `:w[!] [path]`
///
/// Two write paths depending on the target:
/// - **Godot paths** (`res://`, `user://`): saved via `ResourceSaver`. The `!`
///   flag has no effect (Godot's resource system has no readonly protection).
/// - **External filesystem paths**: saved via `std::fs::write`. Symlink writes
///   are blocked without `!` (symlink attack prevention). The `!` flag does NOT
///   override filesystem permissions (would need platform-specific logic).
pub(super) fn handle_write_file(
    id: HostRequestId,
    editor: &mut impl EditorHost,
    path: Option<&str>,
    force: ForceOverride,
    scope: FileAccessScope,
) -> HostResult {
    log::debug!(
        "file::write: path={} force={}",
        path.unwrap_or("<none>"),
        force.is_force()
    );
    if let Some(p) = path {
        if p.is_empty() {
            return host_failure(id, "E32: No file name");
        }
        if let Err(e) = validate_path_scope(p, scope) {
            return host_failure(id, e.to_string());
        }
        if !is_godot_path(p) {
            // Symlink attack prevention: symlink_metadata (lstat) does NOT follow
            // the link, making is_symlink() reliable. `:w!` overrides this check.
            if let Ok(meta) = std::fs::symlink_metadata(p) {
                if meta.file_type().is_symlink() && !force.is_force() {
                    let err = HostError::SymlinkWrite {
                        path: VimString::from(p),
                    };
                    return host_failure(id, err.to_string());
                }
            }
            let text = editor.get_text();
            log::info!(
                "file::write_external: path={} force={}",
                p,
                force.is_force()
            );
            return match std::fs::write(p, &text) {
                Ok(()) => {
                    let line_count = text.lines().count();
                    let byte_count = text.len();
                    HostResult::Success {
                        id,
                        message: Some(VimString::from(format!(
                            "\"{}\" {}L, {}B written",
                            p, line_count, byte_count
                        ))),
                    }
                }
                Err(e) => {
                    let err = HostError::WriteFailed {
                        path: VimString::from(p),
                        detail: Some(VimString::from(e.to_string())),
                    };
                    if force.is_force() {
                        log::warn!(
                            "file::write_external: force flag set but permission override \
                             is not supported for external paths; path={} err={e}",
                            p
                        );
                        host_failure(
                            id,
                            format!(
                                "{} \
                                 (force-write cannot override filesystem permissions for \
                                 external paths; use a Godot res:// path to benefit from :w!)",
                                err
                            ),
                        )
                    } else {
                        host_failure(id, err.to_string())
                    }
                }
            };
        }
    }

    // Capture text before saving for accurate line/byte counts in the status message.
    let text_for_counts = editor.get_text();
    match editor.save_script(path) {
        Ok(saved_path) => {
            let line_count = text_for_counts.lines().count();
            let byte_count = text_for_counts.len();
            HostResult::Success {
                id,
                message: Some(VimString::from(format!(
                    "\"{}\" {}L, {}B written",
                    saved_path, line_count, byte_count
                ))),
            }
        }
        Err(e) => host_failure(id, e.to_string()),
    }
}

/// A request that runs from the plugin's file-op queue instead of inside
/// the key: Godot's own Save, Save All or Close, or a tab switch kept in
/// order behind them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileStep {
    /// `:w`, `:w!`, `:w %`, `:save`
    Save,
    /// `:up[date]`: Save only when Godot says the tab is unsaved.
    Update,
    /// `:q`, `:tabclose`, `:bd`, `:qa`, `:close`, `<C-w>c`, `<C-w>q`
    Close,
    /// `:q!`, `:tabclose!`, `:bd!`, `:qa!`: the file's text back into the
    /// tab's resource, then Close.
    Discard,
    /// `:x`, `ZZ`, `:wq`, `:wqa`: Save when unsaved, then Close.
    SaveThenClose,
    /// `:wa`
    SaveAll,
    /// `:saveall`: `EditorInterface.save_all_scenes`.
    SaveScenes,
    /// `:savescene`: `EditorInterface.save_scene`.
    SaveScene,
    /// `:e!` on the tab's own file.
    Reload,
    /// A request that changes the visible tab.
    Switch,
}

/// A deferred file request, as the host hands it to the queue.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FileRequest {
    /// `None` for `:close` and `<C-w>c`, which vim-core answers itself.
    pub(crate) request: Option<HostRequestId>,
    pub(crate) step: FileStep,
    /// The editor attached when the request was made.
    pub(crate) editor: godot::obj::InstanceId,
    /// Its version then, to tell later edits of the same command.
    pub(crate) version: u32,
    /// A tab switch comes before it: it acts on the tab attached when it
    /// runs, not on `editor`.
    pub(crate) retarget: bool,
    pub(crate) scope: FileAccessScope,
    /// The switch request itself, for [`FileStep::Switch`].
    pub(crate) switch: Option<Box<vim_core::execution::HostRequest>>,
}

/// The queued step for `request`. `names_own` tells whether a path names
/// the attached tab's own file. Every other request is answered inside the
/// key as before; so is `:e` without `!` on the tab's own file.
pub(crate) fn file_step(
    request: &vim_core::execution::HostRequest,
    names_own: impl Fn(&str) -> bool,
) -> Option<FileStep> {
    use vim_core::execution::HostRequest as R;
    match request {
        R::WriteFile { path: None, .. } => Some(FileStep::Save),
        R::WriteFile { path: Some(p), .. } if names_own(p) => Some(FileStep::Save),
        R::UpdateFile { path: None, .. } => Some(FileStep::Update),
        R::UpdateFile { path: Some(p), .. } if names_own(p) => Some(FileStep::Update),
        R::CustomExCommand { command, .. } => match command.trim() {
            "save" => Some(FileStep::Save),
            "saveall" => Some(FileStep::SaveScenes),
            "savescene" => Some(FileStep::SaveScene),
            _ => None,
        },
        R::Quit { force: false, .. }
        | R::TabClose { force: false, .. }
        | R::QuitAll { force: false, .. }
        | R::CloseBuffer { force: false, .. } => Some(FileStep::Close),
        R::Quit { force: true, .. }
        | R::TabClose { force: true, .. }
        | R::QuitAll { force: true, .. }
        | R::CloseBuffer { force: true, .. } => Some(FileStep::Discard),
        R::WriteQuit { .. } | R::WriteQuitAll { .. } => Some(FileStep::SaveThenClose),
        R::WriteAll { .. } => Some(FileStep::SaveAll),
        R::SwitchBuffer { .. }
        | R::BufferNext { .. }
        | R::BufferPrev { .. }
        | R::BufferFirst { .. }
        | R::BufferLast { .. }
        | R::TabNext { .. }
        | R::TabPrev { .. }
        | R::JumpToBuffer { .. }
        | R::JumpToGlobalMark { .. } => Some(FileStep::Switch),
        R::TabNew { path: Some(p), .. } if !names_own(p) => Some(FileStep::Switch),
        R::EditFile { path, .. } if !names_own(path) => Some(FileStep::Switch),
        R::EditFile { force: true, .. } => Some(FileStep::Reload),
        _ => None,
    }
}

/// Whether `path`, as typed, names the file `own`: `%`, or the same path
/// once both are written as `res://` paths.
pub(crate) fn names_own(path: &str, own: Option<&str>, project_root: &str) -> bool {
    let path = path.trim();
    path == "%"
        || own.is_some_and(|own| {
            normalize_path(path, project_root) == normalize_path(own, project_root)
        })
}

/// `path` with `.` and `..` resolved, backslashes as slashes, and a path in
/// `project_root` or relative to it written from `res://`.
fn normalize_path(path: &str, project_root: &str) -> String {
    fn collapse(path: &str) -> String {
        let mut parts: Vec<&str> = Vec::new();
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                p => parts.push(p),
            }
        }
        parts.join("/")
    }
    let path = path.replace('\\', "/");
    for scheme in ["res://", "user://"] {
        if let Some(rest) = path.strip_prefix(scheme) {
            return format!("{scheme}{}", collapse(rest));
        }
    }
    let root = project_root.replace('\\', "/");
    let absolute = path.starts_with('/') || path.get(1..3) == Some(":/");
    if absolute {
        let path = format!("/{}", collapse(&path));
        let root = format!("/{}/", collapse(&root));
        return match path.strip_prefix(&root) {
            Some(rest) if root != "//" => format!("res://{rest}"),
            _ => path,
        };
    }
    format!("res://{}", collapse(&path))
}

/// What the host knows when a file request comes.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct StepFacts {
    /// Version differs from the saved version.
    pub(crate) modified: bool,
    /// The script editor's current script, with no file yet.
    pub(crate) unnamed_script: bool,
    /// A queued or running file op targets this editor.
    pub(crate) pending: bool,
    /// Any file op is queued or running.
    pub(crate) any_pending: bool,
    /// A tab switch comes first, so the facts above describe another tab.
    pub(crate) retarget: bool,
}

/// What the host does with a file request.
#[derive(Debug)]
pub(crate) enum Disposition {
    /// Answer it now with this error, so it aborts a mapping as in Vim.
    Refuse(HostError),
    /// Queue it.
    Defer,
    /// Run it inside the key, as before: a tab switch with nothing queued.
    Inline,
}

/// E37 waits for the Close to run whenever an op is pending for the
/// editor: that op may be the save that makes `:q` valid. A tab switch or a
/// discard is queued only behind other ops, so `:w | bn` saves before it
/// switches and `:w | q!` before it discards, as Vim runs a `|` line in
/// order.
pub(crate) fn disposition(step: FileStep, facts: StepFacts) -> Disposition {
    match step {
        FileStep::Switch if facts.any_pending => Disposition::Defer,
        FileStep::Switch => Disposition::Inline,
        _ if facts.retarget => Disposition::Defer,
        FileStep::Discard if facts.any_pending => Disposition::Defer,
        FileStep::Discard => Disposition::Inline,
        FileStep::Save if facts.unnamed_script => Disposition::Refuse(HostError::NoFileName),
        FileStep::Update | FileStep::SaveThenClose if facts.unnamed_script && facts.modified => {
            Disposition::Refuse(HostError::NoFileName)
        }
        FileStep::Close if facts.modified && !facts.pending => {
            Disposition::Refuse(HostError::UnsavedChanges)
        }
        _ => Disposition::Defer,
    }
}

/// `:q[!]`
///
/// Godot keeps an open script's edits in its Script resource and shows them
/// again when the file is reopened, so `:q!` puts the file's text back into
/// the Script before closing. Changes it cannot undo that way are refused,
/// never reported as discarded.
pub(super) fn handle_quit(
    id: HostRequestId,
    editor: &mut impl EditorHost,
    force: ForceOverride,
) -> HostResult {
    log::debug!("file::quit: force={}", force.is_force());
    if force.is_force() {
        if let Err(e) = editor.can_close().and_then(|()| discard_changes(editor)) {
            return host_failure(id, e.to_string());
        }
    } else if editor.is_modified() {
        return host_failure(id, "E37: No write since last change (add ! to override)");
    }

    match editor.close_tab() {
        Ok(()) => host_success(id),
        Err(e) => host_failure(id, e.to_string()),
    }
}

/// Puts the disk text back into the resource that holds the tab's edits (a
/// Script, a Shader; a text file has none) and tags the buffer saved, so
/// Godot closes it without asking. A clean buffer with no file of its own
/// has nothing to discard.
pub(crate) fn discard_changes(editor: &mut impl EditorHost) -> Result<(), HostError> {
    match editor.tab_file() {
        TabFile::Script(path) => {
            let text = editor.read_file(&path)?;
            editor.update_script_source(&text);
        }
        TabFile::Shader(path) => {
            // The open shader editor copies its own text back into the
            // Shader whenever the Shader changes (`text_shader_editor.cpp`
            // `apply_shaders` on `script_changed`), so the buffer goes first.
            let text = editor.read_file(&path)?;
            editor.set_text(&text);
            editor.update_shader_code(&path, &text)?;
        }
        TabFile::Text(_) => {}
        _ if !editor.is_modified() => return Ok(()),
        TabFile::BuiltIn => return Err(HostError::BuiltInDiscard),
        TabFile::Unknown => return Err(HostError::NoDiscard),
    }
    editor.tag_saved_version();
    Ok(())
}

/// Puts the buffer's own `text` into the resource that holds the tab's
/// edits, as [`discard_changes`] puts the disk text: the Script, the
/// Shader, nothing for a text file. Godot copies editor text into the
/// Script only on its idle validate (`script_text_editor.cpp`
/// `_validate_script`), and closing a clean tab saves nothing.
pub(crate) fn write_resource(editor: &mut impl EditorHost, text: &str) {
    match editor.tab_file() {
        // A built-in script is still the attached CodeEdit's Script.
        TabFile::Script(_) | TabFile::BuiltIn => editor.update_script_source(text),
        TabFile::Shader(path) => {
            if let Err(e) = editor.update_shader_code(&path, text) {
                log::debug!("file::write_resource: {e}");
            }
        }
        TabFile::Text(_) | TabFile::Unknown => {}
    }
}

/// `:e!`: the disk text into the buffer, with `set_text` (one undoable
/// operation while Godot keeps its history), and into the resource that
/// holds the tab's edits, tagged saved. Returns the path and the text, line
/// endings as the buffer holds them.
pub(crate) fn reload(editor: &mut impl EditorHost) -> Result<(String, String), HostError> {
    let file = editor.tab_file();
    let path = match &file {
        TabFile::Script(path) | TabFile::Shader(path) | TabFile::Text(path) => path.clone(),
        TabFile::BuiltIn => return Err(HostError::BuiltInDiscard),
        TabFile::Unknown => return Err(HostError::NoFileName),
    };
    let text = editor.read_file(&path)?.replace("\r\n", "\n");
    // The buffer first: an open shader editor copies its text back into a
    // Shader that changes under it.
    editor.set_text(&text);
    match file {
        TabFile::Script(_) => editor.update_script_source(&text),
        TabFile::Shader(_) => editor.update_shader_code(&path, &text)?,
        _ => {}
    }
    editor.tag_saved_version();
    editor.notify_name_changed();
    log::debug!("file::reload: {path}");
    Ok((path, text))
}

/// Vim's file message: `"path" 3L, 42B`.
pub(crate) fn file_info(path: &str, text: &str) -> String {
    format!("\"{}\" {}L, {}B", path, text.lines().count(), text.len())
}

/// Godot's `Resource::is_built_in` for a path that is not empty.
pub(crate) fn is_built_in(path: &str) -> bool {
    path.contains("::") || path.starts_with("local://")
}

/// `:e [path]`
pub(super) fn handle_edit_file(
    id: HostRequestId,
    editor: &mut impl EditorHost,
    path: &str,
    force: ForceOverride,
    scope: FileAccessScope,
) -> HostResult {
    log::debug!("file::edit: path={} force={}", path, force.is_force());
    if let Err(e) = validate_path_scope(path, scope) {
        return host_failure(id, e.to_string());
    }
    let current_path = editor.current_script_path();
    let is_same_file = current_path.as_deref() == Some(path);

    if is_same_file {
        if force.is_force() {
            match reload(editor) {
                Ok((path, text)) => HostResult::Success {
                    id,
                    message: Some(VimString::from(file_info(&path, &text))),
                },
                Err(e) => host_failure(id, e.to_string()),
            }
        } else {
            let text = editor.get_text();
            let line_count = text.lines().count();
            let byte_count = text.len();
            HostResult::Success {
                id,
                message: Some(VimString::from(format!(
                    "\"{}\" {}L, {}B",
                    path, line_count, byte_count
                ))),
            }
        }
    } else if !force.is_force() && editor.is_modified() {
        host_failure(id, "E37: No write since last change (add ! to override)")
    } else {
        match editor.open_script(path) {
            Ok(()) => host_success(id),
            Err(e) => host_failure(id, e.to_string()),
        }
    }
}

/// `:r [path]` — read file contents into the buffer after a given line.
///
/// No `EditorHost` needed: returns file text as `HostResult::Data`, and the
/// engine handles the buffer insertion. Routes through Godot `FileAccess` for
/// virtual paths and `std::fs` for filesystem paths.
pub(super) fn handle_read_file(
    id: HostRequestId,
    path: &str,
    after_line: Option<u32>,
    scope: FileAccessScope,
) -> HostResult {
    log::debug!("file::read: path={}", path);
    if let Err(e) = validate_path_scope(path, scope) {
        return host_failure(id, e.to_string());
    }
    let result = if is_godot_path(path) {
        read_via_godot(path)
    } else {
        check_fs_file_size(path).and_then(|_| {
            std::fs::read_to_string(path).map_err(|e| HostError::CantOpenFile {
                path: VimString::from(path),
                detail: Some(VimString::from(e.to_string())),
            })
        })
    };

    match result {
        Ok(data) => HostResult::Data {
            id,
            data: VimString::from(data),
            offset: after_line.map(|l| l as usize), // u32→usize: always safe
        },
        Err(e) => host_failure(id, e.to_string()),
    }
}

fn read_via_godot(path: &str) -> Result<String, HostError> {
    use godot::classes::file_access::ModeFlags;
    use godot::classes::FileAccess;
    use godot::prelude::*;

    let file = FileAccess::open(&GString::from(path), ModeFlags::READ).ok_or_else(|| {
        HostError::CantOpenFile {
            path: VimString::from(path),
            detail: None,
        }
    })?;
    let length = usize::try_from(file.get_length()).unwrap_or(usize::MAX);
    if length > MAX_READ_FILE_SIZE {
        return Err(HostError::CantOpenFile {
            path: VimString::from(path),
            detail: Some(VimString::from(format!(
                "File too large (>10MB): {} bytes",
                length
            ))),
        });
    }
    let text = file.get_as_text().to_string();
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::editor_host::mock::{MockBufferState, MockEditorHost};
    use crate::settings::FileAccessScope;
    use vim_core::execution::HostRequestId;

    fn test_id() -> HostRequestId {
        HostRequestId::new(1)
    }

    fn failure_msg(result: &HostResult) -> &str {
        match result {
            HostResult::Failure { error, .. } => error.as_str(),
            other => panic!("expected Failure, got {:?}", other),
        }
    }

    fn success_msg(result: &HostResult) -> Option<&str> {
        match result {
            HostResult::Success { message, .. } => message.as_deref(),
            other => panic!("expected Success, got {:?}", other),
        }
    }

    fn assert_success(result: &HostResult) {
        assert!(
            matches!(result, HostResult::Success { .. }),
            "expected Success, got {:?}",
            result
        );
    }

    fn assert_failure(result: &HostResult) {
        assert!(
            matches!(result, HostResult::Failure { .. }),
            "expected Failure, got {:?}",
            result
        );
    }

    fn meta(n: u64) -> vim_core::execution::HostRequestMeta {
        vim_core::execution::HostRequestMeta {
            id: HostRequestId::new(n),
        }
    }

    fn step(r: vim_core::execution::HostRequest) -> Option<FileStep> {
        file_step(&r, |p| names_own(p, Some("res://main.gd"), "/proj/"))
    }

    #[test]
    fn write_and_close_commands_go_to_the_queue() {
        use vim_core::execution::HostRequest as R;
        let w = |path: Option<&str>, force| R::WriteFile {
            meta: meta(1),
            path: path.map(Into::into),
            force,
        };
        assert_eq!(step(w(None, false)), Some(FileStep::Save));
        assert_eq!(step(w(None, true)), Some(FileStep::Save));
        assert_eq!(step(w(Some("%"), false)), Some(FileStep::Save));
        assert_eq!(step(w(Some("res://main.gd"), true)), Some(FileStep::Save));
        assert_eq!(step(w(Some("res://copy.gd"), false)), None, "a copy");
        let custom = |c: &str| R::CustomExCommand {
            meta: meta(1),
            command: c.into(),
        };
        assert_eq!(step(custom("save")), Some(FileStep::Save));
        assert_eq!(step(custom("saveall")), Some(FileStep::SaveScenes));
        assert_eq!(step(custom("savescene")), Some(FileStep::SaveScene));
        assert_eq!(step(custom("run")), None);
        let up = |path: Option<&str>| R::UpdateFile {
            meta: meta(1),
            path: path.map(Into::into),
            force: false,
        };
        assert_eq!(step(up(None)), Some(FileStep::Update));
        assert_eq!(step(up(Some("main.gd"))), Some(FileStep::Update));
        assert_eq!(step(up(Some("res://copy.gd"))), None);
        for force in [false, true] {
            let closes = [
                R::Quit {
                    meta: meta(2),
                    force,
                },
                R::TabClose {
                    meta: meta(2),
                    force,
                },
                R::QuitAll {
                    meta: meta(2),
                    force,
                },
                R::CloseBuffer {
                    meta: meta(2),
                    force,
                    wipeout: false,
                    target: None,
                },
            ];
            for close in closes {
                let want = if force {
                    FileStep::Discard
                } else {
                    FileStep::Close
                };
                assert_eq!(step(close), Some(want));
            }
        }
        // `write` false (`:x` on a clean buffer) still closes through the
        // save step: it saves only a modified tab.
        for write in [false, true] {
            assert_eq!(
                step(R::WriteQuit {
                    meta: meta(3),
                    force: false,
                    write,
                }),
                Some(FileStep::SaveThenClose)
            );
        }
        assert_eq!(
            step(R::WriteQuitAll { meta: meta(3) }),
            Some(FileStep::SaveThenClose)
        );
        assert_eq!(step(R::WriteAll { meta: meta(4) }), Some(FileStep::SaveAll));
    }

    #[test]
    fn requests_that_change_the_tab_are_switches() {
        use vim_core::execution::HostRequest as R;
        for r in [
            R::SwitchBuffer {
                meta: meta(1),
                number: 2,
            },
            R::BufferNext {
                meta: meta(1),
                count: 1,
            },
            R::BufferPrev {
                meta: meta(1),
                count: 1,
            },
            R::BufferFirst { meta: meta(1) },
            R::BufferLast { meta: meta(1) },
            R::TabNext {
                meta: meta(1),
                count: 1,
            },
            R::TabPrev {
                meta: meta(1),
                count: 1,
            },
            R::TabNew {
                meta: meta(1),
                path: Some("res://other.gd".into()),
            },
            R::EditFile {
                meta: meta(1),
                path: "res://other.gd".into(),
                force: false,
            },
        ] {
            assert_eq!(step(r.clone()), Some(FileStep::Switch), "{r:?}");
        }
        let edit_own = |path: &str, force| R::EditFile {
            meta: meta(1),
            path: path.into(),
            force,
        };
        assert_eq!(
            step(edit_own("res://main.gd", false)),
            None,
            "the same file stays in the key"
        );
        for path in ["res://main.gd", "%", "main.gd"] {
            assert_eq!(
                step(edit_own(path, true)),
                Some(FileStep::Reload),
                "{path}: :e! runs after the pass"
            );
        }
        assert_eq!(
            step(R::TabNew {
                meta: meta(1),
                path: None
            }),
            None
        );
    }

    #[test]
    fn a_typed_path_is_normalised_before_it_is_compared() {
        let own = Some("res://dir/main.gd");
        for path in [
            "%",
            " res://dir/main.gd ",
            "res://dir/./main.gd",
            "res://other/../dir/main.gd",
            "dir/main.gd",
            "/proj/dir/main.gd",
            "/proj//dir/main.gd",
            "dir\\main.gd",
        ] {
            assert!(names_own(path, own, "/proj/"), "{path}");
        }
        for path in [
            "res://main.gd",
            "/elsewhere/dir/main.gd",
            "user://dir/main.gd",
        ] {
            assert!(!names_own(path, own, "/proj/"), "{path}");
        }
        assert!(!names_own("res://dir/main.gd", None, "/proj/"));
    }

    #[test]
    fn e37_waits_for_the_close_while_an_op_is_pending() {
        let modified = StepFacts {
            modified: true,
            ..StepFacts::default()
        };
        assert!(matches!(
            disposition(FileStep::Close, modified),
            Disposition::Refuse(HostError::UnsavedChanges)
        ));
        let pending = StepFacts {
            pending: true,
            ..modified
        };
        assert!(matches!(
            disposition(FileStep::Close, pending),
            Disposition::Defer
        ));
        assert!(matches!(
            disposition(FileStep::Close, StepFacts::default()),
            Disposition::Defer
        ));
        assert!(matches!(
            disposition(FileStep::Save, modified),
            Disposition::Defer
        ));
    }

    #[test]
    fn a_script_with_no_file_gives_e32_at_once() {
        let unnamed = StepFacts {
            unnamed_script: true,
            ..StepFacts::default()
        };
        let modified = StepFacts {
            modified: true,
            ..unnamed
        };
        for (step, facts) in [
            (FileStep::Save, unnamed),
            (FileStep::Update, modified),
            (FileStep::SaveThenClose, modified),
        ] {
            let Disposition::Refuse(e) = disposition(step, facts) else {
                panic!("{step:?}");
            };
            assert!(e.to_string().starts_with("E32"), "{e}");
        }
        for step in [FileStep::Close, FileStep::Update, FileStep::SaveThenClose] {
            assert!(
                matches!(disposition(step, unnamed), Disposition::Defer),
                "{step:?}: a clean buffer has nothing to write"
            );
        }
    }

    #[test]
    fn a_switch_or_a_discard_waits_only_behind_other_ops() {
        let busy = StepFacts {
            any_pending: true,
            ..StepFacts::default()
        };
        let modified = StepFacts {
            modified: true,
            ..StepFacts::default()
        };
        for step in [FileStep::Switch, FileStep::Discard] {
            assert!(matches!(
                disposition(step, StepFacts::default()),
                Disposition::Inline
            ));
            assert!(matches!(disposition(step, busy), Disposition::Defer));
        }
        assert!(matches!(
            disposition(FileStep::Discard, modified),
            Disposition::Inline
        ));
    }

    /// Behind a switch the facts describe the tab before it, so nothing is
    /// decided at once.
    #[test]
    fn an_op_behind_a_switch_decides_nothing_at_once() {
        let facts = StepFacts {
            modified: true,
            unnamed_script: true,
            retarget: true,
            ..StepFacts::default()
        };
        for step in [
            FileStep::Save,
            FileStep::Close,
            FileStep::SaveThenClose,
            FileStep::Discard,
        ] {
            assert!(matches!(disposition(step, facts), Disposition::Defer));
        }
    }

    #[test]
    fn path_scope_blocks_traversal() {
        assert!(validate_path_scope("../../etc/passwd", FileAccessScope::ProjectOnly).is_err());
    }

    #[test]
    fn path_scope_blocks_absolute_paths() {
        assert!(validate_path_scope("/etc/passwd", FileAccessScope::ProjectOnly).is_err());
    }

    #[test]
    fn path_scope_allows_godot_paths() {
        assert!(validate_path_scope("res://script.gd", FileAccessScope::ProjectOnly).is_ok());
        assert!(validate_path_scope("user://config.vim", FileAccessScope::ProjectOnly).is_ok());
    }

    #[test]
    fn path_scope_unrestricted_allows_all() {
        assert!(validate_path_scope("/etc/passwd", FileAccessScope::Unrestricted).is_ok());
        assert!(validate_path_scope("../../foo", FileAccessScope::Unrestricted).is_ok());
    }

    #[test]
    fn check_fs_file_size_accepts_small_file() {
        let dir = std::env::temp_dir();
        let path = dir.join("godot_vim_test_small.txt");
        std::fs::write(&path, "hello").unwrap();
        let result = check_fs_file_size(path.to_str().unwrap());
        assert!(result.is_ok());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn check_fs_file_size_nonexistent_file_ok() {
        let result = check_fs_file_size("/tmp/godot_vim_definitely_nonexistent_file.txt");
        assert!(result.is_ok());
    }

    #[test]
    fn max_read_file_size_is_10mb() {
        assert_eq!(MAX_READ_FILE_SIZE, 10 * 1024 * 1024);
    }

    #[test]
    fn is_godot_path_res_basic() {
        assert!(is_godot_path("res://script.gd"));
    }

    #[test]
    fn is_godot_path_user_basic() {
        assert!(is_godot_path("user://config.cfg"));
    }

    #[test]
    fn is_godot_path_nested_directory() {
        assert!(is_godot_path("res://scenes/main/level.tscn"));
    }

    #[test]
    fn is_godot_path_user_nested() {
        assert!(is_godot_path("user://saves/slot1/data.json"));
    }

    #[test]
    fn is_godot_path_res_root() {
        assert!(is_godot_path("res://"));
    }

    #[test]
    fn is_godot_path_user_root() {
        assert!(is_godot_path("user://"));
    }

    #[test]
    fn is_godot_path_double_slash() {
        assert!(is_godot_path("res:///foo"));
    }

    #[test]
    fn is_godot_path_rejects_traversal_simple() {
        assert!(!is_godot_path("res://../etc/passwd"));
    }

    #[test]
    fn is_godot_path_rejects_traversal_nested() {
        assert!(!is_godot_path("res://foo/../../bar"));
    }

    #[test]
    fn is_godot_path_rejects_traversal_at_end() {
        assert!(!is_godot_path("res://foo/.."));
    }

    #[test]
    fn is_godot_path_rejects_user_traversal() {
        assert!(!is_godot_path("user://../secret"));
    }

    #[test]
    fn is_godot_path_rejects_dot_segment() {
        assert!(!is_godot_path("res://./script.gd"));
    }

    #[test]
    fn is_godot_path_rejects_lone_dot() {
        assert!(!is_godot_path("res://."));
    }

    #[test]
    fn is_godot_path_rejects_null_byte() {
        assert!(!is_godot_path("res://foo\0bar"));
    }

    #[test]
    fn is_godot_path_rejects_null_in_user() {
        assert!(!is_godot_path("user://config\0.cfg"));
    }

    #[test]
    fn is_godot_path_rejects_percent_encoding() {
        assert!(!is_godot_path("res://foo%20bar"));
    }

    #[test]
    fn is_godot_path_rejects_percent_encoded_dot_dot() {
        assert!(!is_godot_path("res://%2e%2e/etc/passwd"));
    }

    #[test]
    fn is_godot_path_rejects_backslash() {
        assert!(!is_godot_path("res://foo\\bar"));
    }

    #[test]
    fn is_godot_path_rejects_backslash_traversal() {
        assert!(!is_godot_path("res://foo\\..\\bar"));
    }

    #[test]
    fn is_godot_path_rejects_absolute_unix() {
        assert!(!is_godot_path("/etc/passwd"));
    }

    #[test]
    fn is_godot_path_rejects_windows_path() {
        assert!(!is_godot_path("C:\\Windows\\System32"));
    }

    #[test]
    fn is_godot_path_rejects_relative_path() {
        assert!(!is_godot_path("relative/path"));
    }

    #[test]
    fn is_godot_path_rejects_empty_string() {
        assert!(!is_godot_path(""));
    }

    #[test]
    fn is_godot_path_rejects_just_res_colon() {
        assert!(!is_godot_path("res:"));
    }

    #[test]
    fn is_godot_path_rejects_res_single_slash() {
        assert!(!is_godot_path("res:/script.gd"));
    }

    #[test]
    fn is_godot_path_allows_dotfile() {
        assert!(is_godot_path("res://.hidden"));
    }

    #[test]
    fn is_godot_path_allows_dotdot_in_filename() {
        assert!(is_godot_path("res://..secret"));
    }

    #[test]
    fn is_godot_path_allows_multiple_extensions() {
        assert!(is_godot_path("res://archive.tar.gz"));
    }

    #[test]
    fn handle_write_file_empty_path_returns_e32() {
        let mut editor = MockEditorHost::new("hello\nworld", Some("res://script.gd"));
        let result = handle_write_file(
            test_id(),
            &mut editor,
            Some(""),
            ForceOverride::Normal,
            FileAccessScope::Unrestricted,
        );
        assert_failure(&result);
        assert!(failure_msg(&result).contains("E32"));
    }

    #[test]
    fn handle_write_file_no_path_no_script_returns_e32() {
        let mut editor = MockEditorHost::new("content", None);
        let result = handle_write_file(
            test_id(),
            &mut editor,
            None,
            ForceOverride::Normal,
            FileAccessScope::Unrestricted,
        );
        assert_failure(&result);
        assert!(failure_msg(&result).contains("E32"));
    }

    #[test]
    fn handle_write_file_no_path_with_script_saves_via_script() {
        let mut editor = MockEditorHost::new("line1\nline2\nline3", Some("res://main.gd"));
        let result = handle_write_file(
            test_id(),
            &mut editor,
            None,
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_success(&result);
        let msg = success_msg(&result).unwrap();
        assert!(msg.contains("res://main.gd"), "message={msg}");
        assert!(msg.contains("3L"), "message={msg}");
        assert!(msg.contains("written"), "message={msg}");
        assert!(editor.save_called);
    }

    #[test]
    fn handle_write_file_external_path_scope_denied() {
        let mut editor = MockEditorHost::new("content", Some("res://script.gd"));
        let result = handle_write_file(
            test_id(),
            &mut editor,
            Some("/tmp/external.txt"),
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_failure(&result);
        assert!(failure_msg(&result).contains("E484"));
        assert!(failure_msg(&result).contains("Access denied"));
    }

    #[test]
    fn handle_write_file_external_path_unrestricted_writes_file() {
        let dir = std::env::temp_dir();
        let path = dir.join("godot_vim_editor_host_test_write.txt");
        let path_str = path.to_str().unwrap();

        std::fs::remove_file(&path).ok();

        let mut editor = MockEditorHost::new("test content", Some("res://script.gd"));
        let result = handle_write_file(
            test_id(),
            &mut editor,
            Some(path_str),
            ForceOverride::Normal,
            FileAccessScope::Unrestricted,
        );
        assert_success(&result);

        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(written, "test content");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn handle_write_file_external_symlink_no_force_returns_e166() {
        let dir = std::env::temp_dir();
        let target = dir.join("godot_vim_editor_host_test_symlink_target.txt");
        let link = dir.join("godot_vim_editor_host_test_symlink_link.txt");

        std::fs::write(&target, "target").unwrap();
        std::fs::remove_file(&link).ok();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(not(unix))]
        {
            // Skip on non-Unix platforms.
            std::fs::remove_file(&target).ok();
            return;
        }

        let link_str = link.to_str().unwrap();
        let mut editor = MockEditorHost::new("new content", Some("res://script.gd"));
        let result = handle_write_file(
            test_id(),
            &mut editor,
            Some(link_str),
            ForceOverride::Normal,
            FileAccessScope::Unrestricted,
        );
        assert_failure(&result);
        assert!(
            failure_msg(&result).contains("E166"),
            "msg={}",
            failure_msg(&result)
        );

        std::fs::remove_file(&link).ok();
        std::fs::remove_file(&target).ok();
    }

    #[test]
    fn handle_write_file_external_symlink_with_force_writes_through() {
        let dir = std::env::temp_dir();
        let target = dir.join("godot_vim_editor_host_test_symlink_force_target.txt");
        let link = dir.join("godot_vim_editor_host_test_symlink_force_link.txt");

        std::fs::write(&target, "old target").unwrap();
        std::fs::remove_file(&link).ok();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(not(unix))]
        {
            std::fs::remove_file(&target).ok();
            return;
        }

        let link_str = link.to_str().unwrap();
        let mut editor = MockEditorHost::new("forced write", Some("res://script.gd"));
        let result = handle_write_file(
            test_id(),
            &mut editor,
            Some(link_str),
            ForceOverride::Force,
            FileAccessScope::Unrestricted,
        );
        assert_success(&result);

        let written = std::fs::read_to_string(&target).unwrap();
        assert_eq!(written, "forced write");

        std::fs::remove_file(&link).ok();
        std::fs::remove_file(&target).ok();
    }

    #[test]
    fn handle_write_file_godot_path_saves_via_script() {
        let mut editor = MockEditorHost::new("gd content", Some("res://main.gd"));
        let result = handle_write_file(
            test_id(),
            &mut editor,
            Some("res://main.gd"),
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_success(&result);
        let msg = success_msg(&result).unwrap();
        assert!(msg.contains("res://main.gd"), "msg={msg}");
        assert!(msg.contains("written"), "msg={msg}");
    }

    #[test]
    fn handle_write_file_save_failure_returns_error() {
        let mut editor = MockEditorHost::new("content", Some("res://broken.gd"));
        editor.save_result = Some(Err(HostError::WriteFailed {
            path: VimString::from("res://broken.gd"),
            detail: Some(VimString::from("FAILED")),
        }));
        let result = handle_write_file(
            test_id(),
            &mut editor,
            None,
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_failure(&result);
        assert!(failure_msg(&result).contains("E514"));
    }

    #[test]
    fn handle_write_file_external_write_failure_no_force() {
        let mut editor = MockEditorHost::new("content", Some("res://script.gd"));
        let result = handle_write_file(
            test_id(),
            &mut editor,
            Some("/nonexistent_dir_godot_vim_test/file.txt"),
            ForceOverride::Normal,
            FileAccessScope::Unrestricted,
        );
        assert_failure(&result);
        assert!(
            failure_msg(&result).contains("E514"),
            "msg={}",
            failure_msg(&result)
        );
        assert!(!failure_msg(&result).contains("force-write"));
    }

    #[test]
    fn handle_write_file_external_write_failure_with_force() {
        let mut editor = MockEditorHost::new("content", Some("res://script.gd"));
        let result = handle_write_file(
            test_id(),
            &mut editor,
            Some("/nonexistent_dir_godot_vim_test/file.txt"),
            ForceOverride::Force,
            FileAccessScope::Unrestricted,
        );
        assert_failure(&result);
        assert!(
            failure_msg(&result).contains("E514"),
            "msg={}",
            failure_msg(&result)
        );
        assert!(
            failure_msg(&result).contains("force-write"),
            "msg={}",
            failure_msg(&result)
        );
    }

    #[test]
    fn handle_quit_unsaved_no_force_returns_e37() {
        let mut editor = MockEditorHost::new("unsaved", Some("res://script.gd"));
        editor.buffer_state = MockBufferState::Modified;
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Normal);
        assert_failure(&result);
        assert!(failure_msg(&result).contains("E37"));
        assert!(
            !matches!(editor.buffer_state, MockBufferState::Closed),
            "tab should NOT be closed"
        );
    }

    /// A script file on disk, opened and edited: the Script Godot keeps in
    /// memory may already hold the edit.
    fn edited_script(path: &str) -> MockEditorHost {
        let mut editor = MockEditorHost::new("extends Node\n# edit\n", Some(path));
        editor.buffer_state = MockBufferState::Modified;
        editor
            .files
            .insert(path.to_string(), "extends Node\n".to_string());
        editor
    }

    fn assert_kept_open(editor: &MockEditorHost, state: MockBufferState) {
        assert_eq!(editor.buffer_state, state, "the tab must stay as it was");
        assert!(!editor.save_called, "nothing may be tagged saved");
        assert_eq!(
            editor.script_source_updated, None,
            "the Script is untouched"
        );
    }

    #[test]
    fn handle_quit_force_puts_the_disk_text_into_the_script_then_closes() {
        let mut editor = edited_script("res://script.gd");
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        assert_success(&result);
        assert_eq!(
            editor.script_source_updated.as_deref(),
            Some("extends Node\n"),
            "reopening must show the file, not the discarded text"
        );
        assert!(
            editor.save_called,
            "tagged saved so Godot closes without asking"
        );
        assert_eq!(editor.buffer_state, MockBufferState::Closed);
    }

    #[test]
    fn handle_quit_force_unreadable_file_refuses_and_keeps_tab() {
        let mut editor = edited_script("res://script.gd");
        editor.files.clear();
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        assert!(failure_msg(&result).starts_with("E484"), "{result:?}");
        assert_kept_open(&editor, MockBufferState::Modified);
    }

    #[test]
    fn handle_quit_force_built_in_script_refuses_and_keeps_tab() {
        let mut editor = MockEditorHost::new(
            "extends Node\n# edit\n",
            Some("res://main.tscn::GDScript_ab12c"),
        );
        editor.buffer_state = MockBufferState::Modified;
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        let msg = failure_msg(&result);
        assert!(msg.contains("built-in script"), "msg={msg}");
        assert!(msg.contains("Reload Saved Scene"), "msg={msg}");
        assert_kept_open(&editor, MockBufferState::Modified);
    }

    #[test]
    fn handle_quit_force_clean_built_in_script_closes() {
        let mut editor =
            MockEditorHost::new("extends Node\n", Some("res://main.tscn::GDScript_ab12c"));
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        assert_success(&result);
        assert_eq!(editor.buffer_state, MockBufferState::Closed);
        assert_eq!(editor.script_source_updated, None);
    }

    /// A script tab whose script has no file yet: nothing on disk to restore.
    #[test]
    fn handle_quit_force_script_without_file_refuses_and_keeps_tab() {
        let mut editor = MockEditorHost::new("extends Node\n# edit\n", None);
        editor.buffer_state = MockBufferState::Modified;
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        assert!(
            failure_msg(&result).starts_with("Cannot discard changes here"),
            "{result:?}"
        );
        assert_kept_open(&editor, MockBufferState::Modified);
    }

    #[test]
    fn built_in_paths_name_their_scene() {
        assert!(is_built_in("res://main.tscn::GDScript_ab12c"));
        assert!(is_built_in("local://1"));
        assert!(!is_built_in("res://player.gd"));
        assert!(!is_built_in("res://dir.with.dots/a.gd"));
    }

    #[test]
    fn handle_quit_saved_closes_without_tagging() {
        let mut editor = MockEditorHost::new("clean", Some("res://script.gd"));
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Normal);
        assert_success(&result);
        assert!(
            matches!(editor.buffer_state, MockBufferState::Closed),
            "tab should be closed"
        );
        assert!(
            !editor.save_called,
            "tag_saved_version should NOT be called for non-force quit of clean buffer"
        );
    }

    /// Clean by version, but the Script may still hold an edit that was
    /// undone, so the file's text goes back in all the same.
    #[test]
    fn handle_quit_force_on_clean_buffer_restores_and_closes() {
        let mut editor = edited_script("res://script.gd");
        editor.buffer_state = MockBufferState::Unmodified;
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        assert_success(&result);
        assert_eq!(
            editor.script_source_updated.as_deref(),
            Some("extends Node\n")
        );
        assert!(editor.save_called);
        assert!(matches!(editor.buffer_state, MockBufferState::Closed));
    }

    /// The close is checked before the discard touches the Script, or a
    /// refused close would leave the edited text tagged as saved.
    #[test]
    fn handle_quit_force_without_a_close_changes_nothing() {
        let mut editor = edited_script("res://script.gd");
        editor.close_refused = true;
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        assert!(
            failure_msg(&result).starts_with("Cannot close this editor"),
            "{result:?}"
        );
        assert_kept_open(&editor, MockBufferState::Modified);
    }

    #[test]
    fn handle_quit_without_a_close_reports_failure() {
        let mut editor = MockEditorHost::new("clean", Some("res://script.gd"));
        editor.close_refused = true;
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Normal);
        assert!(
            failure_msg(&result).starts_with("Cannot close this editor"),
            "{result:?}"
        );
        assert_eq!(editor.buffer_state, MockBufferState::Unmodified);
    }

    // A shader (or any CodeEdit outside the script editor) while main.gd is
    // the script editor's current script: writing it would put the shader
    // text into main.gd.
    fn shader_over_main() -> MockEditorHost {
        MockEditorHost::other("shader_type canvas_item;\n", Some("res://main.gd"))
    }

    fn assert_refused_e382(result: &HostResult, editor: &MockEditorHost) {
        assert_failure(result);
        let msg = failure_msg(result);
        assert!(msg.starts_with("E382: Cannot write"), "msg={msg}");
        assert!(
            msg.contains("not the script editor's current script"),
            "msg={msg}"
        );
        assert!(!editor.save_called, "nothing may be saved");
        assert_eq!(editor.buffer_state, MockBufferState::Unmodified);
    }

    #[test]
    fn handle_write_file_outside_script_editor_refuses_e382() {
        let mut editor = shader_over_main();
        let result = handle_write_file(
            test_id(),
            &mut editor,
            None,
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_refused_e382(&result, &editor);
    }

    #[test]
    fn handle_write_file_force_outside_script_editor_refuses_e382() {
        let mut editor = shader_over_main();
        let result = handle_write_file(
            test_id(),
            &mut editor,
            None,
            ForceOverride::Force,
            FileAccessScope::ProjectOnly,
        );
        assert_refused_e382(&result, &editor);
    }

    /// `:save` runs `handle_write_file` with no path and no scope limit.
    #[test]
    fn save_command_outside_script_editor_refuses_e382() {
        let mut editor = shader_over_main();
        let result = handle_write_file(
            test_id(),
            &mut editor,
            None,
            ForceOverride::Normal,
            FileAccessScope::Unrestricted,
        );
        assert_refused_e382(&result, &editor);
    }

    #[test]
    fn handle_write_file_godot_path_outside_script_editor_refuses_e382() {
        let mut editor = shader_over_main();
        let result = handle_write_file(
            test_id(),
            &mut editor,
            Some("res://copy.gd"),
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_refused_e382(&result, &editor);
    }

    /// The guard names the real reason even when no script is open at all.
    #[test]
    fn handle_write_file_outside_script_editor_without_script_refuses_e382() {
        let mut editor = MockEditorHost::other("shader_type canvas_item;\n", None);
        let result = handle_write_file(
            test_id(),
            &mut editor,
            None,
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_refused_e382(&result, &editor);
    }

    /// `:w {file}` outside the project writes this editor's own text to the
    /// named file, so it never reaches a script and stays allowed.
    #[test]
    fn handle_write_file_external_path_outside_script_editor_writes_own_text() {
        let path = std::env::temp_dir().join("godot_vim_editor_host_test_shader_external.txt");
        std::fs::remove_file(&path).ok();
        let mut editor = shader_over_main();
        let result = handle_write_file(
            test_id(),
            &mut editor,
            Some(path.to_str().unwrap()),
            ForceOverride::Normal,
            FileAccessScope::Unrestricted,
        );
        assert_success(&result);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "shader_type canvas_item;\n"
        );
        std::fs::remove_file(&path).ok();
    }

    /// `:q` is not refused outside the script editor; whether main.gd has
    /// unsaved changes does not matter, only the attached editor's state.
    #[test]
    fn handle_quit_outside_script_editor_clean_closes() {
        let mut editor = shader_over_main();
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Normal);
        assert_success(&result);
        assert_eq!(editor.buffer_state, MockBufferState::Closed);
        assert!(!editor.save_called);
    }

    #[test]
    fn handle_quit_outside_script_editor_modified_returns_e37() {
        let mut editor = shader_over_main();
        editor.buffer_state = MockBufferState::Modified;
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Normal);
        assert_failure(&result);
        assert!(failure_msg(&result).starts_with("E37"));
        assert_eq!(editor.buffer_state, MockBufferState::Modified);
    }

    /// Godot keeps a shader's edits in the Shader, and nothing names the
    /// file to restore it from, so `:q!` refuses instead of closing.
    #[test]
    fn handle_quit_force_outside_script_editor_refuses_and_keeps_tab() {
        let mut editor = shader_over_main();
        editor.buffer_state = MockBufferState::Modified;
        editor
            .files
            .insert("res://main.gd".to_string(), "extends Node\n".to_string());
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        assert!(
            failure_msg(&result).starts_with("Cannot discard changes here"),
            "{result:?}"
        );
        assert_kept_open(&editor, MockBufferState::Modified);
    }

    fn edited_tab(tab: TabFile) -> MockEditorHost {
        let mut editor = shader_over_main();
        editor.text = "shader_type canvas_item;\n// edit\n".to_string();
        editor.buffer_state = MockBufferState::Modified;
        editor.files.insert(
            "res://t.gdshader".to_string(),
            "shader_type canvas_item;\n".to_string(),
        );
        editor.tab = Some(tab);
        editor
    }

    #[test]
    fn handle_quit_force_puts_the_disk_text_into_the_shader_then_closes() {
        let mut editor = edited_tab(TabFile::Shader("res://t.gdshader".into()));
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        assert_success(&result);
        assert_eq!(
            editor.shader_code_updated,
            Some((
                "res://t.gdshader".to_string(),
                "shader_type canvas_item;\n".to_string()
            )),
            "reopening must show the file, not the discarded code"
        );
        assert_eq!(
            editor.text, "shader_type canvas_item;\n",
            "the buffer first"
        );
        assert_eq!(editor.script_source_updated, None, "main.gd is not touched");
        assert!(editor.save_called);
        assert_eq!(editor.buffer_state, MockBufferState::Closed);
    }

    /// Godot's shader list names no file (a shader made in the inspector
    /// before its scene is saved): refused, never guessed.
    #[test]
    fn handle_quit_force_shader_without_a_path_refuses_and_keeps_tab() {
        let mut editor = edited_tab(TabFile::Unknown);
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        assert!(
            failure_msg(&result).starts_with("Cannot discard changes here"),
            "{result:?}"
        );
        assert_kept_open(&editor, MockBufferState::Modified);
        assert_eq!(editor.shader_code_updated, None);
    }

    #[test]
    fn handle_quit_force_shader_with_an_unreadable_file_refuses_and_keeps_tab() {
        let mut editor = edited_tab(TabFile::Shader("res://t.gdshader".into()));
        editor.files.clear();
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        assert!(failure_msg(&result).starts_with("E484"), "{result:?}");
        assert_kept_open(&editor, MockBufferState::Modified);
        assert_eq!(editor.shader_code_updated, None);
    }

    #[test]
    fn handle_quit_force_built_in_shader_refuses_and_keeps_tab() {
        let mut editor = edited_tab(TabFile::BuiltIn);
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        let msg = failure_msg(&result);
        assert!(msg.contains("built-in script's or shader's"), "msg={msg}");
        assert!(msg.contains("Reload Saved Scene"), "msg={msg}");
        assert_kept_open(&editor, MockBufferState::Modified);
    }

    /// A text file's edits live only in its buffer, so the tag is the
    /// discard: closed clean, Godot reads the file again on reopen.
    #[test]
    fn handle_quit_force_text_tab_tags_and_closes() {
        let mut editor = edited_tab(TabFile::Text("res://notes.txt".into()));
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        assert_success(&result);
        assert!(editor.save_called);
        assert_eq!(editor.script_source_updated, None);
        assert_eq!(editor.shader_code_updated, None);
        assert_eq!(editor.buffer_state, MockBufferState::Closed);
    }

    #[test]
    fn write_resource_puts_the_buffer_text_where_the_tab_keeps_its_edits() {
        let text = "shader_type canvas_item;\n// edit\n";
        let mut editor = edited_tab(TabFile::Shader("res://t.gdshader".into()));
        write_resource(&mut editor, text);
        assert_eq!(
            editor.shader_code_updated,
            Some(("res://t.gdshader".to_string(), text.to_string()))
        );
        assert_eq!(editor.script_source_updated, None);
        assert!(!editor.save_called, "the tag is the caller's");

        for tab in [TabFile::Script("res://main.gd".into()), TabFile::BuiltIn] {
            let mut editor = MockEditorHost::new(text, Some("res://main.gd"));
            editor.tab = Some(tab.clone());
            write_resource(&mut editor, text);
            assert_eq!(
                editor.script_source_updated.as_deref(),
                Some(text),
                "{tab:?}"
            );
            assert_eq!(editor.shader_code_updated, None, "{tab:?}");
        }

        for tab in [TabFile::Text("res://notes.txt".into()), TabFile::Unknown] {
            let mut editor = edited_tab(tab.clone());
            write_resource(&mut editor, text);
            assert_eq!(editor.script_source_updated, None, "{tab:?}");
            assert_eq!(editor.shader_code_updated, None, "{tab:?}");
        }
    }

    #[test]
    fn reload_puts_the_disk_text_into_the_shader_and_the_buffer() {
        let mut editor = edited_tab(TabFile::Shader("res://t.gdshader".into()));
        editor
            .files
            .insert("res://t.gdshader".to_string(), "a\r\nb\r\n".to_string());
        let (path, text) = reload(&mut editor).unwrap();
        assert_eq!(
            (path.as_str(), text.as_str()),
            ("res://t.gdshader", "a\nb\n")
        );
        assert_eq!(
            editor.text, "a\nb\n",
            "line endings as the buffer holds them"
        );
        assert_eq!(
            editor.shader_code_updated,
            Some(("res://t.gdshader".to_string(), "a\nb\n".to_string()))
        );
        assert!(editor.save_called);
        assert_eq!(file_info(&path, &text), "\"res://t.gdshader\" 2L, 4B");
    }

    #[test]
    fn reload_refuses_a_built_in_tab_and_a_tab_with_no_file() {
        for (tab, want) in [
            (TabFile::BuiltIn, "Cannot discard a built-in"),
            (TabFile::Unknown, "E32"),
        ] {
            let mut editor = edited_tab(tab);
            let before = editor.text.clone();
            let err = reload(&mut editor).unwrap_err().to_string();
            assert!(err.starts_with(want), "{err}");
            assert_eq!(editor.text, before);
            assert!(!editor.save_called);
        }
    }

    #[test]
    fn handle_quit_force_outside_script_editor_clean_closes() {
        let mut editor = shader_over_main();
        let result = handle_quit(test_id(), &mut editor, ForceOverride::Force);
        assert_success(&result);
        assert_eq!(editor.buffer_state, MockBufferState::Closed);
        assert_eq!(editor.script_source_updated, None, "main.gd is not touched");
    }

    #[test]
    fn handle_edit_file_same_path_shows_file_info() {
        let mut editor = MockEditorHost::new("line1\nline2\nline3", Some("res://script.gd"));
        let result = handle_edit_file(
            test_id(),
            &mut editor,
            "res://script.gd",
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_success(&result);
        let msg = success_msg(&result).unwrap();
        assert!(msg.contains("res://script.gd"), "msg={msg}");
        assert!(msg.contains("3L"), "msg={msg}");
        assert!(!msg.contains("written"), "msg={msg}");
    }

    #[test]
    fn handle_edit_file_same_path_force_reloads() {
        let mut editor = MockEditorHost::new("old text", Some("res://script.gd"));
        editor.files.insert(
            "res://script.gd".to_string(),
            "new disk text\nline2".to_string(),
        );
        let result = handle_edit_file(
            test_id(),
            &mut editor,
            "res://script.gd",
            ForceOverride::Force,
            FileAccessScope::ProjectOnly,
        );
        assert_success(&result);
        assert_eq!(editor.text, "new disk text\nline2");
        assert!(
            editor.save_called,
            "tag_saved_version should be called after reload"
        );
        assert!(
            editor.script_source_updated.is_some(),
            "script source should be updated"
        );
    }

    #[test]
    fn handle_edit_file_different_path_unsaved_no_force_returns_e37() {
        let mut editor = MockEditorHost::new("unsaved", Some("res://current.gd"));
        editor.buffer_state = MockBufferState::Modified;
        let result = handle_edit_file(
            test_id(),
            &mut editor,
            "res://other.gd",
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_failure(&result);
        assert!(failure_msg(&result).contains("E37"));
    }

    #[test]
    fn handle_edit_file_different_path_unsaved_with_force_opens() {
        let mut editor = MockEditorHost::new("unsaved", Some("res://current.gd"));
        editor.buffer_state = MockBufferState::Modified;
        let result = handle_edit_file(
            test_id(),
            &mut editor,
            "res://other.gd",
            ForceOverride::Force,
            FileAccessScope::ProjectOnly,
        );
        assert_success(&result);
        assert_eq!(editor.opened_path.as_deref(), Some("res://other.gd"));
    }

    #[test]
    fn handle_edit_file_different_path_clean_opens() {
        let mut editor = MockEditorHost::new("clean", Some("res://current.gd"));
        let result = handle_edit_file(
            test_id(),
            &mut editor,
            "res://other.gd",
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_success(&result);
        assert_eq!(editor.opened_path.as_deref(), Some("res://other.gd"));
    }

    #[test]
    fn handle_edit_file_scope_denied_returns_error() {
        let mut editor = MockEditorHost::new("content", Some("res://script.gd"));
        let result = handle_edit_file(
            test_id(),
            &mut editor,
            "/etc/passwd",
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_failure(&result);
        assert!(failure_msg(&result).contains("Access denied"));
    }

    #[test]
    fn handle_edit_file_open_failure_returns_error() {
        let mut editor = MockEditorHost::new("clean", Some("res://current.gd"));
        editor.open_result = Some(Err(HostError::CantOpenFile {
            path: VimString::from("res://nonexistent.gd"),
            detail: None,
        }));
        let result = handle_edit_file(
            test_id(),
            &mut editor,
            "res://nonexistent.gd",
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_failure(&result);
        assert!(failure_msg(&result).contains("E484"));
    }

    #[test]
    fn handle_edit_file_reload_failure_returns_error() {
        let mut editor = MockEditorHost::new("old", Some("res://script.gd"));
        let result = handle_edit_file(
            test_id(),
            &mut editor,
            "res://script.gd",
            ForceOverride::Force,
            FileAccessScope::ProjectOnly,
        );
        assert_failure(&result);
        assert!(failure_msg(&result).contains("E484"));
        assert_eq!(editor.text, "old");
    }

    #[test]
    fn handle_edit_file_no_current_script_opens_new() {
        let mut editor = MockEditorHost::new("", None);
        let result = handle_edit_file(
            test_id(),
            &mut editor,
            "res://new.gd",
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_success(&result);
        assert_eq!(editor.opened_path.as_deref(), Some("res://new.gd"));
    }

    /// From a shader, main.gd is another file: `:e! res://main.gd` opens it
    /// and never reloads main.gd's text into the shader.
    #[test]
    fn handle_edit_file_force_current_script_outside_script_editor_opens_it() {
        let mut editor = shader_over_main();
        editor
            .files
            .insert("res://main.gd".to_string(), "extends Node\n".to_string());
        let result = handle_edit_file(
            test_id(),
            &mut editor,
            "res://main.gd",
            ForceOverride::Force,
            FileAccessScope::ProjectOnly,
        );
        assert_success(&result);
        assert_eq!(editor.text, "shader_type canvas_item;\n");
        assert!(editor.script_source_updated.is_none());
        assert!(!editor.save_called);
        assert_eq!(editor.opened_path.as_deref(), Some("res://main.gd"));
    }

    #[test]
    fn handle_edit_file_current_script_outside_script_editor_opens_it() {
        let mut editor = shader_over_main();
        let result = handle_edit_file(
            test_id(),
            &mut editor,
            "res://main.gd",
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_success(&result);
        assert_eq!(editor.opened_path.as_deref(), Some("res://main.gd"));
    }

    #[test]
    fn handle_write_file_explicit_godot_path_saves_via_script() {
        let mut editor = MockEditorHost::new("content", Some("res://original.gd"));
        let result = handle_write_file(
            test_id(),
            &mut editor,
            Some("res://copy.gd"),
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_success(&result);
        let msg = success_msg(&result).unwrap();
        assert!(msg.contains("res://copy.gd"), "msg={msg}");
    }

    #[test]
    fn handle_write_file_reports_accurate_counts() {
        let mut editor = MockEditorHost::new("abc\ndef\nghi", Some("res://script.gd"));
        let result = handle_write_file(
            test_id(),
            &mut editor,
            None,
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_success(&result);
        let msg = success_msg(&result).unwrap();
        assert!(msg.contains("3L"), "msg={msg}");
        assert!(msg.contains("11B"), "msg={msg}");
    }

    #[test]
    fn handle_edit_file_same_path_reports_accurate_counts() {
        let mut editor = MockEditorHost::new("one\ntwo", Some("res://script.gd"));
        let result = handle_edit_file(
            test_id(),
            &mut editor,
            "res://script.gd",
            ForceOverride::Normal,
            FileAccessScope::ProjectOnly,
        );
        assert_success(&result);
        let msg = success_msg(&result).unwrap();
        assert!(msg.contains("2L"), "msg={msg}");
        assert!(msg.contains("7B"), "msg={msg}");
    }
}
