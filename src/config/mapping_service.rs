//! High-level CRUD service for config-file mappings.
//!
//! Owns a [`ConfigDocument`] and exposes query/mutation methods that the
//! Mapping Dialog calls instead of manipulating config internals directly.
//! This decouples the UI layer from the config-file representation so that
//! the dialog imports only this module's public types.

use std::collections::HashMap;

use vim_core::grammar::MapModePrefix;
use vim_core::keymap::MappingKind;

use super::panelmap::{has_live_preset_line, PanelLine};
use super::parser;
use super::presets::{PresetDefinition, PRESETS};
use super::types::{
    mode_prefix_display, mode_prefixes_from_set, mode_set_from_prefix, ConfigDocument, ConfigLine,
    MappingPayload, ModeSet, PanelPayload, ParsedMapping,
};
use super::writer::{self, PRESET_BLOCK_TITLE};

// ─── View types ──────────────────────────────────────────────────────────

/// Indices into `ConfigDocument.lines` that form one visual row in the
/// user-mappings tree. Multiple config lines share a row when they have
/// the same LHS + RHS + Kind but different mode prefixes.
///
/// `pub(crate)` inner so the dialog can bridge to Godot's PackedInt64Array.
#[derive(Debug, Clone)]
pub(crate) struct MappingGroupId(pub(crate) Vec<usize>);

/// A row of the presets tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PresetId {
    /// Index into `ConfigDocument.lines` of a preset the file holds.
    Line(usize),
    /// Index into [`PRESETS`], for a file that holds no preset yet: the
    /// preset block is written only when one is toggled.
    Shipped(usize),
}

impl PresetId {
    /// As tree-item metadata: a line as itself, a shipped preset below zero.
    pub(crate) fn to_meta(self) -> i64 {
        match self {
            Self::Line(i) => i64::try_from(i).unwrap_or(i64::MAX),
            Self::Shipped(i) => -1 - i64::try_from(i).unwrap_or(i64::MAX - 1),
        }
    }

    pub(crate) fn from_meta(meta: i64) -> Self {
        match usize::try_from(meta) {
            Ok(i) => Self::Line(i),
            Err(_) => Self::Shipped(usize::try_from(-1 - meta).unwrap_or(usize::MAX)),
        }
    }
}

/// A visual row in the user-mappings tree, merging config lines that share
/// the same LHS + RHS + Kind into combined mode checkboxes.
#[derive(Debug, Clone)]
pub(crate) struct UserMappingRow {
    pub id: MappingGroupId,
    pub lhs: String,
    pub rhs: String,
    pub kind: MappingKind,
    pub modes: ModeSet,
}

/// A visual row in the presets tree.
#[derive(Debug, Clone)]
pub(crate) struct PresetRow {
    pub id: PresetId,
    pub lhs: String,
    pub rhs: String,
    pub modes_display: String,
    pub category: &'static str,
    pub enabled: bool,
}

// ─── Service ─────────────────────────────────────────────────────────────

/// High-level CRUD facade over a [`ConfigDocument`].
///
/// The Mapping Dialog holds `Option<MappingService>` and calls service
/// methods for every query and mutation. This keeps grouping logic, mode
/// reconciliation, and index management out of the UI layer.
pub(crate) struct MappingService {
    doc: ConfigDocument,
}

impl MappingService {
    // ── Constructors ─────────────────────────────────────────────────

    pub fn from_text(text: &str) -> Self {
        Self {
            doc: parser::parse_config(text),
        }
    }

    /// The file at `path` as `read` finds it. Takes no writer: opening never
    /// creates the file.
    pub fn open(path: &str, read: impl FnOnce(&str) -> Option<String>) -> Self {
        read(path).map_or_else(Self::for_missing_file, |text| Self::from_text(&text))
    }

    /// What the dialog edits when the config file does not exist: the header
    /// only, so the first edit writes that edit and nothing else (no leader,
    /// no `timeoutlen` over the Editor Setting).
    pub fn for_missing_file() -> Self {
        Self::from_text(&writer::generate_header())
    }

    pub fn to_text(&self) -> String {
        writer::serialize(&self.doc)
    }

    // ── Queries ──────────────────────────────────────────────────────

