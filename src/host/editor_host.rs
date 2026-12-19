//! `EditorHost` trait — testable abstraction over Godot editor operations.
//!
//! File I/O handlers (`:w`, `:e`, `:q`, `:wq`) have complex decision trees with
//! security implications (scope validation, symlink detection, force behavior).
//! This trait extracts exactly the Godot API surface those handlers need, enabling
//! `MockEditorHost` for deterministic unit testing without a running Godot instance.

use godot::obj::InstanceId;

use super::error::HostError;

/// Narrow abstraction over Godot editor operations used by file I/O handlers.
///
/// Methods map 1:1 to Godot API calls. The surface is deliberately minimal —
/// only operations that `:w`, `:e`, `:q`, `:wq` actually need are exposed.
pub(crate) trait EditorHost {
    fn get_text(&self) -> String;

    /// The `res://` path of the script the attached CodeEdit edits: `None`
    /// when no script is open, the script has no path, or the CodeEdit is
    /// outside the script editor. A built-in script's path names its scene
    /// (`res://main.tscn::GDScript_x1y2z`).
    fn current_script_path(&self) -> Option<String>;

    /// Whether the attached CodeEdit has unsaved changes: its version against
    /// its saved version, the check Godot makes for script and shader tabs.
    fn is_modified(&self) -> bool;

    /// Marks the buffer clean (version == saved_version). After this call,
    /// `is_modified()` returns `false`.
    fn tag_saved_version(&mut self);

    fn set_text(&mut self, text: &str);

    /// Closes the attached CodeEdit's tab through Godot's own File > Close,
    /// at the end of the frame. Refuses with `HostError::NotClosed`, closing
    /// nothing, when no File menu of Godot's would close this editor.
    fn close_tab(&mut self) -> Result<(), HostError>;

    /// The refusal `close_tab` would give now, without closing anything.
    fn can_close(&self) -> Result<(), HostError>;

    /// Emits `name_changed` on the ScriptEditorBase to refresh the tab title.
    fn notify_name_changed(&self);

    /// `:w {file}` to another file: editor text -> Script resource ->
    /// ResourceSaver -> disk. Returns the actual save path, or a typed
    /// `HostError`. The tab's own file is written by Godot's own Save from
    /// the file-op queue instead.
    ///
    /// Refuses with `HostError::NotCurrentScript` unless the attached
    /// CodeEdit is the editor of the script editor's current script, the
    /// script it writes.
    fn save_script(&mut self, explicit_path: Option<&str>) -> Result<String, HostError>;

    /// Open a script in the editor via ResourceLoader -> edit_script().
    fn open_script(&mut self, path: &str) -> Result<(), HostError>;

    /// Read file contents. Routes through Godot's `FileAccess` for virtual
    /// paths (`res://`, `user://`) and `std::fs` for filesystem paths.
    fn read_file(&self, path: &str) -> Result<String, HostError>;

    /// Update the in-memory Script resource without saving to disk, so that
    /// a reload or a discard also reaches the Script Godot shows on reopen.
    /// Like `save_script`, it touches only the attached CodeEdit's script.
    fn update_script_source(&mut self, text: &str);

    /// The file behind the attached CodeEdit's tab.
    fn tab_file(&self) -> TabFile;

    /// `Shader.set_code` (or `ShaderInclude`'s) on the shader open at
    /// `path`: the shader editor keeps its edits there
    /// (`text_shader_editor.cpp` `apply_shaders`).
    fn update_shader_code(&mut self, path: &str, text: &str) -> Result<(), HostError>;
}

/// The file behind a tab, for `:q!` and `:e!`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TabFile {
    /// The script editor's current script, saved in its own file.
    Script(String),
    /// A shader or shader include, by the path the shader list shows.
    Shader(String),
    /// Any other file in a script editor tab: no resource holds its edits.
    Text(String),
    /// A built-in script or shader: its text is part of a scene.
    BuiltIn,
    /// Godot names no file for the tab (a new script, an addon's editor).
    Unknown,
}

/// Whether the attached CodeEdit is `owner`, the base editor of the script
/// editor's current tab; `None` means there is no current tab.
fn is_attached_owner(owner: Option<InstanceId>, attached: InstanceId) -> bool {
    owner == Some(attached)
}

/// The path of the script editor's current script, when `editor` is its editor.
pub(crate) fn attached_script_path(
    editor: &godot::obj::Gd<godot::classes::CodeEdit>,
) -> Option<String> {
    godot_impl::attached_script(editor)
        .ok()
        .map(|script| script.get_path().to_string())
}

/// An item of the File menu of Godot's script and shader editors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileOp {
    Save,
    Close,
    /// The script editor's Save All.
    SaveAll,
}

impl FileOp {
    /// The editor shortcut path, for `EditorSettings.get_shortcut` (4.6+).
    pub(crate) const fn path(self) -> &'static str {
        match self {
            Self::Save => "script_editor/save",
            Self::Close => crate::bridge::godot_calls::SHORTCUT_CLOSE_FILE,
            Self::SaveAll => "script_editor/save_all",
        }
    }

    /// Shortcut names for 4.5, where `get_shortcut` is unbound: the script
    /// editor's and the 4.5 Shader Editor's own (`shader_editor_plugin.cpp`
    /// "Save File", "Close File"). A Shortcut keeps its English name in
    /// every editor language.
    pub(crate) const fn names(self) -> &'static [&'static str] {
        match self {
            Self::Save => &["Save", "Save File"],
            Self::Close => &["Close", "Close File"],
            Self::SaveAll => &["Save All"],
        }
    }

    /// The word messages use: "Godot's Save did not run".
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Save => "Save",
            Self::Close => "Close",
            Self::SaveAll => "Save All",
        }
    }
}

/// The first enabled item of a popup whose Shortcut is `op`'s: the very
/// object `wanted` on 4.6+, a name match on 4.5.
pub(crate) fn op_item<S: PartialEq>(
    items: impl IntoIterator<Item = (bool, Option<S>)>,
    op: FileOp,
    wanted: Option<&S>,
    name: impl Fn(&S) -> String,
) -> Option<S> {
    items
        .into_iter()
        .filter(|(disabled, _)| !disabled)
        .filter_map(|(_, shortcut)| shortcut)
        .find(|shortcut| match wanted {
            Some(wanted) => shortcut == wanted,
            None => op.names().contains(&name(shortcut).as_str()),
        })
}

/// What a node is, as far as finding the current editor goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodeKind {
    ScriptEditor,
    TabContainer,
    Other,
}

/// The part of Godot's node tree around one CodeEdit that the File-menu
/// lookup reads, so the lookup runs on fake trees under `cargo test`.
pub(crate) trait NodeTree {
    type Node: Copy + Eq + std::fmt::Debug;
    type Shortcut: Clone + PartialEq;

