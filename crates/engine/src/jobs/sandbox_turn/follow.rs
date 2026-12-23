// Following the turn's Claude to its end: its stream kept, its input handed on, its end asked for, over as many
// sessions with Docker as it takes.

use std::io;
use std::sync::mpsc::TryRecvError;
use std::time::Duration;

use mork_types::sandbox::Task;

use super::api::Trouble;
use super::link::{Link, Said, chunk_of};
use super::{End, FIRST_WAIT, Turn};
use crate::clock;

const STEP: Duration = Duration::from_millis(50);
// How long a Claude may show no sign of a task whose delivery a broken session left open.
const UNCONFIRMED: Duration = Duration::from_secs(60);
const KILL_AFTER: Duration = Duration::from_secs(10);
const STOPPING: Duration = Duration::from_secs(2);
const SIGNALLED: i32 = 128;
const ASK_AGAIN: Duration = Duration::from_secs(1);

// How a session with the process ended.
enum Over {
    Exited(i32),
    Behind(Option<u64>),
    Dropped(String),
}

impl Turn {
    pub(super) fn follow(&mut self, process: &str) -> Result<i32, End> {
        let mut wait = FIRST_WAIT;
        loop {
            match self.standing() {
                Err(End::Lost(what)) => return self.gone(what),
                other => other?,
            }
            self.press(process);
            let before = self.record.file.sequence;
            let over = match self.api.running(process) {
                Ok(true) => self.session(process)?,
                Ok(false) => self.rest(process)?,
                Err(Trouble::Missing(_)) => {
                    return self.gone("Docker no longer knows the turn's Claude or its output".into());
                }
                Err(t) => Over::Dropped(t.words().to_owned()),
            };
            let why = match over {
                Over::Exited(code) => return self.finished(code),
                Over::Behind(oldest) => self.skip_lost(process, oldest)?,
                Over::Dropped(why) => Some(why),
            };
            if self.record.file.sequence > before {
                wait = FIRST_WAIT;
            }
            if let Some(why) = why {
                self.lost_touch(&why)?;
                self.pause(&mut wait)?;
            }
        }
    }

    // A reply that was kept stands, whatever became of its Claude since.
    fn gone(&self, what: String) -> Result<i32, End> {
        if self.record.seen.result { Ok(0) } else { Err(End::Lost(what)) }
    }

    fn finished(&mut self, code: i32) -> Result<i32, End> {
        self.record.save()?;
        if self.record.seen.result {
            return Ok(code);
        }
        if let Some(what) = self.giving_up.take() {
            return Err(End::Lost(what));
        }
        if self.end_asked() {
            return Ok(code);
        }
        if self.record.seen.gap {
            return Err(End::Lost("Claude ended, and its reply was in output Docker no longer has".into()));
        }
        if code > SIGNALLED {
            // A sandbox that stops ends its Claude first, and Docker shows it stopped a moment later.
            clock::sleep(STOPPING);
            self.standing()?;
            eprintln!("Claude was ended in the sandbox by a signal, with exit code {code}");
        }
        Ok(code)
    }

    // Goes on at the oldest output Docker still has; why it can't yet, when it can't.
    fn skip_lost(&mut self, process: &str, oldest: Option<u64>) -> io::Result<Option<String>> {
        let oldest = match oldest.map_or_else(|| self.api.oldest(process), |o| Ok(Some(o))) {
            Ok(o) => o.filter(|o| *o > self.record.file.sequence),
            Err(t) => return Ok(Some(t.words().to_owned())),
        };
        let Some(oldest) = oldest else { return Ok(Some("Docker refused to go on with the output".into())) };
        self.record.gap(oldest).map(|()| None)
    }

    // What an ended process left, read page by page.
    fn rest(&mut self, process: &str) -> io::Result<Over> {
        loop {
            let from = self.record.file.sequence;
            let page = match self.api.output(process, from) {
                Ok(p) => p,
                Err(Trouble::Behind) => return Ok(Over::Behind(None)),
                Err(t) => return Ok(Over::Dropped(t.words().to_owned())),
            };
            let oldest = page["retention"]["oldest_available_cursor"].as_str().and_then(|n| n.parse::<u64>().ok());
            if oldest.is_some_and(|o| o > from) {
                return Ok(Over::Behind(oldest));
            }
            self.in_touch()?;
            for chunk in page["chunks"].as_array().into_iter().flatten() {
                let Some(Said::Chunk { stdout, bytes, sequence }) = chunk_of(chunk) else {
                    return Ok(Over::Dropped("Docker sent a chunk Mork can't read".into()));
                };
                self.record.chunk(stdout, &bytes, sequence)?;
            }
            if self.record.file.sequence > from {
                continue;
            }
            let code = page["exited"]["exit_code"].as_i64().and_then(|c| i32::try_from(c).ok());
            return Ok(code.map_or_else(|| Over::Dropped("Docker didn't say how Claude ended".into()), Over::Exited));
        }
    }

    fn session(&mut self, process: &str) -> io::Result<Over> {
        let unsure = (self.record.file.task == Task::Sent).then(clock::instant);
        let mut link = match Link::open(&self.api, process, self.record.file.sequence) {
            Ok(link) => link,
            Err(Trouble::Behind) => return Ok(Over::Behind(None)),
            Err(t) => return Ok(Over::Dropped(t.words().to_owned())),
        };
        self.in_touch()?;
        let mut closed = false;
        loop {
            match link.next(STEP) {
                Said::Chunk { stdout, bytes, sequence } => self.record.chunk(stdout, &bytes, sequence)?,
                Said::Exited(code) => return Ok(Over::Exited(code)),
                Said::Behind(oldest) => return Ok(Over::Behind(oldest)),
                Said::Dropped(why) => return Ok(Over::Dropped(why)),
                Said::Nothing => self.record.settle()?,
            }
            if let Err(e) = self.hand_on(&mut link, &mut closed)? {
                return Ok(Over::Dropped(format!("the session with Docker broke: {e}")));
            }
            let silent = unsure.is_some_and(|since| clock::elapsed(since) > UNCONFIRMED);
            if silent && self.record.file.task == Task::Sent && self.giving_up.is_none() {
                let what = "the connection to Docker broke as the task was handed over, and Claude never began it";
                self.giving_up = Some(what.into());
            }
            self.press(process);
        }
    }

    // The outer error is this client's own, the inner one the session's.
    fn hand_on(&mut self, link: &mut Link, closed: &mut bool) -> io::Result<io::Result<()>> {
        loop {
            match self.input.try_recv() {
                Ok(line) => self.queue.push_back(line),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.input_over = true;
                    break;
                }
            }
        }
        // Taken off first: a line a breaking session may have delivered is never sent a second time.
        while let Some(line) = self.queue.pop_front() {
            if self.record.file.task == Task::None {
                self.record.file.task = Task::Sent;
                self.record.save()?;
            }
            if let Err(e) = link.line(&line) {
                return Ok(Err(e));
            }
        }
        if self.input_over && !*closed {
            *closed = true;
            return Ok(link.close_input());
        }
        Ok(Ok(()))
    }

    // Ends Claude alone, never what it left running: TERM once, then KILL until Docker shows it gone.
    fn press(&mut self, process: &str) {
        if !self.end_asked() {
            return;
        }
        let signal = match self.signalled {
            None => "term",
            Some((at, true)) if clock::elapsed(at) >= KILL_AFTER => "kill",
            Some((at, false)) if clock::elapsed(at) >= ASK_AGAIN => "term",
            Some(_) => return,
        };
        let done = self.api.signal(process, signal).is_ok();
        self.signalled = Some((clock::instant(), done));
    }
}
