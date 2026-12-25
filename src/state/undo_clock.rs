//! The clock undo nodes get their time from: seconds since the local midnight
//! of the day it was first read, so `:undolist` prints the time of day.

#[derive(Debug, Default)]
pub(crate) struct UndoClock {
    /// The Unix second of the first reading's local midnight.
    midnight: Option<u64>,
    last: u64,
    /// Seconds `:vimdebug clock +N` added.
    offset: u64,
}

impl UndoClock {
    /// Whether the next `tick` needs the time of day: only the first does.
    /// It is the costly read.
    pub(crate) const fn wants_time_of_day(&self) -> bool {
        self.midnight.is_none()
    }

    /// The time now, from the system's Unix second and, on the first
    /// reading, the seconds since local midnight. It never goes back when
    /// the system's clock does, and is never 0, which is "no time" to
    /// vim-core.
    pub(crate) fn tick(&mut self, unix: u64, of_day: Option<u64>) -> u64 {
        let midnight = *self
            .midnight
            .get_or_insert(unix.saturating_sub(of_day.unwrap_or(0)));
        let read = unix.saturating_sub(midnight).saturating_add(self.offset);
        self.last = self.last.max(read).max(1);
        self.last
    }

    /// `:vimdebug clock [+N]`, the part after `clock`: the message for the
    /// status bar, or the error. The next entry has the time moved on.
    pub(crate) fn command(&mut self, arg: &str) -> Result<String, String> {
        let arg = arg.trim();
        if !arg.is_empty() {
            let seconds = arg
                .strip_prefix('+')
                .filter(|digits| digits.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|digits| digits.parse::<u32>().ok())
                .ok_or_else(|| {
                    format!("E474: Invalid argument: {arg} (usage: :vimdebug clock [+SECONDS])")
                })?;
            self.offset = self.offset.saturating_add(seconds.into());
            self.last = self.last.saturating_add(seconds.into());
        }
        let (h, m, s) = (self.last / 3600, self.last / 60 % 60, self.last % 60);
        Ok(format!("clock {h:02}:{m:02}:{s:02} offset={}", self.offset))
    }
}
