use std::collections::VecDeque;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};

const MAX_ENTRIES: usize = 500;
const MAX_TOASTS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug)]
pub struct Message {
    pub level: Level,
    pub text: String,
    pub at: DateTime<Local>,
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub id: u64,
    lifetime: Duration,
    pub level: Level,
    pub text: String,
    pub expires_at: Instant,
    was_shown: bool,
}

/// Session log plus the short-lived notifications shown over the workspace.
#[derive(Debug, Default)]
pub struct MessageLog {
    entries: VecDeque<Message>,
    toasts: Vec<Toast>,
    next_toast_id: u64,
    /// Left out before anybody could see them, since the last time there were none.
    missed: usize,
}

impl MessageLog {
    /// Records something the user can already see elsewhere on screen.
    pub fn log(&mut self, level: Level, text: impl Into<String>) {
        if self.entries.len() == MAX_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(Message {
            level,
            text: text.into(),
            at: Local::now(),
        });
    }

    /// Records it and also shows a toast, for outcomes with no visible place of their own.
    pub fn notify(&mut self, level: Level, text: impl Into<String>) {
        let text = text.into();
        self.log(level, text.clone());
        let seconds = match level {
            Level::Info | Level::Success => 4,
            Level::Warning | Level::Error => 9,
        };
        if self.toasts.len() == MAX_TOASTS {
            let oldest = self.toasts.remove(0);
            self.missed += usize::from(!oldest.was_shown);
        }
        self.next_toast_id += 1;
        self.toasts.push(Toast {
            id: self.next_toast_id,
            level,
            text,
            lifetime: Duration::from_secs(seconds),
            expires_at: Instant::now() + Duration::from_secs(seconds),
            was_shown: false,
        });
    }

    pub fn entries(&self) -> &VecDeque<Message> {
        &self.entries
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn dismiss(&mut self, toast_id: u64) {
        self.toasts.retain(|t| t.id != toast_id);
    }

    /// While they cannot be shown, their time does not pass.
    pub fn hold_toasts(&mut self, now: Instant) {
        for toast in &mut self.toasts {
            toast.expires_at = now + toast.lifetime;
        }
    }

    /// Drops expired toasts and returns the ones still visible.
    pub fn active_toasts(&mut self, now: Instant) -> &[Toast] {
        self.toasts.retain(|t| t.expires_at > now);
        for toast in &mut self.toasts {
            toast.was_shown = true;
        }
        if self.toasts.is_empty() {
            self.missed = 0;
        }
        &self.toasts
    }

    /// How many more there are, only in the log, while the last ones are on screen.
    pub fn missed_toasts(&self) -> usize {
        self.missed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_is_bounded_and_toasts_expire() {
        let mut log = MessageLog::default();
        for i in 0..MAX_ENTRIES + 10 {
            log.log(Level::Info, i.to_string());
        }
        assert_eq!(log.entries().len(), MAX_ENTRIES);
        assert_eq!(log.entries()[0].text, "10");

        log.notify(Level::Success, "ok");
        log.notify(Level::Error, "mal");
        let now = Instant::now();
        assert_eq!(log.active_toasts(now).len(), 2);
        assert_eq!(log.active_toasts(now + Duration::from_secs(5)).len(), 1);

        let later = now + Duration::from_secs(60);
        log.hold_toasts(later);
        assert_eq!(log.active_toasts(later + Duration::from_secs(8)).len(), 1);
        assert_eq!(log.active_toasts(later + Duration::from_secs(9)).len(), 0);
    }
}
