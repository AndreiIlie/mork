//! A live turn's stdin (fac-389): its supervisor speaks the prompt, then each message delivered into its folder, as
//! the turn's stream asks. Nothing here waits: the supervisor's one thread goes on watching its job.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::process::ChildStdin;

use mork_types::job::JobSpec;

use super::folder::JobDir;
use crate::cli::live::{Delivery, Driver};
use crate::files;

/// What a live turn's stdin is still to be told.
pub struct Feed {
    driver: Driver,
    pipe: Option<ChildStdin>,
    pending: Pending,
    steer: Pending,
    read_at: u64,
    partial: Vec<u8>,
    sent: BTreeSet<u64>,
}

#[derive(Default)]
struct Pending {
    bytes: Vec<u8>,
    mid_line: bool,
}

impl Pending {
    fn push(&mut self, line: String) {
        self.bytes.extend(line.into_bytes());
        self.bytes.push(b'\n');
    }

    fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    // Completing a partly written line keeps stdin valid even when everything behind it is discarded.
    fn end(&mut self) {
        let rest = if self.mid_line { self.bytes.iter().position(|b| *b == b'\n').map_or(0, |i| i + 1) } else { 0 };
        self.bytes.truncate(rest);
    }

    fn write(&mut self, pipe: &mut impl Write) -> io::Result<()> {
        while !self.bytes.is_empty() {
            match pipe.write(&self.bytes) {
                Ok(0) => return Ok(()),
                Ok(n) => {
                    self.mid_line = self.bytes[n - 1] != b'\n';
                    self.bytes.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

impl Feed {
    /// The feed of a job whose spec speaks live input, its opening lines waiting; none for any other job.
    pub fn new(job: &JobDir, spec: &JobSpec) -> io::Result<Option<Self>> {
        let Some(live) = &spec.live else { return Ok(None) };
        let prompt = std::fs::read_to_string(job.stdin())?;
        let schema = files::read_json::<serde_json::Value>(&job.io().join("schema.json")).ok().flatten();
        let (driver, lines) = Driver::start(live, &prompt, schema);
        let mut feed = Self {
            driver,
            pipe: None,
            pending: Pending::default(),
            steer: Pending::default(),
            read_at: 0,
            partial: Vec::new(),
            sent: BTreeSet::new(),
        };
        feed.queue(lines);
        Ok(Some(feed))
    }

    /// The turn's stdin, once it started; the pipe dropped, the turn reads its end.
    pub fn attach(&mut self, pipe: Option<ChildStdin>) {
        let Some(pipe) = pipe else { return };
        match mork_sys::set_nonblocking(pipe.as_raw_fd()) {
            Ok(()) => self.pipe = Some(pipe),
            Err(e) => eprintln!("supervisor: the turn's stdin can't be written without waiting: {e}"),
        }
    }

    /// One pass: the stream's new lines answered, new messages handed on, what waits written as far as the pipe
    /// takes it; the turn's stdin closed once the driver is done, and no line is half written.
    pub fn step(&mut self, job: &JobDir) {
        let Some(mut pipe) = self.pipe.take() else { return };
        for line in self.new_lines(job) {
            let out = self.driver.output(&line);
            self.queue(out);
        }
        for (seq, d) in self.delivered(job) {
            self.sent.insert(seq);
            let out = d.map(|d| self.driver.deliver(d)).unwrap_or_default();
            self.queue(out);
        }
        if self.driver.done() {
            // Whatever the turn would read after its end is for its next turn's news, not this one.
            self.pending.end();
            self.steer.end();
        }
        if self.write(&mut pipe).is_ok() && !(self.driver.done() && self.pending.is_empty() && self.steer.is_empty()) {
            self.pipe = Some(pipe);
        }
    }

    /// Queues a clean interrupt request if the live driver supports one and returns true when queued.
    pub fn interrupt(&mut self) -> bool {
        let Some(line) = self.driver.interrupt() else { return false };
        self.pending.push(line);
        true
    }

    /// Whether the live driver has finished speaking to stdin.
    pub fn done(&self) -> bool {
        self.driver.done()
    }

    fn queue(&mut self, lines: Vec<String>) {
        for line in lines {
            self.pending.push(line);
        }
    }

    fn write(&mut self, pipe: &mut impl Write) -> io::Result<()> {
        if self.steer.mid_line {
            self.steer.write(pipe)?;
            if !self.steer.is_empty() {
                return Ok(());
            }
        }
        self.pending.write(pipe)?;
        // Opening and server replies still flow while an untouched steer waits for recovery.
        if !self.pending.is_empty() || !self.driver.can_steer() {
            return Ok(());
        }
        loop {
            if self.steer.is_empty() {
                let Some(line) = self.driver.steer() else { return Ok(()) };
                self.steer.push(line);
            }
            self.steer.write(pipe)?;
            if !self.steer.is_empty() {
                return Ok(());
            }
        }
    }

    // The stream's lines completed since the last pass.
    fn new_lines(&mut self, job: &JobDir) -> Vec<String> {
        let mut bytes = Vec::new();
        let read = File::open(job.out()).and_then(|mut f| {
            f.seek(SeekFrom::Start(self.read_at))?;
            f.read_to_end(&mut bytes)
        });
        let Ok(n) = read else { return Vec::new() };
        self.read_at += n as u64;
        self.partial.extend_from_slice(&bytes);
        let Some(end) = self.partial.iter().rposition(|b| *b == b'\n') else { return Vec::new() };
        let whole: Vec<u8> = self.partial.drain(..=end).collect();
        String::from_utf8_lossy(&whole).lines().map(str::to_owned).collect()
    }

    // The messages written into its `input/` since, in their order; a file being written is named with a dot, and
    // one written whole that doesn't read never will.
    fn delivered(&self, job: &JobDir) -> Vec<(u64, Option<Delivery>)> {
        let Ok(entries) = std::fs::read_dir(job.input()) else { return Vec::new() };
        let mut seqs: Vec<u64> = entries
            .filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".json")?.parse().ok())
            .filter(|s| !self.sent.contains(s))
            .collect();
        seqs.sort_unstable();
        seqs.into_iter().map(|s| (s, files::read_json(&job.input().join(format!("{s}.json"))).ok().flatten())).collect()
    }
}

#[cfg(test)]
mod tests {
    use mork_types::job::Live;
    use serde_json::{Value, json};

    use super::*;

    fn codex_feed() -> Feed {
        let live = Live::Codex { thread: None, images: vec![], model: None, effort: None };
        let (mut driver, _) = Driver::start(&live, "Prompt", None);
        driver.output(r#"{"id":2,"result":{"thread":{"id":"thread"}}}"#);
        driver.output(r#"{"id":3,"result":{"turn":{"id":"turn"}}}"#);
        Feed {
            driver,
            pipe: None,
            pending: Pending::default(),
            steer: Pending::default(),
            read_at: 0,
            partial: Vec::new(),
            sent: BTreeSet::new(),
        }
    }

    fn deliver(feed: &mut Feed, uuid: &str) {
        assert!(feed.driver.deliver(Delivery { uuid: uuid.into(), text: uuid.into(), images: vec![] }).is_empty());
    }

    fn output(feed: &mut Feed, event: Value) {
        let replies = feed.driver.output(&event.to_string());
        feed.queue(replies);
    }

    #[test]
    fn codex_steers_wait_for_recovery_even_after_a_blocked_write() {
        let mut feed = codex_feed();
        deliver(&mut feed, "first");
        feed.write(&mut &mut [][..]).unwrap();
        assert!(!feed.steer.is_empty());

        let retry = || json!({"method": "error", "params": {"willRetry": true, "threadId": "thread"}});
        let progress = |thread| {
            json!({"method": "item/started", "params": {
                "threadId": thread, "item": {"type": "reasoning", "id": "new-output"}
            }})
        };
        output(&mut feed, retry());
        deliver(&mut feed, "second");
        output(&mut feed, progress("child"));
        output(
            &mut feed,
            json!({"method": "item/completed", "params": {
                "threadId": "thread", "item": {"type": "commandExecution", "id": "old-command"}
            }}),
        );
        output(&mut feed, json!({"method": "server/request", "id": "server"}));
        let mut wire = Vec::new();
        feed.write(&mut wire).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&wire).unwrap()["id"], "server");

        wire.clear();
        output(&mut feed, progress("thread"));
        output(&mut feed, retry());
        feed.write(&mut wire).unwrap();
        assert!(wire.is_empty());

        output(
            &mut feed,
            json!({"method": "item/started", "params": {
                "threadId": "thread", "item": {"type": "sleep", "id": "resumed", "durationMs": 500}
            }}),
        );
        feed.write(&mut wire).unwrap();
        let sent: Vec<Value> = serde_json::Deserializer::from_slice(&wire).into_iter().map(Result::unwrap).collect();
        assert_eq!(sent.len(), 2);
        for (request, uuid) in sent.iter().zip(["first", "second"]) {
            assert_eq!(request["method"], "turn/steer");
            assert_eq!(request["params"]["expectedTurnId"], "turn");
            assert_eq!(request["params"]["clientUserMessageId"], uuid);
        }

        wire.clear();
        output(&mut feed, retry());
        deliver(&mut feed, "third");
        output(
            &mut feed,
            json!({"method": "turn/completed", "params": {
                "threadId": "thread", "turn": {"id": "turn", "status": "failed"}
            }}),
        );
        feed.write(&mut wire).unwrap();
        assert!(wire.is_empty());
        assert!(feed.driver.done());
    }

    #[test]
    fn vibe_feed_steers_and_emits_turn_interrupt_on_stop() {
        let sid = "11111111-1111-4111-8111-111111111111";
        let live = Live::Vibe {
            session: None,
            new_session: Some(sid.into()),
            cwd: "/work/factory".into(),
            images: vec![],
            model: mork_types::config::MISTRAL_5_FLASH.into(),
            effort: mork_types::config::Effort::Max,
            web: false,
            style: None,
        };
        let (driver, open) = Driver::start(&live, "Prompt", None);
        assert_eq!(open.len(), 1);
        let mut feed = Feed {
            driver,
            pipe: None,
            pending: Pending::default(),
            steer: Pending::default(),
            read_at: 0,
            partial: Vec::new(),
            sent: BTreeSet::new(),
        };
        output(&mut feed, json!({"id": 1, "result": {"cliAuthMechanism": "oidc"}}));
        output(
            &mut feed,
            json!({"id": 2, "result": {"state": {"session": {
                "id": sid, "model": mork_types::config::MISTRAL_5_FLASH, "reasoningEffort": "max", "status": {"type": "idle"}
            }}}}),
        );
        output(&mut feed, json!({"id": 3, "result": {"turn": {"id": "turn-1"}}}));
        let mut wire = Vec::new();
        feed.write(&mut wire).unwrap();
        wire.clear();

        deliver(&mut feed, "steer-1");
        feed.write(&mut wire).unwrap();
        let sent: Value = serde_json::from_slice(&wire).unwrap();
        assert_eq!(sent["method"], "turn/steer");
        assert_eq!(sent["params"]["deliveryId"], "steer-1");

        wire.clear();
        assert!(feed.interrupt());
        assert!(!feed.interrupt(), "interrupt is sent at most once");
        feed.write(&mut wire).unwrap();
        let intr: Value = serde_json::from_slice(&wire).unwrap();
        assert_eq!(intr["method"], "turn/interrupt");
        assert_eq!(intr["params"]["sessionId"], sid);
        assert_eq!(intr["params"]["expectedTurnId"], "turn-1");
    }
}