    /// The CodeEdit the lookup is for.
    fn editor(&self) -> Self::Node;
    /// The focus owner of the editor's viewport.
    fn focus_owner(&self) -> Option<Self::Node>;
    fn parent(&self, node: Self::Node) -> Option<Self::Node>;
    fn kind(&self, node: Self::Node) -> NodeKind;
    fn is_visible_in_tree(&self, node: Self::Node) -> bool;
    /// Every `MenuButton` whose viewport is the editor's.
    fn menu_buttons(&self) -> Vec<Self::Node>;
    fn is_disabled(&self, menu: Self::Node) -> bool;
    fn shortcut_context(&self, menu: Self::Node) -> Option<Self::Node>;
    /// The popup's items in order: whether each is disabled, and its Shortcut.
    fn menu_items(&self, menu: Self::Node) -> Vec<(bool, Option<Self::Shortcut>)>;
    fn shortcut_name(&self, shortcut: &Self::Shortcut) -> String;
    /// `EditorSettings.get_shortcut(path)`; `None` on 4.5, where it is unbound.
    fn editor_shortcut(&self, path: &str) -> Option<Self::Shortcut>;
    /// `ScriptEditor.get_current_editor().get_base_editor()`.
    fn current_base_editor(&self, script_editor: Self::Node) -> Option<Self::Node>;
    /// `TabContainer.get_current_tab_control()`.
    fn current_tab(&self, tabs: Self::Node) -> Option<Self::Node>;

    /// `node` itself or one of its ancestors is `ancestor`.
    fn holds(&self, ancestor: Self::Node, node: Self::Node) -> bool {
        let mut at = Some(node);
        while let Some(n) = at {
            if n == ancestor {
                return true;
            }
            at = self.parent(n);
        }
        false
    }
}

/// The File-menu item [`find_file_action`] found.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FileAction<N, S> {
    pub(crate) menu: N,
    pub(crate) shortcut: S,
}

/// The `op` item of the File menu that Godot hands a shortcut to from the
/// tree's editor.
///
/// Godot gives a shortcut to a visible menu only when the focus owner is
/// inside the menu's shortcut context, and that menu's item acts on its
/// current tab: the editor's, when the context holds the editor too. These
/// filters are the only routing gate: a hidden editor (another tab current)
/// finds nothing.
pub(crate) fn find_file_action<T: NodeTree>(
    tree: &T,
    op: FileOp,
) -> Option<FileAction<T::Node, T::Shortcut>> {
    let editor = tree.editor();
    let focus = tree.focus_owner()?;
    if !tree.is_visible_in_tree(editor) {
        return None;
    }
    let wanted = tree.editor_shortcut(op.path());
    tree.menu_buttons()
        .into_iter()
        .filter(|&menu| {
            tree.is_visible_in_tree(menu)
                && !tree.is_disabled(menu)
                && tree
                    .shortcut_context(menu)
                    .is_some_and(|ctx| tree.holds(ctx, editor) && tree.holds(ctx, focus))
        })
        .find_map(|menu| {
            let shortcut = op_item(tree.menu_items(menu), op, wanted.as_ref(), |s| {
                tree.shortcut_name(s)
            })?;
            Some(FileAction { menu, shortcut })
        })
}

/// Whether the tree's editor is its owner's current editor, the one Godot's
/// Save and Close act on. With a ScriptEditor ancestor, that editor's
/// current tab; without one (every 4.8 shader tab), every TabContainer on
/// the way up shows the editor's branch.
pub(crate) fn is_owner_current<T: NodeTree>(tree: &T) -> bool {
    let editor = tree.editor();
    let mut child = editor;
    let mut tabs_show = true;
    while let Some(parent) = tree.parent(child) {
        match tree.kind(parent) {
            NodeKind::ScriptEditor => return tree.current_base_editor(parent) == Some(editor),
            NodeKind::TabContainer => tabs_show &= tree.current_tab(parent) == Some(child),
            NodeKind::Other => {}
        }
        child = parent;
    }
    tabs_show
}

/// How the found File-menu Shortcut reaches Godot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trigger {
    /// `PopupMenu.activate_item_by_event` on the found menu's popup; its
    /// return value says whether an item ran.
    Menu,
    /// `Viewport.push_input` into the editor's viewport. Only for a reported
    /// failure of the menu call: nothing reports whether it ran.
    Push,
}

thread_local! {
    static TRIGGER: std::cell::Cell<Trigger> = const { std::cell::Cell::new(Trigger::Menu) };
}

pub(crate) fn trigger() -> Trigger {
    TRIGGER.with(std::cell::Cell::get)
}

/// The row of a file list that names tab `tab`: the row whose metadata is
/// the tab's index (the script list, `script_editor_plugin.cpp`
/// `_update_script_names`), else row `tab` of a list with one row per tab
/// (the shader list, `shader_editor_plugin.cpp` `_update_shader_list`).
pub(crate) fn file_list_row(
    metadata: &[Option<i64>],
    tab_count: usize,
    tab: usize,
) -> Option<usize> {
    if metadata.iter().any(Option::is_some) {
        let tab = i64::try_from(tab).ok()?;
        return metadata.iter().position(|m| *m == Some(tab));
    }
    (metadata.len() == tab_count && tab < tab_count).then_some(tab)
}

/// A list tooltip that is a file's path.
pub(crate) fn is_file_path(text: &str) -> bool {
    ["res://", "user://", "/"]
        .iter()
        .any(|p| text.starts_with(p))
}

/// `:vimdebug filetrigger menu|push`: the message, `None` for another word.
pub(crate) fn set_trigger_from(arg: &str) -> Option<&'static str> {
    let (trigger, msg) = match arg.trim() {
        "menu" => (Trigger::Menu, ":vimdebug filetrigger menu"),
        "push" => (Trigger::Push, ":vimdebug filetrigger push"),
        _ => return None,
    };
    TRIGGER.with(|t| t.set(trigger));
    Some(msg)
}

mod godot_impl {
    use godot::classes::file_access::ModeFlags;
    use godot::classes::{
        CodeEdit, Control, EditorInterface, EditorSettings, FileAccess, InputEventShortcut,
        ItemList, MenuButton, PopupMenu, ResourceLoader, ResourceSaver, Script, ScriptEditor,
        ScriptEditorBase, Shader, ShaderInclude, Shortcut, TabContainer, Viewport,
    };
    use godot::prelude::*;
    use vim_core::VimString;

    use super::{find_file_action, EditorHost, FileOp, NodeKind, NodeTree};
    use crate::bridge::godot_calls;
    use crate::host::error::HostError;