    /// Return grouped user mappings, optionally filtered by a case-insensitive
    /// search on LHS/RHS. Pass empty string for all.
    ///
    /// Lines sharing the same LHS + RHS + Kind merge into one row with
    /// combined mode booleans, preserving insertion order.
    pub fn user_mappings(&self, search: &str) -> Vec<UserMappingRow> {
        let search_lower = search.to_lowercase();
        let mut groups: Vec<UserMappingRow> = Vec::new();
        let mut index: HashMap<(String, String, MappingKind), usize> = HashMap::new();

        for (doc_idx, line) in self.doc.lines.iter().enumerate() {
            let ConfigLine::Mapping(payload) = line else {
                continue;
            };
            if payload.preset_id.is_some() {
                continue;
            }
            let MappingPayload {
                enabled, parsed, ..
            } = payload.as_ref();

            // Mode filtering is the caller's job (via `row_passes_mode_filter`).
            if !search_lower.is_empty()
                && !parsed.lhs.to_lowercase().contains(&search_lower)
                && !parsed.rhs.to_lowercase().contains(&search_lower)
            {
                continue;
            }

            let key = (parsed.lhs.clone(), parsed.rhs.clone(), parsed.kind);
            if let Some(&group_idx) = index.get(&key) {
                let group = &mut groups[group_idx];
                if *enabled {
                    group.modes |= mode_set_from_prefix(parsed.modes);
                }
                group.id.0.push(doc_idx);
            } else {
                let modes = if *enabled {
                    mode_set_from_prefix(parsed.modes)
                } else {
                    ModeSet::empty()
                };
                let group_idx = groups.len();
                index.insert(key, group_idx);
                groups.push(UserMappingRow {
                    id: MappingGroupId(vec![doc_idx]),
                    lhs: parsed.lhs.clone(),
                    rhs: parsed.rhs.clone(),
                    kind: parsed.kind,
                    modes,
                });
            }
        }

        groups
    }

    /// The file's presets, or every shipped preset, off, when it has none.
    pub fn preset_mappings(&self) -> Vec<PresetRow> {
        if !self.has_presets() {
            return PRESETS
                .iter()
                .enumerate()
                .map(|(i, preset)| {
                    let parsed = preset.to_parsed();
                    PresetRow {
                        id: PresetId::Shipped(i),
                        modes_display: mode_prefix_display(parsed.modes).to_string(),
                        lhs: parsed.lhs,
                        rhs: parsed.rhs,
                        category: preset.category,
                        enabled: false,
                    }
                })
                .collect();
        }
        let mut rows = Vec::new();

        for (doc_idx, line) in self.doc.lines.iter().enumerate() {
            let ConfigLine::Mapping(payload) = line else {
                continue;
            };
            if payload.preset_id.is_none() {
                continue;
            }
            let MappingPayload {
                enabled, parsed, ..
            } = payload.as_ref();

            let modes_display = mode_prefix_display(parsed.modes).to_string();

            let category = find_preset_category(parsed);

            rows.push(PresetRow {
                id: PresetId::Line(doc_idx),
                lhs: parsed.lhs.clone(),
                rhs: parsed.rhs.clone(),
                modes_display,
                category,
                enabled: *enabled,
            });
        }

        rows
    }

    pub fn timeoutlen(&self) -> Option<u32> {
        self.doc.timeoutlen()
    }

    // ── Mutations ────────────────────────────────────────────────────

    /// Add a new user mapping, defaulting to Normal mode. Call [`update_modes`]
    /// afterward to adjust mode checkboxes.
    pub fn add_mapping(&mut self, lhs: &str, rhs: &str, kind: MappingKind) {
        let parsed = ParsedMapping {
            lhs: lhs.to_string(),
            rhs: rhs.to_string(),
            modes: MapModePrefix::Normal,
            kind,
        };
        self.doc.add_user_mapping(parsed);
    }

    pub fn remove_mapping(&mut self, id: &MappingGroupId) {
        // Remove in reverse index order so earlier removals don't shift later indices.
        let mut sorted = id.0.clone();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        for idx in sorted {
            if idx < self.doc.lines.len() {
                self.doc.lines.remove(idx);
            }
        }
    }

