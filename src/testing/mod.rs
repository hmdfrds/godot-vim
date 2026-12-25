//! Test infrastructure for the bridge layer. Provides `MockTextEdit` (a pure-Rust
//! stand-in for Godot's CodeEdit), `MockHost` (vim-core's engine on top of it,
//! through the production dispatch), and integration tests that verify effect
//! handlers produce correct text/cursor/selection state without Godot runtime.

#[cfg(test)]
mod mock_text_edit;

#[cfg(test)]
mod mock_host;

#[cfg(test)]
mod bridge_tests;

#[cfg(test)]
mod cmdline_judge_tests;

#[cfg(test)]
mod history_tests;

#[cfg(test)]
mod indent_tests;

#[cfg(test)]
mod editor_keys_tests;

#[cfg(test)]
mod sync_tests;

#[cfg(test)]
mod godot_typing_tests;

#[cfg(test)]
mod view_tests;

#[cfg(test)]
mod multi_cursor_tests;

#[cfg(test)]
mod undo_rules_tests;

#[cfg(test)]
mod undo_clock_tests;

#[cfg(test)]
mod undo_trace_tests;

#[cfg(test)]
mod undo_journal_tests;

#[cfg(test)]
mod undo_landing_tests;
#[cfg(test)]
mod undo_split_tests;

#[cfg(test)]
mod undo_random_tests;

#[cfg(test)]
mod corpus_tests;

#[cfg(test)]
mod suite_cases_tests;

#[cfg(test)]
pub(crate) mod source_scan;

#[cfg(test)]
pub(crate) use mock_text_edit::{GodotTypes, MockTextEdit};

#[cfg(test)]
pub(crate) use mock_host::Harness;
