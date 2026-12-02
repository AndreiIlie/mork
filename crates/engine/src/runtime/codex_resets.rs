// The announced Codex resets feed (fac-843): read 5 s after start, then every 30 minutes, each read on a thread of
// its own so the engine never waits on it. A failed read is logged and changes nothing.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use mork_core::agents::resets::FEED_POOL;
use mork_core::decide::Event;
use mork_types::usage::ResetEntry;

use super::{Engine, Phase};
use crate::clock;

const FIRST: Duration = Duration::from_secs(5);
const EVERY: Duration = Duration::from_secs(30 * 60);

type Read = Result<Option<ResetEntry>, String>;

/// The feed's poll: when the next read is due, and the read under way.
#[derive(Debug, Default)]
pub struct Poller {
    due: Option<Instant>,
    running: Option<Receiver<Read>>,
}

impl Engine {
    pub(super) fn poll_codex_resets(&mut self) {
        if let Some(rx) = &self.codex_resets.running {
            let read = match rx.try_recv() {
                Ok(read) => read,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err("the read's thread ended with no answer".into()),
            };
            self.codex_resets.running = None;
            match read {
                Ok(entry) => {
                    self.apply(&Event::FeedReset { pool: FEED_POOL.to_owned(), entry });
                }
                Err(e) => self.log(&format!("codex resets feed: {e}")),
            }
            return;
        }
        let url = &self.ctx.config.mork.codex_resets_url;
        if url.is_empty() || !matches!(self.phase, Phase::Ready) {
            return;
        }
        let now = clock::instant();
        let due = *self.codex_resets.due.get_or_insert(now + FIRST);
        if now < due {
            return;
        }
        self.codex_resets.due = Some(now + EVERY);
        let (tx, rx) = std::sync::mpsc::channel();
        let url = url.clone();
        std::thread::spawn(move || {
            // The engine may have moved on (a reload, a shutdown): nobody left to tell.
            let _ = tx.send(crate::codex_resets::read(&url));
        });
        self.codex_resets.running = Some(rx);
    }
}