    pub fn edit_lhs(&mut self, id: &MappingGroupId, new_lhs: &str) {
        for &idx in &id.0 {
            if let Some(ConfigLine::Mapping(payload)) = self.doc.lines.get_mut(idx) {
                payload.parsed.lhs = new_lhs.to_string();
            }
        }
    }

    pub fn edit_rhs(&mut self, id: &MappingGroupId, new_rhs: &str) {
        for &idx in &id.0 {
            if let Some(ConfigLine::Mapping(payload)) = self.doc.lines.get_mut(idx) {
                payload.parsed.rhs = new_rhs.to_string();
            }
        }
    }

    /// Reconcile mode checkboxes: replaces the group's config lines with one
    /// line per required Vim mode prefix. All-unchecked disables rather than
    /// deletes, preserving the mapping for re-enabling later.
    pub fn update_modes(&mut self, id: &MappingGroupId, modes: ModeSet) {
        let prefixes = mode_prefixes_from_set(modes);

        if prefixes.is_empty() {
            for &idx in &id.0 {
                if let Some(ConfigLine::Mapping(payload)) = self.doc.lines.get_mut(idx) {
                    payload.enabled = false;
                }
            }
            return;
        }

        let first_idx = id.0[0];
        let (lhs, rhs, kind) = match &self.doc.lines[first_idx] {
            ConfigLine::Mapping(payload) => (
                payload.parsed.lhs.clone(),
                payload.parsed.rhs.clone(),
                payload.parsed.kind,
            ),
            _ => return,
        };

        // Reverse order so earlier removals don't shift later indices.
        let mut sorted = id.0.clone();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        for &idx in &sorted {
            if idx < self.doc.lines.len() {
                self.doc.lines.remove(idx);
            }
        }

        // Clamp to len() in case removals shortened the vec past the original position.
        let insert_at = first_idx.min(self.doc.lines.len());
        for (i, &mode) in prefixes.iter().enumerate() {
            self.doc.lines.insert(
                insert_at + i,
                ConfigLine::Mapping(Box::new(MappingPayload {
                    preset_id: None,
                    enabled: true,
                    parsed: ParsedMapping {
                        lhs: lhs.clone(),
                        rhs: rhs.clone(),
                        modes: mode,
                        kind,
                    },
                })),
            );
        }
    }

    pub fn toggle_preset(&mut self, id: &PresetId, enabled: bool) {
        let index = match *id {
            PresetId::Line(index) => Some(index),
            PresetId::Shipped(shipped) => {
                let Some(preset) = PRESETS.get(shipped) else {
                    return;
                };
                if !self.has_presets() {
                    self.add_preset_block();
                }
                self.doc.lines.iter().position(|line| {
                    matches!(line, ConfigLine::Mapping(p)
                        if p.preset_id.is_some()
                            && p.parsed.lhs == preset.lhs
                            && p.parsed.rhs == preset.rhs)
                })
            }
        };
        if let Some(ConfigLine::Mapping(payload)) = index.and_then(|i| self.doc.lines.get_mut(i)) {
            payload.enabled = enabled;
        }
    }

    fn has_presets(&self) -> bool {
        self.doc
            .lines
            .iter()
            .any(|line| matches!(line, ConfigLine::Mapping(p) if p.preset_id.is_some()))
    }

    /// The generator's preset block, every preset off.
    fn add_preset_block(&mut self) {
        let lines = &mut self.doc.lines;
        if lines.last().is_some_and(|l| *l != ConfigLine::BlankLine) {
            lines.push(ConfigLine::BlankLine);
        }
        lines.push(ConfigLine::Comment(PRESET_BLOCK_TITLE.to_owned()));
        lines.extend(PRESETS.iter().map(|preset| {
            ConfigLine::Mapping(Box::new(MappingPayload {
                preset_id: Some(String::new()),
                enabled: false,
                parsed: preset.to_parsed(),
            }))
        }));
    }

    pub fn set_timeoutlen(&mut self, ms: u32) {
        self.doc.set_timeoutlen(ms);
    }

    /// The Panel keys checkbox: on when the file has a live `panelmap
    /// preset`, judged on the text as the upgrade notice judges it.
    pub fn panel_keys(&self) -> PanelKeys {
        let on = has_live_preset_line(&self.to_text());
        let mut without = Self {
            doc: self.doc.clone(),
        };
        without.remove_preset_lines();
        PanelKeys {
            on,
            // A form the dialog does not parse, such as `set so=5 | panelmap
            // preset`, keeps the preset on after the dialog's lines go.
            editable: !has_live_preset_line(&without.to_text()),
        }
    }

