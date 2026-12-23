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

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::Shutdown;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Output, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use super::*;

    const HELPER: &str = "jobs::slot_client::deadline::tests::client_process";
    const PATIENCE: Duration = Duration::from_secs(20);
    // Fails, then hangs with a child in its group and one in a session of its own.
    const HANGS: &str = "echo 'proof failed'; sleep 300 & echo $! > pids.new; setsid sleep 300 & echo $! >> pids.new; mv pids.new pids; wait";

    // Not a test: `mork test` in a process of its own, for the tests below.
    #[test]
    #[ignore = "the client the other tests start"]
    fn client_process() {
        let var = |name: &str| std::env::var(name).unwrap();
        let args: Vec<String> = var("SLOT_ARGS").lines().map(str::to_owned).collect();
        let limit = Duration::from_millis(var("SLOT_LIMIT").parse().unwrap());
        std::process::exit(super::super::run_within(&args, &var("SLOT_BUILD"), limit));
    }

    #[derive(Default)]
    struct Seen {
        held: AtomicBool,
        done: Mutex<Vec<u64>>,
        streams: Mutex<Vec<UnixStream>>,
    }

    struct Rig {
        dir: PathBuf,
        seen: Arc<Seen>,
        queue: Duration,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.leave();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn until(what: &str, mut met: impl FnMut() -> bool) {
        let start = clock::instant();
        while !met() {
            assert!(clock::elapsed(start) < PATIENCE, "never: {what}");
            clock::sleep(Duration::from_millis(10));
        }
    }

    impl Rig {
        fn new(queue: Duration) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("mork-slot-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self { dir, seen: Arc::default(), queue }
        }

        fn bind(&self) -> UnixListener {
            let path = self.dir.join("sock");
            let _ = std::fs::remove_file(&path);
            UnixListener::bind(path).unwrap()
        }

        fn serve(&self, listener: UnixListener, build: &str) {
            let hello = json!({"hello": {"build": build, "home": self.dir}});
            let (seen, queue) = (Arc::clone(&self.seen), self.queue);
            std::thread::spawn(move || {
                for stream in listener.incoming().map_while(Result::ok) {
                    seen.streams.lock().unwrap().push(stream.try_clone().unwrap());
                    let (seen, hello) = (Arc::clone(&seen), hello.clone());
                    std::thread::spawn(move || answer(stream, &hello, &seen, queue));
                }
            });
        }

        // Mork goes away: no new connection is taken and the open ones end.
        fn leave(&self) {
            let _ = std::fs::remove_file(self.dir.join("sock"));
            for s in self.seen.streams.lock().unwrap().drain(..) {
                let _ = s.shutdown(Shutdown::Both);
            }
        }

        // A build whose `mork` notes its arguments and runs this test binary's client in the same process.
        fn install(&self, build: &str) {
            let bin = self.dir.join("builds").join(build).join("mork");
            std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
            let me = std::env::current_exe().unwrap();
            let script = format!(
                "#!/bin/sh\nshift\nSLOT_BUILD={build}\nSLOT_ARGS=$(printf '%s\\n' \"$@\")\nexport SLOT_BUILD SLOT_ARGS\nprintf '%s\\n' \"$*\" >> '{}'\nexec '{}' --ignored --exact {HELPER} --nocapture\n",
                self.dir.join("handovers").display(),
                me.display()
            );
            std::fs::write(&bin, script).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn handovers(&self) -> Vec<String> {
            let text = std::fs::read_to_string(self.dir.join("handovers")).unwrap_or_default();
            text.lines().map(str::to_owned).collect()
        }

        fn start(&self, form: &[&str], script: &str, limit: u64) -> Child {
            let args = [form, &["sh", "-c", script]].concat().join("\n");
            Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", HELPER, "--nocapture"])
                .current_dir(&self.dir)
                .env("HOME", &self.dir)
                .env("MORK_AGENT_SOCK", self.dir.join("sock"))
                .env("SLOT_ARGS", args)
                .env("SLOT_BUILD", "one")
                .env("SLOT_LIMIT", limit.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        }

        fn run(&self, form: &[&str], script: &str, limit: u64) -> Ran {
            Ran::of(self.start(form, script, limit))
        }

        fn done(&self) -> Vec<u64> {
            self.seen.done.lock().unwrap().clone()
        }

        fn exists(&self, name: &str) -> bool {
            self.dir.join(name).exists()
        }

        fn wait_dead(&self) {
            let pids = std::fs::read_to_string(self.dir.join("pids")).unwrap();
            assert_eq!(pids.lines().count(), 2);
            until("the command's children end", || pids.lines().all(ended));
        }
    }

    fn ended(pid: &str) -> bool {
        std::fs::read_to_string(Path::new("/proc").join(pid).join("stat"))
            .map_or(true, |s| s.rsplit(')').next().is_some_and(|r| r.trim_start().starts_with('Z')))
    }

    fn answer(stream: UnixStream, hello: &Value, seen: &Seen, queue: Duration) {
        let mut out = stream.try_clone().unwrap();
        let _ = writeln!(out, "{hello}");
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let ask: Value = serde_json::from_str(&line).unwrap();
            let (id, cmd) = (&ask["id"], &ask["cmd"]);
            let reply = if let Some(lease) = cmd.get("test.lease") {
                clock::sleep(queue);
                if seen.held.swap(true, Ordering::SeqCst) {
                    json!({"id": id, "err": {"code": "busy", "message": "the slot is held"}})
                } else {
                    json!({"id": id, "ok": {"lease": {"id": "L1", "argv": lease["command"]}}})
                }
            } else {
                if let Some(done) = cmd.get("test.done") {
                    seen.done.lock().unwrap().push(done["exit"].as_u64().unwrap());
                    seen.held.store(false, Ordering::SeqCst);
                }
                json!({"id": id, "ok": {}})
            };
            let _ = writeln!(out, "{reply}");
        }
    }

    struct Ran {
        code: Option<i32>,
        out: String,
        err: String,
    }

    impl Ran {
        fn of(child: Child) -> Self {
            let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
            let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
            Self { code: status.code(), out: text(stdout), err: text(stderr) }
        }

        fn timed_out(&self) -> bool {
            self.err.contains("mork test: timed out")
        }
    }

    #[test]
    fn a_hung_run_is_stopped_with_its_children_and_its_slot_is_used_again() {
        for form in [&["--run"][..], &["--full", "--run"]] {
            let rig = Rig::new(Duration::ZERO);
            rig.serve(rig.bind(), "one");
            let ran = rig.run(form, HANGS, 1000);
            assert_eq!(ran.code, Some(124), "{}", ran.err);
            assert!(ran.timed_out() && ran.err.contains("1000 ms limit"), "{}", ran.err);
            assert!(ran.out.contains("proof failed"), "{}", ran.out);
            assert_eq!(ran.out.contains("The full log: "), form.len() == 1, "{}", ran.out);
            rig.wait_dead();
            assert_eq!(rig.done(), [124]);
            let next = rig.run(form, "echo fine", 10_000);
            assert_eq!((next.code, rig.done()), (Some(0), vec![124, 0]), "{}", next.err);
        }
    }

    #[test]
    fn a_real_exit_keeps_its_code_and_output() {
        let rig = Rig::new(Duration::ZERO);
        rig.serve(rig.bind(), "one");
        for code in [0, 7, 124] {
            let ran = rig.run(&["--run"], &format!("echo said {code}; exit {code}"), 20_000);
            assert_eq!(ran.code, Some(code), "{}", ran.err);
            assert!(ran.out.contains(&format!("said {code}")) && !ran.timed_out(), "{}{}", ran.out, ran.err);
        }
        assert_eq!(rig.done(), [0, 7, 124]);
    }

    #[test]
    fn time_in_the_queue_and_other_forms_are_not_bounded() {
        let rig = Rig::new(Duration::from_millis(2500));
        rig.serve(rig.bind(), "one");
        assert_eq!(rig.run(&["--run"], "exit 0", 2000).code, Some(0));
        let file = rig.run(&["--file"], "sleep 0.5; exit 5", 100);
        assert_eq!((file.code, file.timed_out()), (Some(5), false), "{}", file.err);
    }

    #[test]
    fn a_reconnect_keeps_the_deadline() {
        let rig = Rig::new(Duration::ZERO);
        rig.serve(rig.bind(), "one");
        let child = rig.start(&["--run"], HANGS, 4000);
        until("the command starts", || rig.exists("pids"));
        let start = clock::instant();
        clock::sleep(Duration::from_millis(2500));
        rig.leave();
        rig.serve(rig.bind(), "one");
        let ran = Ran::of(child);
        assert_eq!((ran.code, ran.timed_out()), (Some(124), true), "{}", ran.err);
        assert!(clock::elapsed(start) < Duration::from_millis(6400), "the deadline started again");
        assert_eq!(rig.done(), [124]);
    }

    #[test]
    fn an_exit_while_mork_is_away_is_kept_and_not_handed_over() {
        let rig = Rig::new(Duration::ZERO);
        rig.install("two");
        rig.serve(rig.bind(), "one");
        let script = "touch began; while [ ! -e go ]; do sleep 0.02; done; echo $$ > pid; exit 7";
        let child = rig.start(&["--run"], script, 20_000);
        until("the command starts", || rig.exists("began"));
        rig.leave();
        std::fs::write(rig.dir.join("go"), "").unwrap();
        until("the command ends", || {
            std::fs::read_to_string(rig.dir.join("pid")).is_ok_and(|p| !p.is_empty() && ended(p.trim()))
        });
        // The client sees the guard's exit at its next poll, well before Mork is back.
        clock::sleep(Duration::from_millis(1000));
        rig.serve(rig.bind(), "two");
        let ran = Ran::of(child);
        assert_eq!((ran.code, ran.timed_out()), (Some(7), false), "{}", ran.err);
        assert_eq!((rig.done(), rig.handovers()), (vec![7], Vec::new()));
    }

    #[test]
    fn a_deadline_passes_while_mork_accepts_but_says_nothing() {
        let rig = Rig::new(Duration::ZERO);
        rig.install("two");
        rig.serve(rig.bind(), "one");
        let child = rig.start(&["--run"], HANGS, 1500);
        until("the command starts", || rig.exists("pids"));
        rig.leave();
        let silent = rig.bind();
        rig.wait_dead();
        clock::sleep(Duration::from_millis(1500));
        rig.serve(silent, "two");
        let ran = Ran::of(child);
        assert_eq!((ran.code, ran.timed_out()), (Some(124), true), "{}", ran.err);
        assert_eq!((rig.done(), rig.handovers()), (vec![124], Vec::new()));
    }

    #[test]
    fn a_handover_to_another_build_keeps_the_deadline() {
        let rig = Rig::new(Duration::ZERO);
        rig.install("two");
        rig.serve(rig.bind(), "one");
        let child = rig.start(&["--run"], HANGS, 3000);
        until("the command starts", || rig.exists("pids"));
        // One handover only: libtest runs the client off its main thread, so a second exec would end the guard's parent.
        rig.leave();
        rig.serve(rig.bind(), "two");
        let ran = Ran::of(child);
        assert_eq!((ran.code, ran.timed_out()), (Some(124), true), "{}", ran.err);
        assert!(ran.out.contains("proof failed") && ran.out.contains("The full log: "), "{}", ran.out);
        rig.wait_dead();
        assert_eq!(rig.done(), [124]);
        let handed = rig.handovers();
        assert_eq!(handed.len(), 1, "{handed:?}");
        assert!(handed[0].contains(" --deadline ") && handed[0].ends_with(":3000"), "{handed:?}");
    }

    #[test]
    fn a_resumed_command_that_ignores_sigterm_is_reaped() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "trap '' TERM; echo ready; while :; do sleep 0.05; done"]);
        let mut child = cmd.process_group(0).stdout(Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        Running::Pid(pid).kill();
        // Reaped already: the pid is no child of ours any more.
        assert!(mork_sys::try_reap(pid).is_err());
        assert!(child.wait().is_err());
    }
}
