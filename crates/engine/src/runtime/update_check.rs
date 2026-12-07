use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use mork_core::decide::Event;
use mork_core::messages::places::MAIN;
use semver::Version;

use super::{Engine, Phase};
use crate::{clock, update_check};

const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

type Read = Result<Option<update_check::Release>, String>;

#[derive(Default)]
pub(super) struct Poller {
    due: Option<Instant>,
    running: Option<Receiver<Read>>,
    noticed: BTreeSet<Version>,
}

impl Engine {
    pub(super) fn poll_update_check(&mut self) {
        if let Some(rx) = &self.update_check.running {
            let read = match rx.try_recv() {
                Ok(read) => read,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err("the worker ended with no answer".into()),
            };
            self.update_check.running = None;
            self.finish_update_check(read);
        }
        let now = clock::instant();
        if !matches!(self.phase, Phase::Ready) || self.update_check.due.is_some_and(|due| now < due) {
            return;
        }
        let url = &self.ctx.config.mork.update_check_url;
        if url.is_empty() || std::env::var_os("MORK_NO_UPDATE_CHECK").as_deref() == Some(OsStr::new("1")) {
            return;
        }
        self.update_check.due = Some(now + EVERY);
        let url = url.clone();
        let tag = self.opts.release_tag;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(update_check::read(&url, tag));
        });
        self.update_check.running = Some(rx);
    }

    fn finish_update_check(&mut self, read: Read) {
        let release = match read {
            Ok(Some(release)) => release,
            Ok(None) => return,
            Err(e) => return self.log(&format!("update check: {e}")),
        };
        let update_check::Release { version, url } = release;
        if self.update_check.noticed.contains(&version) {
            return;
        }
        let url = url.replace('&', "&amp;");
        let text = format!("Mork {version} is available. [Release page](<{url}>)");
        let posted = self.apply(&Event::EngineSays { place: MAIN.into(), text, key: None });
        if !posted.changes.is_empty() {
            self.update_check.noticed.insert(version);
        }
    }
}
