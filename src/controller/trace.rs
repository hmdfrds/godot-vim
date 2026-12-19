//! `:vimdebug trace`: the last [`CAPACITY`] keys with their route, what
//! Godot was noted to do with them, what the pull that followed found, and
//! the caret before and after. Always on: a key costs one record write and
//! one `has_pending_mapping` check; a key passed to Godot also costs one
//! caret read in the pull after it and a search of the ring for its note
//! (newest first, so its own record). The other carets are the ones the
//! route and the entry's end read anyway.

use vim_core::keymap::{KeyClaim, KeyEvent};

use super::route::{HostKeyClass, KeyRoute, RouteFacts};
use super::sync::EditClass;

pub(crate) const CAPACITY: usize = 512;

/// A mapping prefix, and who holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Prefix {
    /// Godot typed it; the engine holds it aside until the next key.
    GodotTyped,
    /// The engine took it and waits for the rest of the mapping.
    EngineHeld,
}

/// What the pull after a key passed to Godot found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PullResult {
    /// The text is unchanged and the caret did not move.
    Nothing,
    /// The text is unchanged and the caret moved.
    Caret,
    Edit(EditClass),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Record {
    pub(crate) key: KeyEvent,
    pub(crate) route: KeyRoute,
    pub(crate) prefix: Option<Prefix>,
    /// The agreed version when the key went to Godot, and the note's seq.
    pub(crate) noted: Option<(u32, u64)>,
    pub(crate) pull: Option<PullResult>,
    pub(crate) caret_before: (i32, i32),
    pub(crate) caret_after: Option<(i32, i32)>,
}

impl Record {
    fn passed_to_godot(&self) -> bool {
        matches!(self.route, KeyRoute::Godot | KeyRoute::HostTypes(_))
    }

    fn line(&self) -> String {
        let route = match self.route {
            KeyRoute::Engine => "engine".to_owned(),
            KeyRoute::HostTypes(class) => format!(
                "godot types ({})",
                match class {
                    HostKeyClass::Typing => "typing",
                    HostKeyClass::Backspace => "backspace",
                    HostKeyClass::Move => "move",
                }
            ),
            KeyRoute::Godot => "godot".to_owned(),
            KeyRoute::Swallow => "swallowed".to_owned(),
        };
        let prefix = match self.prefix {
            None => "",
            Some(Prefix::GodotTyped) => ", prefix typed by Godot",
            Some(Prefix::EngineHeld) => ", prefix held by the engine",
        };
        let noted = self
            .noted
            .map_or_else(String::new, |(version, _)| format!(", noted at v{version}"));
        let pull = match self.pull {
            None if self.passed_to_godot() => ", not pulled yet".to_owned(),
            None => String::new(),
            Some(PullResult::Nothing) => ", pull: nothing".to_owned(),
            Some(PullResult::Caret) => ", pull: caret".to_owned(),
            Some(PullResult::Edit(class)) => format!(", pull: {class:?}"),
        };
        let (line, col) = self.caret_before;
        let after = self
            .caret_after
            .map_or_else(|| "?".to_owned(), |(l, c)| format!("{l}:{c}"));
        format!(
            "{} {route}{prefix}{noted}{pull}, caret {line}:{col} -> {after}",
            self.key
        )
    }
}

/// The ring of the last [`CAPACITY`] records, oldest overwritten.
#[derive(Debug)]
pub(crate) struct Trace {
    records: Box<[Option<Record>; CAPACITY]>,
    /// Records written since the last clear.
    written: usize,
}

impl Default for Trace {
    fn default() -> Self {
        Self {
            records: Box::new([None; CAPACITY]),
            written: 0,
        }
    }
}

impl Trace {
    pub(crate) fn push(&mut self, record: Record) {
        self.records[self.written % CAPACITY] = Some(record);
        self.written += 1;
    }