    /// Add or remove the `panelmap preset` line. Adding turns on a disabled
    /// one or the template's commented one in place, else appends it.
    pub fn set_panel_keys(&mut self, on: bool) {
        if !on {
            self.remove_preset_lines();
            return;
        }
        if self.panel_keys().on {
            return;
        }
        let lines = &mut self.doc.lines;
        let disabled = lines.iter().position(
            |l| matches!(l, ConfigLine::PanelMap(p) if !p.enabled && p.parsed == PanelLine::Preset),
        );
        let template = || {
            lines.iter().position(
                |l| matches!(l, ConfigLine::Comment(c) if c.trim() == TEMPLATE_PRESET_COMMENT),
            )
        };
        let line = ConfigLine::PanelMap(Box::new(PanelPayload {
            enabled: true,
            parsed: PanelLine::Preset,
        }));
        match disabled.or_else(template) {
            Some(index) => lines[index] = line,
            None => lines.push(line),
        }
    }

    fn remove_preset_lines(&mut self) {
        self.doc.lines.retain(
            |l| !matches!(l, ConfigLine::PanelMap(p) if p.enabled && p.parsed == PanelLine::Preset),
        );
    }
}

/// The commented line `:mkvimrc`'s template carries.
const TEMPLATE_PRESET_COMMENT: &str = "\" panelmap preset";

/// What the Panel keys checkbox shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PanelKeys {
    pub on: bool,
    /// False when unticking could not turn the preset off.
    pub editable: bool,
}

// ─── Helpers ─────────────────────────────────────────────────────────────

/// Falls back to "Custom" if no static preset matches (e.g., user manually
/// edited the config file to add a preset-tagged mapping we don't ship).
fn find_preset_category(parsed: &ParsedMapping) -> &'static str {
    PRESETS
        .iter()
        .find(|p| p.lhs == parsed.lhs && p.rhs == parsed.rhs)
        .map_or("Custom", |p: &PresetDefinition| p.category)
}

/// Check whether a [`UserMappingRow`] passes a mode-filter dropdown index.
///
/// Filter indices: 0 = All Modes, 1 = Normal, 2 = Insert, 3 = Visual,
/// 4 = Operator, 5 = Command.
pub(crate) fn row_passes_mode_filter(row: &UserMappingRow, filter_idx: i32) -> bool {
    match filter_idx {
        0 => true,
        1 => row.modes.contains(ModeSet::NORMAL),
        2 => row.modes.contains(ModeSet::INSERT),
        3 => row.modes.contains(ModeSet::VISUAL),
        4 => row.modes.contains(ModeSet::OPERATOR),
        5 => row.modes.contains(ModeSet::COMMAND),
        _ => true,
    }
}

// ─── Tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_config() -> &'static str {
        "\
\" GodotVim Configuration
let mapleader = \" \"
set timeoutlen=500

\" --- User Mappings ---
nnoremap jk <Esc>
inoremap jk <Esc>
nnoremap <Leader>w :save<CR>

