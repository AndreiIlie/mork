use std::fmt;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use super::RECONNECT;
use super::running::Running;
use crate::clock;

const TIMED_OUT: i32 = 124;
const POLL: Duration = Duration::from_millis(100);

/// When a command's time is up, on the monotonic clock, and the limit it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::jobs) struct Deadline {
    at_ms: u64,
    limit_ms: u64,
}

impl Deadline {
    pub(super) fn after(limit: Duration) -> Self {
        let limit_ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
        Self { at_ms: clock::monotonic_ms().saturating_add(limit_ms), limit_ms }
    }

    /// Reads what `Display` writes, `<at_ms>:<limit_ms>`.
    pub(super) fn parse(text: &str) -> Option<Self> {
        let (at, limit) = text.split_once(':')?;
        Some(Self { at_ms: at.parse().ok()?, limit_ms: limit.parse().ok()? })
    }

    fn left(self) -> Duration {
        Duration::from_millis(self.at_ms.saturating_sub(clock::monotonic_ms()))
    }

    fn limit(self) -> String {
        match self.limit_ms {
            ms if ms >= 60_000 && ms.is_multiple_of(60_000) => format!("{}-minute", ms / 60_000),
            ms => format!("{ms} ms"),
        }
    }
}

impl fmt::Display for Deadline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.at_ms, self.limit_ms)
    }
}

/// How a command ended: its own exit, 124 included, is never taken for a timeout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::jobs) enum End {
    Exited(i32),
    TimedOut(Deadline),
}

impl End {
    pub(in crate::jobs) fn code(self) -> i32 {
        match self {
            Self::Exited(code) => code,
            Self::TimedOut(_) => TIMED_OUT,
        }
    }

    /// Says a timeout on stderr; an exit needs no words.
    pub(super) fn say(self) {
        if let Self::TimedOut(deadline) = self {
            eprintln!(
                "mork test: timed out: the command passed the {} limit and was stopped with everything it started (exit {TIMED_OUT})",
                deadline.limit()
            );
        }
    }
}

/// A running command, the deadline it has if any, and its end once known.
pub(super) struct Watch {
    running: Running,
    deadline: Option<Deadline>,
    end: Option<End>,
}

impl Watch {
    pub(super) fn new(running: Running, deadline: Option<Deadline>) -> Self {
        Self { running, deadline, end: None }
    }

    /// The command's end, a real exit before a timeout; a command past its deadline is stopped here.
    pub(super) fn poll(&mut self) -> Option<End> {
        if self.end.is_none() {
            self.end = self.running.exited().map(End::Exited);
        }
        if self.end.is_none()
            && let Some(deadline) = self.deadline.filter(|d| d.left().is_zero())
        {
            self.running.kill();
            self.end = Some(End::TimedOut(deadline));
        }
        self.end
    }

    /// How long to sleep before the next `poll`.
    pub(super) fn nap(&self) -> Duration {
        self.deadline.map_or(POLL, |d| d.left().min(POLL))
    }

    /// The pid to hand over: `None` once the command's end is known.
    pub(super) fn live(&mut self) -> Option<i32> {
        self.poll_bounded();
        self.end.is_none().then(|| self.running.pid())
    }

    /// Ends the command, unless it has a deadline and already ended: then its end.
    pub(super) fn stop(&mut self) -> Option<End> {
        self.poll_bounded();
        if self.end.is_none() {
            self.running.kill();
        }
        self.end
    }

    /// Sleeps for `time`, a bounded command still watched.
    pub(super) fn pause(&mut self, time: Duration) {
        let start = clock::instant();
        while let Some(left) = time.checked_sub(clock::elapsed(start)).filter(|l| !l.is_zero()) {
            self.poll_bounded();
            clock::sleep(self.step().min(left));
        }
    }

    /// Runs `ask`, which may block on Mork, while a bounded command is still watched. `None` when that command
    /// has ended and Mork hasn't answered within the reconnect time from `since`.
    pub(super) fn during<T: Send + 'static>(
        &mut self,
        since: Instant,
        ask: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        if self.deadline.is_none() {
            return Some(ask());
        }
        // Only the asking leaves this thread: the guard is killed when the thread that spawned it ends.
        let (tx, answer) = channel();
        std::thread::spawn(move || tx.send(ask()));
        loop {
            match answer.recv_timeout(self.step()) {
                Ok(v) => return Some(v),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.poll_bounded();
            if self.end.is_some() && clock::elapsed(since) >= RECONNECT {
                return None;
            }
        }
    }

    fn step(&self) -> Duration {
        if self.end.is_some() { POLL } else { self.nap() }
    }

    // A command without a deadline is polled only by `hold`, as it is handed over even once it ended.
    fn poll_bounded(&mut self) {
        if self.deadline.is_some() {
            self.poll();
        }
    }
}