    fn latest_mut(&mut self) -> Option<&mut Record> {
        let last = self.written.checked_sub(1)?;
        self.records[last % CAPACITY].as_mut()
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// The records kept, oldest first.
    pub(crate) fn records(&self) -> impl Iterator<Item = &Record> {
        let kept = self.written.min(CAPACITY);
        (self.written - kept..self.written).filter_map(|i| self.records[i % CAPACITY].as_ref())
    }

    /// The key just routed to Godot was noted at `version`.
    pub(crate) fn note(&mut self, version: u32, seq: u64) {
        if let Some(r) = self.latest_mut() {
            if r.passed_to_godot() && r.noted.is_none() {
                r.noted = Some((version, seq));
            }
        }
    }

    /// The pull took the note `seq`.
    pub(crate) fn pulled(&mut self, seq: u64, pull: PullResult, caret: (i32, i32)) {
        // Newest first: the seq counts per attached editor, so it repeats.
        let kept = self.written.min(CAPACITY);
        let found = (self.written - kept..self.written).rev().find(|i| {
            self.records[i % CAPACITY].is_some_and(|r| r.noted.is_some_and(|(_, s)| s == seq))
        });
        if let Some(r) = found.and_then(|i| self.records[i % CAPACITY].as_mut()) {
            r.pull = Some(pull);
            r.caret_after = Some(caret);
        }
    }

    /// An entry ended: a key the engine ran is done.
    pub(crate) fn entry_ended(&mut self, caret: (i32, i32), pending_mapping: bool) {
        if let Some(r) = self.latest_mut() {
            if !r.passed_to_godot() && r.caret_after.is_none() {
                r.caret_after = Some(caret);
                if pending_mapping && r.route == KeyRoute::Engine {
                    r.prefix = Some(Prefix::EngineHeld);
                }
            }
        }
    }

    #[must_use]
    pub(crate) fn dump(&self) -> String {
        let mut out = format!(
            ":vimdebug trace, the last {} of {} keys, oldest first:",
            self.written.min(CAPACITY),
            self.written
        );
        for r in self.records() {
            out.push_str("\n  ");
            out.push_str(&r.line());
        }
        out
    }
}

/// The record for a key whose route was just decided (after
/// `route::note_prefix`).
#[must_use]
pub(crate) fn record(facts: &RouteFacts, route: KeyRoute, caret: (i32, i32)) -> Record {
    let typed_prefix = matches!(route, KeyRoute::HostTypes(_)) && facts.claim == KeyClaim::Prefix;
    Record {
        key: facts.key,
        route,
        prefix: typed_prefix.then_some(Prefix::GodotTyped),
        noted: None,
        pull: None,
        caret_before: caret,
        caret_after: None,
    }
}

/// `:vimdebug trace [clear]`, the part after `trace`: the status message,
/// and the dump for the Output panel.
pub(crate) fn command(trace: &mut Trace, arg: &str) -> Result<(String, Option<String>), String> {
    match arg.trim() {
        "" => {
            let shown = trace.written.min(CAPACITY);
            Ok((
                format!("trace: {shown} keys printed to Output"),
                Some(trace.dump()),
            ))
        }
        "clear" => {
            trace.clear();
            Ok(("trace cleared".to_owned(), None))
        }
        other => Err(format!("E474: Invalid argument: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine_key(c: char) -> Record {
        Record {
            key: KeyEvent::char(c),
            route: KeyRoute::Engine,
            prefix: None,
            noted: None,
            pull: None,
            caret_before: (0, 0),
            caret_after: None,
        }
    }

    #[test]
    fn the_ring_keeps_the_last_capacity_records() {
        let mut trace = Trace::default();
        for i in 0..CAPACITY + 3 {
            let mut r = engine_key('a');
            r.caret_before = (0, i32::try_from(i).unwrap_or(i32::MAX));
            trace.push(r);
        }
        let kept: Vec<_> = trace.records().map(|r| r.caret_before.1).collect();
        assert_eq!(kept.len(), CAPACITY);
        assert_eq!(kept[0], 3);
        assert_eq!(kept[CAPACITY - 1], i32::try_from(CAPACITY + 2).unwrap_or(0));
        assert!(trace
            .dump()
            .starts_with(":vimdebug trace, the last 512 of 515 keys"));
        trace.clear();
        assert_eq!(trace.records().count(), 0);
    }

    #[test]
    fn a_pull_fills_the_record_of_its_note() {
        let mut trace = Trace::default();
        let mut r = engine_key('x');
        r.route = KeyRoute::HostTypes(HostKeyClass::Typing);
        trace.push(r);
        trace.note(7, 1);
        trace.entry_ended((0, 0), false);
        assert_eq!(trace.records().next().and_then(|r| r.caret_after), None);
        trace.pulled(1, PullResult::Edit(EditClass::GodotTyping), (0, 1));
        assert_eq!(
            trace.records().next().map(Record::line).as_deref(),
            Some("x godot types (typing), noted at v7, pull: GodotTyping, caret 0:0 -> 0:1")
        );
    }
}