\" --- Presets ---
\" preset:enabled
nnoremap <Space>w :save<CR>
\" preset:disabled
\" inoremap jj <Esc>
"
    }

    #[test]
    fn from_text_parses_correctly() {
        let svc = MappingService::from_text(sample_config());
        let users = svc.user_mappings("");
        // jk <Esc> noremap groups into one row (nnoremap + inoremap).
        // <Leader>w :save<CR> is a second row.
        assert_eq!(users.len(), 2);
    }

    #[test]
    fn user_mappings_groups_by_lhs_rhs_kind() {
        let svc = MappingService::from_text(sample_config());
        let users = svc.user_mappings("");
        let jk_row = &users[0];
        assert_eq!(jk_row.lhs, "jk");
        assert_eq!(jk_row.rhs, "<Esc>");
        assert!(jk_row.modes.contains(ModeSet::NORMAL));
        assert!(jk_row.modes.contains(ModeSet::INSERT));
        assert!(!jk_row.modes.contains(ModeSet::VISUAL));
        assert!(!jk_row.modes.contains(ModeSet::OPERATOR));
        assert!(!jk_row.modes.contains(ModeSet::COMMAND));
        // Two doc lines contribute to this group.
        assert_eq!(jk_row.id.0.len(), 2);
    }

    #[test]
    fn user_mappings_search_filter() {
        let svc = MappingService::from_text(sample_config());
        let filtered = svc.user_mappings("leader");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].lhs, "<Leader>w");
    }

    #[test]
    fn preset_mappings_returns_presets() {
        let svc = MappingService::from_text(sample_config());
        let presets = svc.preset_mappings();
        assert_eq!(presets.len(), 2);
        assert!(presets[0].enabled);
        assert!(!presets[1].enabled);
    }

    #[test]
    fn add_mapping_appends() {
        let mut svc = MappingService::from_text(sample_config());
        let before = svc.user_mappings("").len();
        svc.add_mapping("gj", "j", MappingKind::Recursive);
        let after = svc.user_mappings("").len();
        assert_eq!(after, before + 1);

        let last = svc.user_mappings("").pop().unwrap();
        assert_eq!(last.lhs, "gj");
        assert_eq!(last.rhs, "j");
        assert_eq!(last.kind, MappingKind::Recursive);
    }

    #[test]
    fn remove_mapping_removes_all_group_lines() {
        let mut svc = MappingService::from_text(sample_config());
        let users = svc.user_mappings("");
        let jk_id = users[0].id.clone();
        assert_eq!(jk_id.0.len(), 2); // Two doc lines for jk.

        svc.remove_mapping(&jk_id);
        let after = svc.user_mappings("");
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].lhs, "<Leader>w");
    }

    #[test]
    fn edit_lhs_updates_all_group_lines() {
        let mut svc = MappingService::from_text(sample_config());
        let users = svc.user_mappings("");
        let jk_id = users[0].id.clone();
        svc.edit_lhs(&jk_id, "kj");

        let after = svc.user_mappings("");
        assert_eq!(after[0].lhs, "kj");
    }

    #[test]
    fn edit_rhs_updates_all_group_lines() {
        let mut svc = MappingService::from_text(sample_config());
        let users = svc.user_mappings("");
        let jk_id = users[0].id.clone();
        svc.edit_rhs(&jk_id, "<C-c>");

        let after = svc.user_mappings("");
        assert_eq!(after[0].rhs, "<C-c>");
    }

    #[test]
    fn update_modes_all_unchecked_disables() {
        let mut svc = MappingService::from_text(sample_config());
        let users = svc.user_mappings("");
        let jk_id = users[0].id.clone();

        svc.update_modes(&jk_id, ModeSet::empty());

        // All modes unchecked: row still exists but modes is empty.
        let after = svc.user_mappings("");
        let jk = &after[0];
        assert!(jk.modes.is_empty());
    }

    #[test]
    fn update_modes_changes_prefixes() {
        let mut svc = MappingService::from_text(sample_config());
        let users = svc.user_mappings("");
        let jk_id = users[0].id.clone();

        // Change from N+I to N+V+O (which collapses to All).
        svc.update_modes(&jk_id, ModeSet::NVO);

        let after = svc.user_mappings("");
        let jk = &after[0];
        assert!(jk.modes.contains(ModeSet::NORMAL));
        assert!(!jk.modes.contains(ModeSet::INSERT));
        assert!(jk.modes.contains(ModeSet::VISUAL));
        assert!(jk.modes.contains(ModeSet::OPERATOR));
        assert!(!jk.modes.contains(ModeSet::COMMAND));
    }

    #[test]
    fn toggle_preset() {
        let mut svc = MappingService::from_text(sample_config());
        let presets = svc.preset_mappings();
        assert!(presets[0].enabled);

        svc.toggle_preset(&presets[0].id, false);

        let after = svc.preset_mappings();
        assert!(!after[0].enabled);
    }

    #[test]
    fn timeoutlen_read_and_write() {
        let mut svc = MappingService::from_text(sample_config());
        assert_eq!(svc.timeoutlen(), Some(500));

        svc.set_timeoutlen(2000);
        assert_eq!(svc.timeoutlen(), Some(2000));
    }

    fn has_leader_or_timeout(text: &str) -> bool {
        text.contains("mapleader") || text.contains("timeoutlen")
    }

    /// The dialog's file I/O over an in-memory store: `open` reads, a save
    /// writes `to_text()`.
    #[derive(Default)]
    struct Store(std::cell::RefCell<HashMap<String, String>>);

    impl Store {
        fn open(&self, path: &str) -> MappingService {
            MappingService::open(path, |p| self.0.borrow().get(p).cloned())
        }
        fn save(&self, path: &str, svc: &MappingService) {
            self.0.borrow_mut().insert(path.to_owned(), svc.to_text());
        }
        fn get(&self, path: &str) -> Option<String> {
            self.0.borrow().get(path).cloned()
        }
    }

    const USER: &str = "user://.godot-vimrc";

    #[test]
    fn opening_a_missing_file_leaves_no_file_and_an_edit_writes_only_itself() {
        let store = Store::default();
        let mut svc = store.open(USER);
        assert_eq!(store.get(USER), None);
        svc.add_mapping("jk", "<Esc>", MappingKind::NonRecursive);
        store.save(USER, &svc);
        let text = store.get(USER).unwrap();
        assert_eq!(
            text,
            format!("{}nnoremap jk <Esc>\n", writer::generate_header())
        );
        assert!(!has_leader_or_timeout(&text), "{text}");
    }

    #[test]
    fn opening_an_existing_file_reads_it() {
        let store = Store::default();
        store
            .0
            .borrow_mut()
            .insert(USER.into(), sample_config().into());
        let svc = store.open(USER);
        assert_eq!(svc.to_text(), sample_config());
        assert_eq!(svc.timeoutlen(), Some(500));
    }

    fn tick(store: &Store, path: &str, on: bool) -> String {
        let mut svc = store.open(path);
        svc.set_panel_keys(on);
        store.save(path, &svc);
        assert_eq!(store.open(path).panel_keys().on, on);
        store.get(path).unwrap()
    }

    #[test]
    fn ticking_panel_keys_on_a_missing_file_writes_the_header_and_the_line_only() {
        let store = Store::default();
        assert!(!store.open(USER).panel_keys().on);
        let text = tick(&store, USER, true);
        assert_eq!(
            text,
            format!("{}panelmap preset\n", writer::generate_header())
        );
        assert!(!has_leader_or_timeout(&text), "{text}");
        assert!(!text.contains(PRESET_BLOCK_TITLE), "{text}");
        let text = tick(&store, USER, false);
        assert_eq!(text, writer::generate_header());
    }

    #[test]
    fn panel_keys_round_trip_on_an_existing_file_touches_only_the_line() {
        let store = Store::default();
        store
            .0
            .borrow_mut()
            .insert(USER.into(), sample_config().into());
        let on = tick(&store, USER, true);
        assert_eq!(on, format!("{}panelmap preset\n", sample_config()));
        // Ticking again adds no second line.
        assert_eq!(tick(&store, USER, true), on);
        assert_eq!(tick(&store, USER, false), sample_config());
    }

    #[test]
    fn ticking_panel_keys_uses_the_templates_commented_line_in_place() {
        let template = writer::generate_default_config(PRESETS);
        let store = Store::default();
        store.0.borrow_mut().insert(USER.into(), template.clone());
        let on = tick(&store, USER, true);
        assert_eq!(
            on,
            template.replace("\n\" panelmap preset\n", "\npanelmap preset\n")
        );
        let off = tick(&store, USER, false);
        assert_eq!(off, template.replace("\n\" panelmap preset\n", "\n"));
    }

    #[test]
    fn ticking_panel_keys_turns_a_disabled_line_back_on() {
        let mut svc = MappingService::from_text("\" disabled: panelmap preset\nset so=5\n");
        assert!(!svc.panel_keys().on);
        svc.set_panel_keys(true);
        assert_eq!(svc.to_text(), "panelmap preset\nset so=5\n");
    }

    #[test]
    fn a_preset_line_the_dialog_cannot_remove_greys_the_checkbox() {
        for text in ["set so=5 | panelmap preset\n", ":panelmap preset\n"] {
            let mut svc = MappingService::from_text(text);
            assert_eq!(
                svc.panel_keys(),
                PanelKeys {
                    on: true,
                    editable: false
                },
                "{text}"
            );
            svc.set_panel_keys(true);
            assert_eq!(svc.to_text(), text);
        }
        let svc = MappingService::from_text("panelmap preset\n");
        assert_eq!(
            svc.panel_keys(),
            PanelKeys {
                on: true,
                editable: true
            }
        );
    }

    #[test]
    fn a_missing_file_is_edited_as_the_header_alone() {
        let svc = MappingService::for_missing_file();
        assert_eq!(svc.to_text(), writer::generate_header());
        assert_eq!(svc.timeoutlen(), None);
        assert!(svc.user_mappings("").is_empty());
    }

    #[test]
    fn a_file_without_presets_offers_every_shipped_preset_off() {
        for svc in [
            MappingService::for_missing_file(),
            MappingService::from_text("set so=5\n"),
        ] {
            let rows = svc.preset_mappings();
            assert_eq!(rows.len(), PRESETS.len());
            assert!(rows.iter().all(|r| !r.enabled));
            assert_eq!(rows[1].id, PresetId::Shipped(1));
            assert_eq!(rows[1].lhs, PRESETS[1].lhs);
            assert_eq!(rows[1].category, PRESETS[1].category);
        }
    }

    #[test]
    fn toggling_a_shipped_preset_writes_the_block_with_that_one_on() {
        let mut svc = MappingService::for_missing_file();
        let row = svc.preset_mappings()[2].clone();
        svc.toggle_preset(&row.id, true);
        let text = svc.to_text();
        assert!(!has_leader_or_timeout(&text), "{text}");
        assert!(text.starts_with(&writer::generate_header()), "{text}");
        assert!(text.contains(PRESET_BLOCK_TITLE), "{text}");
        let rows = svc.preset_mappings();
        assert_eq!(rows.len(), PRESETS.len());
        assert!(matches!(rows[2].id, PresetId::Line(_)));
        let on: Vec<_> = rows.iter().filter(|r| r.enabled).map(|r| &r.lhs).collect();
        assert_eq!(on, [&row.lhs]);
        // The written block reads back as the same presets.
        let reread = MappingService::from_text(&text).preset_mappings();
        assert_eq!(reread.len(), PRESETS.len());
        assert!(reread[2].enabled);
    }

    #[test]
    fn a_preset_block_goes_after_the_users_lines_behind_a_blank() {
        let mut svc = MappingService::from_text("set so=5\n");
        svc.toggle_preset(&PresetId::Shipped(0), true);
        let text = svc.to_text();
        assert!(
            text.starts_with(&format!("set so=5\n\n{PRESET_BLOCK_TITLE}\n")),
            "{text}"
        );
    }

    #[test]
    fn preset_ids_survive_tree_metadata() {
        for id in [
            PresetId::Line(0),
            PresetId::Line(41),
            PresetId::Shipped(0),
            PresetId::Shipped(7),
        ] {
            assert_eq!(PresetId::from_meta(id.to_meta()), id);
        }
        assert_eq!(PresetId::Shipped(0).to_meta(), -1);
    }

    #[test]
    fn to_text_roundtrips() {
        let svc = MappingService::from_text(sample_config());
        let text = svc.to_text();
        let svc2 = MappingService::from_text(&text);
        let users1 = svc.user_mappings("");
        let users2 = svc2.user_mappings("");
        assert_eq!(users1.len(), users2.len());
        for (a, b) in users1.iter().zip(users2.iter()) {
            assert_eq!(a.lhs, b.lhs);
            assert_eq!(a.rhs, b.rhs);
            assert_eq!(a.kind, b.kind);
            assert_eq!(a.modes, b.modes);
        }
    }

    #[test]
    fn row_passes_mode_filter_all() {
        let row = UserMappingRow {
            id: MappingGroupId(vec![0]),
            lhs: "x".into(),
            rhs: "y".into(),
            kind: MappingKind::NonRecursive,
            modes: ModeSet::NORMAL,
        };
        assert!(row_passes_mode_filter(&row, 0)); // All modes
        assert!(row_passes_mode_filter(&row, 1)); // Normal
        assert!(!row_passes_mode_filter(&row, 2)); // Insert
    }
}