    /// Production `EditorHost` wrapping a live `Gd<CodeEdit>`.
    pub(crate) struct GodotEditorHost<'a>(pub(crate) &'a mut Gd<CodeEdit>);

    fn current_script() -> Option<Gd<Script>> {
        let editor_iface = EditorInterface::singleton();
        let script_editor = editor_iface.get_script_editor()?;
        let script = script_editor.get_current_script()?;
        if script.get_path().is_empty() {
            return None;
        }
        Some(script)
    }

    fn current_script_editor_base() -> Option<Gd<ScriptEditorBase>> {
        let editor_iface = EditorInterface::singleton();
        let script_editor = editor_iface.get_script_editor()?;
        script_editor.get_current_editor()
    }

    /// The script editor's current script, only when `editor` is its editor.
    /// godot-vim attaches to any CodeEdit (#6, #20); the Shader Editor's or an
    /// addon's text must never be written into the current script.
    pub(super) fn attached_script(editor: &Gd<CodeEdit>) -> Result<Gd<Script>, HostError> {
        let owner = current_script_editor_base().and_then(|base| base.get_base_editor());
        if !super::is_attached_owner(owner.map(|o| o.instance_id()), editor.instance_id()) {
            return Err(HostError::NotCurrentScript);
        }
        current_script().ok_or(HostError::NoFileName)
    }

    /// The live tree around one CodeEdit, for [`find_file_action`].
    pub(crate) struct GodotTree {
        editor: Gd<CodeEdit>,
        viewport: Gd<Viewport>,
        menus: Vec<Gd<MenuButton>>,
        settings: Option<Gd<EditorSettings>>,
    }

    impl GodotTree {
        pub(crate) fn new(editor: &Gd<CodeEdit>) -> Option<Self> {
            let viewport = editor.get_viewport()?;
            let menus = viewport
                .find_children_ex("*")
                .type_("MenuButton")
                .recursive(true)
                .owned(false)
                .done()
                .iter_shared()
                .filter_map(|node| node.try_cast::<MenuButton>().ok())
                .filter(|menu| menu.get_viewport().as_ref() == Some(&viewport))
                .collect();
            Some(Self {
                editor: editor.clone(),
                viewport,
                menus,
                settings: EditorInterface::singleton().get_editor_settings(),
            })
        }

        fn node(id: InstanceId) -> Option<Gd<Node>> {
            Gd::try_from_instance_id(id).ok()
        }

        fn menu(&self, id: InstanceId) -> Option<&Gd<MenuButton>> {
            self.menus.iter().find(|m| m.instance_id() == id)
        }

        pub(crate) fn viewport(&self) -> Gd<Viewport> {
            self.viewport.clone()
        }

        pub(crate) fn popup(&self, menu: InstanceId) -> Option<Gd<PopupMenu>> {
            self.menu(menu)?.get_popup()
        }
    }

    impl NodeTree for GodotTree {
        type Node = InstanceId;
        type Shortcut = Gd<Shortcut>;

        fn editor(&self) -> InstanceId {
            self.editor.instance_id()
        }

        fn focus_owner(&self) -> Option<InstanceId> {
            self.viewport.gui_get_focus_owner().map(|f| f.instance_id())
        }

        fn parent(&self, node: InstanceId) -> Option<InstanceId> {
            Self::node(node)?.get_parent().map(|p| p.instance_id())
        }

        fn kind(&self, node: InstanceId) -> NodeKind {
            match Self::node(node) {
                Some(n) if n.is_class("ScriptEditor") => NodeKind::ScriptEditor,
                Some(n) if n.is_class("TabContainer") => NodeKind::TabContainer,
                _ => NodeKind::Other,
            }
        }

        fn is_visible_in_tree(&self, node: InstanceId) -> bool {
            Self::node(node)
                .and_then(|n| n.try_cast::<godot::classes::CanvasItem>().ok())
                .is_some_and(|n| n.is_visible_in_tree())
        }

        fn menu_buttons(&self) -> Vec<InstanceId> {
            self.menus.iter().map(|m| m.instance_id()).collect()
        }

        fn is_disabled(&self, menu: InstanceId) -> bool {
            self.menu(menu).is_none_or(|m| m.is_disabled())
        }

        fn shortcut_context(&self, menu: InstanceId) -> Option<InstanceId> {
            self.menu(menu)?
                .get_shortcut_context()
                .map(|ctx| ctx.instance_id())
        }

        fn menu_items(&self, menu: InstanceId) -> Vec<(bool, Option<Gd<Shortcut>>)> {
            let Some(popup) = self.popup(menu) else {
                return Vec::new();
            };
            (0..popup.get_item_count())
                .map(|i| (popup.is_item_disabled(i), popup.get_item_shortcut(i)))
                .collect()
        }

        fn shortcut_name(&self, shortcut: &Gd<Shortcut>) -> String {
            shortcut.get_name().to_string()
        }

        fn editor_shortcut(&self, path: &str) -> Option<Gd<Shortcut>> {
            let mut settings = self.settings.clone()?;
            godot_calls::get_shortcut_quiet(&mut settings, path)
        }

        fn current_base_editor(&self, script_editor: InstanceId) -> Option<InstanceId> {
            Self::node(script_editor)?
                .try_cast::<ScriptEditor>()
                .ok()?
                .get_current_editor()?
                .get_base_editor()
                .map(|e| e.instance_id())
        }

        fn current_tab(&self, tabs: InstanceId) -> Option<InstanceId> {
            Self::node(tabs)?
                .try_cast::<TabContainer>()
                .ok()?
                .get_current_tab_control()
                .map(|c| c.instance_id())
        }
    }

    /// The `op` item of the File menu for `editor`'s tab: the popup to
    /// activate it on, the Shortcut, and the viewport for the fallback push.
    pub(crate) fn file_action(
        editor: &Gd<CodeEdit>,
        op: FileOp,
    ) -> Option<(Gd<PopupMenu>, Gd<Shortcut>, Gd<Viewport>)> {
        let tree = GodotTree::new(editor)?;
        let found = find_file_action(&tree, op)?;
        Some((tree.popup(found.menu)?, found.shortcut, tree.viewport()))
    }

    /// Whether `editor` is the script editor's current tab and its script
    /// has no file yet: Godot's Save would open a Save As dialog.
    pub(crate) fn is_unnamed_script(editor: &Gd<CodeEdit>) -> bool {
        let owner = current_script_editor_base().and_then(|base| base.get_base_editor());
        super::is_attached_owner(owner.map(|o| o.instance_id()), editor.instance_id())
            && EditorInterface::singleton()
                .get_script_editor()
                .and_then(|se| se.get_current_script())
                .is_some_and(|script| script.get_path().is_empty())
    }

    /// The file of the script editor tab `editor` is in, from the script
    /// list's selected item: its tooltip is the path of a saved file
    /// (`script_editor_plugin.cpp` `_update_script_names`).
    pub(crate) fn script_list_path(editor: &Gd<CodeEdit>) -> Option<String> {
        let mut at = editor.get_parent();
        let script_editor = loop {
            let node = at?;
            if node.clone().try_cast::<ScriptEditor>().is_ok() {
                break node;
            }
            at = node.get_parent();
        };
        script_editor
            .find_children_ex("*")
            .type_("ItemList")
            .recursive(true)
            .owned(false)
            .done()
            .iter_shared()
            .filter_map(|node| node.try_cast::<godot::classes::ItemList>().ok())
            .find_map(|list| {
                let selected = list.get_selected_items();
                let tooltip = list
                    .get_item_tooltip(*selected.as_slice().first()?)
                    .to_string();
                ["res://", "user://", "/"]
                    .iter()
                    .any(|p| tooltip.starts_with(p))
                    .then_some(tooltip)
            })
    }

    /// [`super::is_owner_current`] on the live tree.
    pub(crate) fn owner_current(editor: &Gd<CodeEdit>) -> bool {
        GodotTree::new(editor).is_some_and(|tree| super::is_owner_current(&tree))
    }

    /// The Save All item of Godot's script editor, whatever has focus:
    /// `PopupMenu.activate_item_by_event` reads neither focus nor
    /// visibility (`popup_menu.cpp`), and Save All acts on no one tab.
    pub(crate) fn save_all_action() -> Option<(Gd<PopupMenu>, Gd<Shortcut>)> {
        let iface = EditorInterface::singleton();
        let script_editor = iface.get_script_editor()?;
        let wanted = iface
            .get_editor_settings()
            .and_then(|mut s| godot_calls::get_shortcut_quiet(&mut s, FileOp::SaveAll.path()));
        script_editor
            .find_children_ex("*")
            .type_("MenuButton")
            .recursive(true)
            .owned(false)
            .done()
            .iter_shared()
            .filter_map(|node| node.try_cast::<MenuButton>().ok())
            .find_map(|menu| {
                let popup = menu.get_popup()?;
                let items = (0..popup.get_item_count())
                    .map(|i| (popup.is_item_disabled(i), popup.get_item_shortcut(i)));
                let shortcut = super::op_item(items, FileOp::SaveAll, wanted.as_ref(), |s| {
                    s.get_name().to_string()
                })?;
                Some((popup, shortcut))
            })
    }

    /// The file of the tab `editor` is in, any tab of the script or shader
    /// editor: the nearest TabContainer above it, and the file list next to
    /// it that names that tab.
    pub(crate) fn tab_file_path(editor: &Gd<CodeEdit>) -> Option<String> {
        let mut child: Gd<Node> = editor.clone().upcast();
        let tabs = loop {
            let parent = child.get_parent()?;
            if let Ok(tabs) = parent.clone().try_cast::<TabContainer>() {
                break tabs;
            }
            child = parent;
        };
        let tab = tabs.get_tab_idx_from_control(&child.try_cast::<Control>().ok()?);
        let tab = usize::try_from(tab).ok()?;
        let count = usize::try_from(tabs.get_tab_count()).ok()?;
        let mut scope = tabs.get_parent()?;
        for _ in 0..3 {
            if let Some(path) = list_path(&scope, &tabs, tab, count) {
                return Some(path);
            }
            scope = scope.get_parent()?;
        }
        None
    }

    fn list_path(
        scope: &Gd<Node>,
        tabs: &Gd<TabContainer>,
        tab: usize,
        count: usize,
    ) -> Option<String> {
        scope
            .find_children_ex("*")
            .type_("ItemList")
            .recursive(true)
            .owned(false)
            .done()
            .iter_shared()
            .filter(|node| !tabs.is_ancestor_of(node))
            .filter_map(|node| node.try_cast::<ItemList>().ok())
            .find_map(|list| {
                let metadata: Vec<Option<i64>> = (0..list.get_item_count())
                    .map(|i| list.get_item_metadata(i).try_to::<i64>().ok())
                    .collect();
                let row = super::file_list_row(&metadata, count, tab)?;
                let tooltip = list.get_item_tooltip(i32::try_from(row).ok()?).to_string();
                super::is_file_path(&tooltip).then_some(tooltip)
            })
    }

    /// The file `editor`'s tab saves to, when Godot's lists name one.
    pub(crate) fn own_file_path(editor: &Gd<CodeEdit>) -> Option<String> {
        super::attached_script_path(editor)
            .or_else(|| tab_file_path(editor))
            .or_else(|| script_list_path(editor))
    }

    /// The text of the file at `path` on disk; `None` when it cannot be read.
    pub(crate) fn disk_text(path: &str) -> Option<String> {
        if crate::host::file::is_godot_path(path) {
            if !FileAccess::file_exists(&GString::from(path)) {
                return None;
            }
            return read_via_godot(path).ok();
        }
        std::fs::read_to_string(path).ok()
    }

    /// The CodeEdit of every script, text and shader tab.
    fn tab_editors() -> Vec<Gd<CodeEdit>> {
        let Some(base) = EditorInterface::singleton().get_base_control() else {
            return Vec::new();
        };
        base.find_children_ex("*")
            .type_("CodeEdit")
            .recursive(true)
            .owned(false)
            .done()
            .iter_shared()
            .filter_map(|node| node.try_cast::<CodeEdit>().ok())
            // A CodeTextEditor holds the CodeEdit of every script, text and
            // shader tab; a visual shader's Expression node has none.
            .filter(|edit| {
                edit.get_parent()
                    .is_some_and(|p| p.is_class("CodeTextEditor"))
            })
            .collect()
    }

    /// The files of the script and shader editor tabs Godot shows unsaved.
    pub(crate) fn unsaved_tabs() -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for edit in tab_editors() {
            if edit.get_version() == edit.get_saved_version() {
                continue;
            }
            let name = tab_file_path(&edit).unwrap_or_else(|| "[No Name]".to_owned());
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// Every script, text and shader tab: its CodeEdit, its file (built-in
    /// scripts by their own path) and its saved version.
    pub(crate) fn open_tabs() -> Vec<(InstanceId, String, u32)> {
        tab_editors()
            .into_iter()
            .map(|edit| {
                let path = own_file_path(&edit).unwrap_or_else(|| "[No Name]".to_owned());
                (edit.instance_id(), path, edit.get_saved_version())
            })
            .collect()
    }

    /// Pushes the File menu's Close for `editor`'s tab at the end of the
    /// frame: Close frees `editor` at once, and the push runs this plugin's
    /// own `_input`, so neither may happen inside the key that asked for it.
    fn close_editor_tab(editor: &Gd<CodeEdit>) -> Result<(), HostError> {
        let Some((_, shortcut, mut viewport)) = file_action(editor, FileOp::Close) else {
            log::debug!("file::close refused: no File menu closes this editor");
            return Err(HostError::NotClosed);
        };
        // Shortcut::matches_event takes an InputEventShortcut carrying the
        // same object, whatever keys the user bound.
        let mut event = InputEventShortcut::new_gd();
        event.set_shortcut(&shortcut);
        viewport.call_deferred("push_input", &[event.to_variant(), false.to_variant()]);
        Ok(())
    }

    fn emit_name_changed() {
        if let Some(mut base) = current_script_editor_base() {
            let err = base.emit_signal(&StringName::from("name_changed"), &[]);
            if err != godot::global::Error::OK {
                log::warn!("Failed to emit 'name_changed' signal: {err:?}");
            }
        }
    }

    const MAX_READ_FILE_SIZE: usize = 10 * 1024 * 1024;

    fn read_via_godot(path: &str) -> Result<String, HostError> {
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

    impl<'a> EditorHost for GodotEditorHost<'a> {
        fn get_text(&self) -> String {
            crate::bridge::code_edit_ext::read_text(self.0).to_string()
        }

        fn current_script_path(&self) -> Option<String> {
            attached_script(self.0)
                .ok()
                .map(|s| s.get_path().to_string())
        }

        fn is_modified(&self) -> bool {
            self.0.get_version() != self.0.get_saved_version()
        }

        fn tag_saved_version(&mut self) {
            self.0.tag_saved_version();
        }

        fn set_text(&mut self, text: &str) {
            self.0.set_text(&GString::from(text));
        }

        fn close_tab(&mut self) -> Result<(), HostError> {
            close_editor_tab(self.0)
        }

        fn can_close(&self) -> Result<(), HostError> {
            file_action(self.0, FileOp::Close)
                .map(|_| ())
                .ok_or(HostError::NotClosed)
        }

        fn notify_name_changed(&self) {
            emit_name_changed();
        }

        fn save_script(&mut self, explicit_path: Option<&str>) -> Result<String, HostError> {
            let mut script =
                attached_script(self.0).inspect_err(|e| log::debug!("file::save refused: {e}"))?;

            let text = crate::bridge::code_edit_ext::read_text(self.0);
            script.set_source_code(&text);

            let save_path = match explicit_path {
                Some(p) => p.to_string(),
                None => {
                    let script_path = script.get_path().to_string();
                    if script_path.is_empty() {
                        return Err(HostError::NoFileName);
                    }
                    script_path
                }
            };

            let original_path = script.get_path().to_string();

            let err = ResourceSaver::singleton()
                .save_ex(&script)
                .path(&GString::from(&save_path))
                .done();
            if err != godot::global::Error::OK {
                return Err(HostError::WriteFailed {
                    path: VimString::from(&save_path),
                    detail: Some(VimString::from(format!("{err:?}"))),
                });
            }

            if save_path == original_path || explicit_path.is_none() {
                self.0.tag_saved_version();
                emit_name_changed();
            }
            log::info!("file::saved: {}", save_path);

            Ok(save_path)
        }

        fn open_script(&mut self, path: &str) -> Result<(), HostError> {
            let mut loader = ResourceLoader::singleton();
            let resource = loader.load_ex(&GString::from(path)).done();
            match resource {
                Some(res) => {
                    if let Ok(script) = res.try_cast::<Script>() {
                        EditorInterface::singleton().edit_script(&script);
                        Ok(())
                    } else {
                        Err(HostError::CantOpenFile {
                            path: VimString::from(path),
                            detail: Some(VimString::from("Resource is not a script")),
                        })
                    }
                }
                None => Err(HostError::CantOpenFile {
                    path: VimString::from(path),
                    detail: None,
                }),
            }
        }

        fn read_file(&self, path: &str) -> Result<String, HostError> {
            if crate::host::file::is_godot_path(path) {
                read_via_godot(path)
            } else {
                crate::host::file::check_fs_file_size(path)?;
                std::fs::read_to_string(path).map_err(|e| HostError::CantOpenFile {
                    path: VimString::from(path),
                    detail: Some(VimString::from(e.to_string())),
                })
            }
        }

        fn update_script_source(&mut self, text: &str) {
            if let Ok(mut script) = attached_script(self.0) {
                script.set_source_code(&GString::from(text));
            }
        }

        fn tab_file(&self) -> super::TabFile {
            tab_file(self.0)
        }

        fn update_shader_code(&mut self, path: &str, text: &str) -> Result<(), HostError> {
            let refused = || HostError::CantOpenFile {
                path: VimString::from(path),
                detail: Some(VimString::from("no open shader has this path")),
            };
            let resource = open_resource(path).ok_or_else(refused)?;
            let code = GString::from(text);
            match resource.try_cast::<Shader>() {
                Ok(mut shader) => shader.set_code(&code),
                Err(resource) => resource
                    .try_cast::<ShaderInclude>()
                    .map_err(|_| refused())?
                    .set_code(&code),
            }
            Ok(())
        }
    }

    /// The resource cached at `path`, the one an open editor edits.
    fn open_resource(path: &str) -> Option<Gd<godot::classes::Resource>> {
        let mut loader = ResourceLoader::singleton();
        let path = GString::from(path);
        if !loader.has_cached(&path) {
            return None;
        }
        loader.load(&path)
    }

    /// [`super::TabFile`] for `editor`: the script editor's current script,
    /// else the file its tab list names, told apart by the resource open
    /// at that path.
    fn tab_file(editor: &Gd<CodeEdit>) -> super::TabFile {
        use super::TabFile;
        let path = match attached_script(editor) {
            Ok(script) => {
                let path = script.get_path().to_string();
                return if crate::host::file::is_built_in(&path) {
                    TabFile::BuiltIn
                } else {
                    TabFile::Script(path)
                };
            }
            Err(_) => tab_file_path(editor).or_else(|| script_list_path(editor)),
        };
        let Some(path) = path else {
            return TabFile::Unknown;
        };
        if crate::host::file::is_built_in(&path) {
            return TabFile::BuiltIn;
        }
        match open_resource(&path) {
            Some(r) if r.is_class("Shader") || r.is_class("ShaderInclude") => TabFile::Shader(path),
            // A script tab that is not the current one: not restorable here.
            Some(r) if r.is_class("Script") => TabFile::Unknown,
            _ => TabFile::Text(path),
        }
    }
}

pub(crate) use godot_impl::{
    disk_text, file_action, is_unnamed_script, open_tabs, own_file_path, owner_current,
    save_all_action, unsaved_tabs, GodotEditorHost,
};

#[cfg(test)]
pub(super) mod mock {
    use super::{EditorHost, TabFile};
    use crate::host::error::HostError;
    use std::collections::HashMap;
    use vim_core::VimString;

    /// Lifecycle state of the mock buffer, replacing three booleans
    /// (`modified`, `saved`, `closed`) whose 8 combinations included 5
    /// illegal states (e.g. `modified=true, closed=true, saved=false`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(in crate::host) enum MockBufferState {
        /// Clean buffer — no unsaved changes, not yet saved or closed.
        Unmodified,
        /// Buffer has unsaved changes.
        Modified,
        /// `tag_saved_version()` was called — buffer is clean and persisted.
        Saved,
        /// `close_tab()` was called — buffer is gone.
        Closed,
    }

    /// Which CodeEdit the mock stands for.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(in crate::host) enum MockAttached {
        /// The script editor's current tab, editing `script_path`.
        ScriptTab,
        /// Any other CodeEdit (Shader Editor, addon). `script_path` is then
        /// the script editor's current script, a different file.
        Other,
    }

    /// Test double for `EditorHost`. All fields are public for direct scenario setup.
    pub(in crate::host) struct MockEditorHost {
        pub text: String,
        pub script_path: Option<String>,
        pub attached: MockAttached,
        pub buffer_state: MockBufferState,
        /// Audit trail: `true` if `tag_saved_version()` was ever called.
        /// Separate from `buffer_state` because a subsequent `close_tab()`
        /// transitions the state to `Closed`, losing the save information.
        pub save_called: bool,
        /// Override for `save_script()`. `None` = default behavior.
        pub save_result: Option<Result<String, HostError>>,
        /// Override for `open_script()`. `None` = default behavior.
        pub open_result: Option<Result<(), HostError>>,
        /// Virtual filesystem for `read_file()`.
        pub files: HashMap<String, String>,
        /// Records the path passed to `open_script()`.
        pub opened_path: Option<String>,
        /// Records the text passed to `update_script_source()`.
        pub script_source_updated: Option<String>,
        /// No File menu of Godot's would close this editor.
        pub close_refused: bool,
        /// Overrides the tab file the script fields imply.
        pub tab: Option<TabFile>,
        /// Records `update_shader_code()`: the path and the code.
        pub shader_code_updated: Option<(String, String)>,
    }

    impl MockEditorHost {
        pub fn new(text: &str, script_path: Option<&str>) -> Self {
            Self {
                text: text.to_string(),
                script_path: script_path.map(|s| s.to_string()),
                attached: MockAttached::ScriptTab,
                buffer_state: MockBufferState::Unmodified,
                save_called: false,
                save_result: None,
                open_result: None,
                files: HashMap::new(),
                opened_path: None,
                script_source_updated: None,
                close_refused: false,
                tab: None,
                shader_code_updated: None,
            }
        }

        /// A CodeEdit outside the script editor while `script_path` is the
        /// script editor's current script.
        pub fn other(text: &str, script_path: Option<&str>) -> Self {
            Self {
                attached: MockAttached::Other,
                ..Self::new(text, script_path)
            }
        }

        fn owns_script(&self) -> bool {
            self.attached == MockAttached::ScriptTab
        }
    }

    impl EditorHost for MockEditorHost {
        fn get_text(&self) -> String {
            self.text.clone()
        }

        fn current_script_path(&self) -> Option<String> {
            self.script_path.clone().filter(|_| self.owns_script())
        }

        fn is_modified(&self) -> bool {
            matches!(self.buffer_state, MockBufferState::Modified)
        }

        fn tag_saved_version(&mut self) {
            self.buffer_state = MockBufferState::Saved;
            self.save_called = true;
        }

        fn set_text(&mut self, text: &str) {
            self.text = text.to_string();
        }

        fn close_tab(&mut self) -> Result<(), HostError> {
            self.can_close()?;
            self.buffer_state = MockBufferState::Closed;
            Ok(())
        }

        fn can_close(&self) -> Result<(), HostError> {
            if self.close_refused {
                return Err(HostError::NotClosed);
            }
            Ok(())
        }

        fn notify_name_changed(&self) {
            // No-op: trait requires `&self` (matching Godot's signal API), so
            // we cannot track calls without interior mutability. The important
            // behaviors (save, close, tag_saved_version) are `&mut self` and
            // fully trackable.
        }

        fn save_script(&mut self, explicit_path: Option<&str>) -> Result<String, HostError> {
            if !self.owns_script() {
                return Err(HostError::NotCurrentScript);
            }
            if let Some(ref result) = self.save_result {
                let r = result.clone();
                if let Ok(saved_path) = &r {
                    // Mirror real behavior: only tag saved when saving to the
                    // script's own path (not when `:w other.gd`).
                    let is_same_path = self.script_path.as_deref() == Some(saved_path.as_str());
                    if is_same_path || explicit_path.is_none() {
                        self.buffer_state = MockBufferState::Saved;
                        self.save_called = true;
                    }
                }
                return r;
            }
            let path = match explicit_path {
                Some(p) => p.to_string(),
                None => match &self.script_path {
                    Some(sp) if !sp.is_empty() => sp.clone(),
                    _ => return Err(HostError::NoFileName),
                },
            };
            self.buffer_state = MockBufferState::Saved;
            self.save_called = true;
            Ok(path)
        }

        fn open_script(&mut self, path: &str) -> Result<(), HostError> {
            self.opened_path = Some(path.to_string());
            if let Some(ref result) = self.open_result {
                return result.clone();
            }
            Ok(())
        }

        fn read_file(&self, path: &str) -> Result<String, HostError> {
            if let Some(content) = self.files.get(path) {
                return Ok(content.clone());
            }
            // Non-Godot paths fall through to real filesystem so tests can
            // use actual temp files.
            if !path.starts_with("res://") && !path.starts_with("user://") {
                crate::host::file::check_fs_file_size(path)?;
                std::fs::read_to_string(path).map_err(|e| HostError::CantOpenFile {
                    path: VimString::from(path),
                    detail: Some(VimString::from(e.to_string())),
                })
            } else {
                Err(HostError::CantOpenFile {
                    path: VimString::from(path),
                    detail: None,
                })
            }
        }

        fn update_script_source(&mut self, text: &str) {
            if self.owns_script() {
                self.script_source_updated = Some(text.to_string());
            }
        }

        fn tab_file(&self) -> TabFile {
            if let Some(tab) = &self.tab {
                return tab.clone();
            }
            match self.current_script_path() {
                Some(path) if crate::host::file::is_built_in(&path) => TabFile::BuiltIn,
                Some(path) => TabFile::Script(path),
                None => TabFile::Unknown,
            }
        }

        fn update_shader_code(&mut self, path: &str, text: &str) -> Result<(), HostError> {
            if self.tab != Some(TabFile::Shader(path.to_owned())) {
                return Err(HostError::CantOpenFile {
                    path: VimString::from(path),
                    detail: None,
                });
            }
            self.shader_code_updated = Some((path.to_owned(), text.to_owned()));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        file_list_row, find_file_action, is_attached_owner, is_owner_current, op_item,
        set_trigger_from, trigger, FileOp, NodeKind, NodeTree, Trigger,
    };
    use godot::obj::InstanceId;
    use std::collections::HashMap;

    #[test]
    fn file_op_name_sets_and_paths_are_disjoint() {
        let ops = [FileOp::Save, FileOp::Close, FileOp::SaveAll];
        for a in ops {
            for b in ops.into_iter().filter(|&b| b != a) {
                assert!(
                    a.names().iter().all(|n| !b.names().contains(n)),
                    "{a:?} and {b:?} share a name"
                );
                assert_ne!(a.path(), b.path());
            }
        }
    }

    /// The script list keeps each row's tab index as metadata and may be
    /// sorted or filtered; the shader list has one row per tab, in order.
    #[test]
    fn a_file_list_row_names_its_tab() {
        let script_list = [Some(2), Some(0), Some(1)];
        assert_eq!(file_list_row(&script_list, 3, 0), Some(1));
        assert_eq!(file_list_row(&script_list, 3, 2), Some(0));
        let filtered = [Some(2)];
        assert_eq!(file_list_row(&filtered, 3, 0), None);
        let shader_list = [None, None];
        assert_eq!(file_list_row(&shader_list, 2, 1), Some(1));
        assert_eq!(
            file_list_row(&shader_list, 3, 1),
            None,
            "rows and tabs differ"
        );
        assert_eq!(file_list_row(&shader_list, 2, 2), None);
    }

    #[test]
    fn save_all_is_found_by_its_object_or_its_45_name() {
        let items = vec![(false, Some(1)), (true, Some(2)), (false, Some(3))];
        let name = |s: &u32| ["", "Save", "Save All", "Save All"][*s as usize].to_owned();
        assert_eq!(
            op_item(items.clone(), FileOp::SaveAll, Some(&3), name),
            Some(3)
        );
        assert_eq!(
            op_item(items.clone(), FileOp::SaveAll, None, name),
            Some(3),
            "the disabled item is skipped"
        );
        assert_eq!(op_item(items, FileOp::SaveAll, Some(&9), name), None);
    }

    #[test]
    fn filetrigger_argument_picks_the_delivery() {
        assert_eq!(trigger(), Trigger::Menu);
        assert!(set_trigger_from("bogus").is_none());
        assert_eq!(
            set_trigger_from(" push "),
            Some(":vimdebug filetrigger push")
        );
        assert_eq!(trigger(), Trigger::Push);
        assert!(set_trigger_from("menu").is_some());
        assert_eq!(trigger(), Trigger::Menu);
    }

    /// A Godot node tree made of plain data. Shortcuts are numbers with
    /// names; a menu item holds the number, so shared objects compare equal.
    #[derive(Default)]
    struct FakeTree {
        parent: Vec<Option<usize>>,
        kind: Vec<NodeKind>,
        visible: Vec<bool>,
        current: HashMap<usize, usize>,
        menus: Vec<usize>,
        disabled: Vec<usize>,
        context: HashMap<usize, usize>,
        items: HashMap<usize, Vec<(bool, Option<u32>)>>,
        names: HashMap<u32, &'static str>,
        settings: HashMap<&'static str, u32>,
        editor: usize,
        focus: Option<usize>,
    }

    impl FakeTree {
        fn add(&mut self, parent: Option<usize>, kind: NodeKind) -> usize {
            self.parent.push(parent);
            self.kind.push(kind);
            self.visible.push(true);
            self.parent.len() - 1
        }

        fn menu(&mut self, parent: usize, context: usize, items: &[u32]) -> usize {
            let menu = self.add(Some(parent), NodeKind::Other);
            self.menus.push(menu);
            self.context.insert(menu, context);
            self.items
                .insert(menu, items.iter().map(|&s| (false, Some(s))).collect());
            menu
        }

        fn shortcut(&mut self, id: u32, name: &'static str) -> u32 {
            self.names.insert(id, name);
            id
        }

        fn at(mut self, editor: usize) -> Self {
            self.editor = editor;
            self.focus = Some(editor);
            self
        }
    }

    impl NodeTree for FakeTree {
        type Node = usize;
        type Shortcut = u32;

        fn editor(&self) -> usize {
            self.editor
        }
        fn focus_owner(&self) -> Option<usize> {
            self.focus
        }
        fn parent(&self, node: usize) -> Option<usize> {
            self.parent[node]
        }
        fn kind(&self, node: usize) -> NodeKind {
            self.kind[node]
        }
        fn is_visible_in_tree(&self, node: usize) -> bool {
            let mut at = Some(node);
            while let Some(n) = at {
                if !self.visible[n] {
                    return false;
                }
                at = self.parent[n];
            }
            true
        }
        fn menu_buttons(&self) -> Vec<usize> {
            self.menus.clone()
        }
        fn is_disabled(&self, menu: usize) -> bool {
            self.disabled.contains(&menu)
        }
        fn shortcut_context(&self, menu: usize) -> Option<usize> {
            self.context.get(&menu).copied()
        }
        fn menu_items(&self, menu: usize) -> Vec<(bool, Option<u32>)> {
            self.items.get(&menu).cloned().unwrap_or_default()
        }
        fn shortcut_name(&self, shortcut: &u32) -> String {
            self.names[shortcut].to_owned()
        }
        fn editor_shortcut(&self, path: &str) -> Option<u32> {
            self.settings.get(path).copied()
        }
        fn current_base_editor(&self, script_editor: usize) -> Option<usize> {
            self.current.get(&script_editor).copied()
        }
        fn current_tab(&self, tabs: usize) -> Option<usize> {
            self.current.get(&tabs).copied()
        }
    }

    /// The nodes of one version's layout the rows below name.
    struct Layout {
        tree: FakeTree,
        script_edit: usize,
        script_menu: usize,
        shader_edit: usize,
        shader_menu: usize,
        script_save: u32,
        shader_save: u32,
        shader_close: u32,
    }

    /// 4.5 to 4.7: the script editor's File menu has the ScriptEditor as
    /// context (`script_editor_plugin.cpp` `file_menu->set_shortcut_context(this)`);
    /// the Shader Editor's File menu sits in the current TextShaderEditor's
    /// menu bar with `files_split` as context (`shader_editor_plugin.cpp`).
    /// On 4.5 the shader items are its own "Save File" and "Close File"; from
    /// 4.6 they are the shared `script_editor/save` and `close_file` objects,
    /// found by identity through `EditorSettings.get_shortcut`.
    fn layout_45_to_47(shared: bool) -> Layout {
        let mut t = FakeTree::default();
        let (save, save_all, close) = (
            t.shortcut(1, "Save"),
            t.shortcut(2, "Save All"),
            t.shortcut(3, "Close"),
        );
        let root = t.add(None, NodeKind::Other);
        let script_editor = t.add(Some(root), NodeKind::ScriptEditor);
        let menu_bar = t.add(Some(script_editor), NodeKind::Other);
        let script_menu = t.menu(menu_bar, script_editor, &[save, save_all, close]);
        let tabs = t.add(Some(script_editor), NodeKind::TabContainer);
        let script_tab = t.add(Some(tabs), NodeKind::Other);
        let script_edit = t.add(Some(script_tab), NodeKind::Other);
        t.current.insert(script_editor, script_edit);
        t.current.insert(tabs, script_tab);

        let dock = t.add(Some(root), NodeKind::Other);
        let files_split = t.add(Some(dock), NodeKind::Other);
        let shader_tabs = t.add(Some(files_split), NodeKind::TabContainer);
        let shader_tab = t.add(Some(shader_tabs), NodeKind::Other);
        let shader_bar = t.add(Some(shader_tab), NodeKind::Other);
        let (shader_save, shader_close) = if shared {
            t.settings.insert(FileOp::Save.path(), save);
            t.settings.insert(FileOp::Close.path(), close);
            t.settings.insert("script_editor/save_all", save_all);
            (save, close)
        } else {
            (t.shortcut(4, "Save File"), t.shortcut(5, "Close File"))
        };
        let shader_menu = t.menu(shader_bar, files_split, &[shader_save, shader_close]);
        let shader_edit = t.add(Some(shader_tab), NodeKind::Other);
        t.current.insert(shader_tabs, shader_tab);
        Layout {
            tree: t,
            script_edit,
            script_menu,
            shader_edit,
            shader_menu,
            script_save: save,
            shader_save,
            shader_close,
        }
    }

    /// 4.8 (seen on 4.8-dev7 and 4.8-rc1):
    /// both File menus sit in a `DocumentEditorContainer`, the script's under
    /// the `Script` main screen (a ScriptEditor), the shader's under the
    /// `Shader Editor` bottom panel, whose CodeEdit has no ScriptEditor
    /// ancestor. Both use the shared Shortcut objects.
    fn layout_48() -> Layout {
        let mut t = FakeTree::default();
        let (save, save_all, close) = (
            t.shortcut(1, "Save"),
            t.shortcut(2, "Save All"),
            t.shortcut(3, "Close"),
        );
        t.settings.insert(FileOp::Save.path(), save);
        t.settings.insert(FileOp::Close.path(), close);
        t.settings.insert("script_editor/save_all", save_all);
        let root = t.add(None, NodeKind::Other);
        let script_editor = t.add(Some(root), NodeKind::ScriptEditor);
        let script_docs = t.add(Some(script_editor), NodeKind::Other);
        let script_menu = t.menu(script_docs, script_docs, &[save, save_all, close]);
        let tabs = t.add(Some(script_docs), NodeKind::TabContainer);
        let script_tab = t.add(Some(tabs), NodeKind::Other);
        let script_edit = t.add(Some(script_tab), NodeKind::Other);
        t.current.insert(script_editor, script_edit);
        t.current.insert(tabs, script_tab);

        let dock = t.add(Some(root), NodeKind::Other);
        let shader_docs = t.add(Some(dock), NodeKind::Other);
        let shader_menu = t.menu(shader_docs, shader_docs, &[save, close]);
        let shader_tabs = t.add(Some(shader_docs), NodeKind::TabContainer);
        let shader_tab = t.add(Some(shader_tabs), NodeKind::Other);
        let shader_edit = t.add(Some(shader_tab), NodeKind::Other);
        t.current.insert(shader_tabs, shader_tab);
        Layout {
            tree: t,
            script_edit,
            script_menu,
            shader_edit,
            shader_menu,
            script_save: save,
            shader_save: save,
            shader_close: close,
        }
    }

    fn layouts() -> [(&'static str, Layout); 4] {
        [
            ("4.5", layout_45_to_47(false)),
            ("4.6", layout_45_to_47(true)),
            ("4.7", layout_45_to_47(true)),
            ("4.8", layout_48()),
        ]
    }

    #[test]
    fn script_tab_finds_the_script_editors_menu_on_every_version() {
        for (version, l) in layouts() {
            let tree = l.tree.at(l.script_edit);
            let found = find_file_action(&tree, FileOp::Save).expect(version);
            assert_eq!(
                (found.menu, found.shortcut),
                (l.script_menu, l.script_save),
                "{version}"
            );
            assert!(is_owner_current(&tree), "{version}");
        }
    }

    /// A shader's Save must never reach the script
    /// editor's menu, whose Save would write the script editor's current tab.
    #[test]
    fn shader_tab_finds_only_the_shader_menu_on_every_version() {
        for (version, l) in layouts() {
            let tree = l.tree.at(l.shader_edit);
            let save = find_file_action(&tree, FileOp::Save).expect(version);
            assert_eq!(
                (save.menu, save.shortcut),
                (l.shader_menu, l.shader_save),
                "{version}"
            );
            let close = find_file_action(&tree, FileOp::Close).expect(version);
            assert_eq!(
                (close.menu, close.shortcut),
                (l.shader_menu, l.shader_close),
                "{version}"
            );
            assert!(is_owner_current(&tree), "{version}");
        }
    }

    #[test]
    fn the_45_shader_menu_matches_by_its_own_names() {
        let l = layout_45_to_47(false);
        let tree = l.tree.at(l.shader_edit);
        let save = find_file_action(&tree, FileOp::Save).unwrap();
        assert_eq!(tree.shortcut_name(&save.shortcut), "Save File");
        let close = find_file_action(&tree, FileOp::Close).unwrap();
        assert_eq!(tree.shortcut_name(&close.shortcut), "Close File");
    }

    #[test]
    fn a_disabled_item_or_menu_is_never_found() {
        let l = layout_45_to_47(true);
        let mut tree = l.tree.at(l.script_edit);
        tree.items.get_mut(&l.script_menu).unwrap()[0].0 = true;
        assert!(find_file_action(&tree, FileOp::Save).is_none());
        assert!(find_file_action(&tree, FileOp::Close).is_some());
        tree.disabled.push(l.script_menu);
        assert!(find_file_action(&tree, FileOp::Close).is_none());
    }

    #[test]
    fn focus_outside_the_menus_context_finds_nothing() {
        let l = layout_45_to_47(true);
        let mut tree = l.tree.at(l.script_edit);
        tree.focus = Some(l.shader_edit);
        assert!(find_file_action(&tree, FileOp::Save).is_none());
        tree.focus = None;
        assert!(find_file_action(&tree, FileOp::Save).is_none());
    }

    /// Another script tab is current: Godot hides the target's tab, and the
    /// lookup finds nothing, so nothing is saved or closed.
    #[test]
    fn hidden_editor_finds_nothing() {
        for (version, l) in layouts() {
            let mut tree = l.tree.at(l.script_edit);
            let tab = tree.parent(l.script_edit).unwrap();
            let tabs = tree.parent(tab).unwrap();
            let other_tab = tree.add(Some(tabs), NodeKind::Other);
            let other_edit = tree.add(Some(other_tab), NodeKind::Other);
            tree.visible[tab] = false;
            tree.current.insert(tabs, other_tab);
            let script_editor = (0..tree.kind.len())
                .find(|&n| tree.kind[n] == NodeKind::ScriptEditor)
                .unwrap();
            tree.current.insert(script_editor, other_edit);
            assert!(find_file_action(&tree, FileOp::Save).is_none(), "{version}");
            assert!(
                find_file_action(&tree, FileOp::Close).is_none(),
                "{version}"
            );
            assert!(!is_owner_current(&tree), "{version}");
        }
    }

    #[test]
    fn script_editor_with_another_current_tab_is_refused() {
        let l = layout_45_to_47(true);
        let mut tree = l.tree.at(l.script_edit);
        let script_editor = tree.parent(l.script_menu).and_then(|b| tree.parent(b));
        tree.current.insert(script_editor.unwrap(), l.shader_edit);
        assert!(!is_owner_current(&tree));
    }

    /// The 4.8 shader editor has no ScriptEditor; a TabContainer showing
    /// another shader decides.
    #[test]
    fn shader_tab_not_shown_by_its_tab_container_is_refused() {
        let l = layout_48();
        let mut tree = l.tree.at(l.shader_edit);
        let tab = tree.parent(l.shader_edit).unwrap();
        let tabs = tree.parent(tab).unwrap();
        let other = tree.add(Some(tabs), NodeKind::Other);
        tree.current.insert(tabs, other);
        assert!(!is_owner_current(&tree));
    }

    #[test]
    fn attached_owner_only_when_ids_match() {
        let script_tab = InstanceId::from_i64(1);
        let shader = InstanceId::from_i64(2);
        assert!(is_attached_owner(Some(script_tab), script_tab));
        assert!(!is_attached_owner(Some(script_tab), shader));
        assert!(!is_attached_owner(None, script_tab));
    }
}
