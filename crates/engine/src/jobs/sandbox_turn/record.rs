// What a sandbox's turn left on the host: Claude's stream in `out.jsonl`, and in `sandbox-turn.json` how far of it
// was written, so the next client goes on where a dead one stopped.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::time::{Duration, Instant};

use mork_types::sandbox::{Task, TurnFile};
use serde::Deserialize;
use serde_json::json;

use crate::jobs::folder::JobDir;
use crate::{clock, files};

const SAVE: Duration = Duration::from_millis(250);
const MARK: &[u8] = b"{\"mork\":";

/// What the lines written so far show.
#[derive(Debug, Default)]
pub struct Seen {
    pub init: bool,
    pub result: bool,
    /// Output is missing in it.
    pub gap: bool,
    /// Its last word on the connection is that it was lost.
    pub away: bool,
}

#[derive(Deserialize)]
struct Line {
    r#type: Option<String>,
    subtype: Option<String>,
    mork: Option<String>,
}

impl Seen {
    fn line(&mut self, line: &[u8]) {
        let Ok(l) = serde_json::from_slice::<Line>(line) else { return };
        match (l.r#type.as_deref(), l.mork.as_deref()) {
            (_, Some("output_lost")) => self.gap = true,
            (_, Some("connection_lost")) => self.away = true,
            (_, Some("connection_back")) => self.away = false,
            (Some("system"), _) if l.subtype.as_deref() == Some("init") => self.init = true,
            (Some("result"), _) => self.result = true,
            _ => {}
        }
    }
}

pub struct Record {
    dir: JobDir,
    out: File,
    pub file: TurnFile,
    pub seen: Seen,
    // The file's length, and how much at its end Docker will send again.
    len: u64,
    skip: u64,
    partial: Vec<u8>,
    saved: Instant,
    dirty: bool,
}

// Mork's own lines written right after the saved position aren't Claude's to send again.
fn marks(tail: &[u8]) -> usize {
    let mut at = 0;
    loop {
        let rest = &tail[at..];
        let line = rest.strip_prefix(b"\n").unwrap_or(rest);
        let Some(end) = line.iter().position(|b| *b == b'\n').filter(|_| line.starts_with(MARK)) else { return at };
        at += rest.len() - line.len() + end + 1;
    }
}

impl Record {
    pub fn open(dir: &JobDir) -> io::Result<Self> {
        let mut file = dir.turn()?.unwrap_or_default();
        let out = OpenOptions::new().create(true).append(true).open(dir.out())?;
        let all = std::fs::read(dir.out())?;
        let mut seen = Seen::default();
        let whole = all.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        all[..whole].split(|b| *b == b'\n').for_each(|l| seen.line(l));
        let at = usize::try_from(file.length).unwrap_or(usize::MAX).min(all.len());
        file.length = (at + marks(&all[at..])) as u64;
        file.tries += 1;
        (file.ended, file.lost) = (false, None);
        let len = all.len() as u64;
        let mut record = Self {
            dir: dir.clone(),
            out,
            skip: len - file.length,
            file,
            seen,
            len,
            partial: all[whole..].to_vec(),
            saved: clock::instant(),
            dirty: false,
        };
        record.save()?;
        Ok(record)
    }

    pub fn save(&mut self) -> io::Result<()> {
        self.dirty = false;
        self.saved = clock::instant();
        files::write_json(&self.dir.turn_file(), &self.file)
    }

    /// Saves the position when it moved and wasn't saved for a moment.
    pub fn settle(&mut self) -> io::Result<()> {
        if self.dirty && clock::elapsed(self.saved) >= SAVE { self.save() } else { Ok(()) }
    }

    /// Keeps chunk `sequence`; one kept before is passed over.
    pub fn chunk(&mut self, stdout: bool, bytes: &[u8], sequence: u64) -> io::Result<()> {
        if sequence <= self.file.sequence {
            return Ok(());
        }
        if stdout {
            let again = usize::try_from(self.skip).unwrap_or(usize::MAX).min(bytes.len());
            self.skip -= again as u64;
            self.write(&bytes[again..])?;
        } else {
            io::stderr().write_all(bytes)?;
        }
        (self.file.sequence, self.file.length, self.file.tries) = (sequence, self.len - self.skip, 0);
        self.dirty = true;
        if self.seen.init && self.file.task == Task::Sent {
            self.file.task = Task::Taken;
            return self.save();
        }
        self.settle()
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.write_all(bytes)?;
        self.len += bytes.len() as u64;
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            self.partial.extend_from_slice(part);
            if part.ends_with(b"\n") {
                self.seen.line(&std::mem::take(&mut self.partial));
            }
        }
        Ok(())
    }

    fn mark(&mut self, kind: &str, why: &str) -> io::Result<()> {
        self.save()?;
        let start = if self.partial.is_empty() { "" } else { "\n" };
        // `mork` first: a client that finds the line after its saved position knows it by its start.
        let line = format!("{start}{{\"mork\":\"{kind}\",\"at\":{},\"why\":{}}}\n", clock::now_ms(), json!(why));
        self.write(line.as_bytes())?;
        self.file.length = self.len - self.skip;
        self.save()
    }

    /// Says that the connection was lost or is back, unless that would cut a line of Claude's in two.
    pub fn connection(&mut self, back: bool, why: &str) -> io::Result<()> {
        if self.seen.away != back || self.skip > 0 || !self.partial.is_empty() {
            return Ok(());
        }
        self.mark(if back { "connection_back" } else { "connection_lost" }, why)
    }

    /// Goes on after chunk `oldest`, the output before it lost.
    pub fn gap(&mut self, oldest: u64) -> io::Result<()> {
        self.skip = 0;
        self.file.length = self.len;
        self.mark("output_lost", "")?;
        self.file.sequence = oldest;
        self.save()
    }
}
