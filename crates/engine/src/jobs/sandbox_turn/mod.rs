//! `mork sandbox-turn <job folder>`: the host client of one turn whose Claude runs in a Docker Sandbox. It starts that
//! Claude or finds the one an earlier client started, keeps its stream, and ends with it.
// INVARIANT: only Docker's own word that the sandbox stopped, or that the process is gone, makes a turn lost: any
// other failure is asked again, since a turn called lost while its Claude runs would let a second one start.

mod account;
mod api;
mod follow;
mod link;
mod record;

use std::collections::VecDeque;
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use mork_types::job::{InSandbox, JobSpec};
use mork_types::sandbox::Vm;

use self::api::{Api, Start, Trouble};
use self::record::Record;
use super::folder::JobDir;
use super::sandbox::{Owned, Sbx, Shown};
use crate::clock;
use crate::paths::Home;

const FIRST_WAIT: Duration = Duration::from_millis(100);
const LAST_WAIT: Duration = Duration::from_secs(5);
// A shorter interruption isn't worth a line in the turn.
const NOTICED: Duration = Duration::from_secs(2);
// Finds Claude where Docker's kit installs it, then becomes it, so a signal reaches Claude itself.
const CLAUDE: &str = "PATH=\"${HOME:-/home/agent}/.local/bin:$PATH\"; export PATH; exec \"$@\"";

// How a turn ends other than with its Claude's own exit.
enum End {
    // Nothing was sent, and nothing runs: the words are the turn's error.
    Failed(String),
    // What was lost.
    Lost(String),
    // Asked to end before anything was started.
    Unstarted,
    // This client can't go on: the engine starts another one.
    Broken(io::Error),
}

impl From<io::Error> for End {
    fn from(e: io::Error) -> Self {
        Self::Broken(e)
    }
}

struct Turn {
    dir: JobDir,
    spec: JobSpec,
    sandbox: InSandbox,
    home: PathBuf,
    vm: Vm,
    api: Api,
    record: Record,
    input: Receiver<String>,
    queue: VecDeque<String>,
    input_over: bool,
    // A Claude of this turn may exist: only Docker can say otherwise.
    maybe_started: bool,
    away: Option<Instant>,
    giving_up: Option<String>,
    signalled: Option<(Instant, bool)>,
}

/// The client's entry: its exit code is Claude's, or 1 with the reason on stderr.
pub fn main(dir: &Path) -> i32 {
    let _ = mork_sys::install_term_flag();
    let dir = JobDir::new(dir);
    let mut record = match Record::open(&dir) {
        Ok(r) => r,
        Err(e) => return broken(&e),
    };
    let first = record.file.process.is_none() && record.file.tries == 1;
    let (file, id, end) = match Turn::open(&dir, record) {
        Ok(mut turn) => {
            let end = turn.run();
            (turn.record, turn.api.sandbox, end)
        }
        Err(e) if first => {
            let Ok(again) = Record::open(&dir) else { return broken(&e) };
            (again, String::new(), Err(End::Failed(e.to_string())))
        }
        Err(e) => return broken(&e),
    };
    record = file;
    let code = match end {
        Ok(code) => code,
        Err(End::Unstarted) => 0,
        Err(End::Failed(words)) => {
            // Docker's ID stays out of what the operator and the journal are shown.
            eprintln!("{}", if id.is_empty() { words } else { words.replace(&id, "of this card") });
            1
        }
        Err(End::Lost(what)) => {
            record.file.lost = Some(what);
            1
        }
        Err(End::Broken(e)) => return broken(&e),
    };
    record.file.ended = true;
    match record.save() {
        Ok(()) => code,
        Err(e) => broken(&e),
    }
}

fn broken(e: &io::Error) -> i32 {
    eprintln!("the sandbox turn's client stopped: {e}");
    1
}

fn stdin_lines() -> Receiver<String> {
    let (tell, lines) = channel();
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            let Ok(line) = line else { return };
            if tell.send(line).is_err() {
                return;
            }
        }
    });
    lines
}

impl Turn {
    fn open(dir: &JobDir, record: Record) -> io::Result<Self> {
        let spec = dir.spec()?.ok_or_else(|| io::Error::other("no job.json"))?;
        let sandbox = spec.sandbox.clone().ok_or_else(|| io::Error::other("not a sandbox's turn"))?;
        let home = dir.dir.parent().and_then(Path::parent).ok_or_else(|| io::Error::other("no Mork home"))?.to_owned();
        let saved = crate::store::Store::open_read_only(&Home::new(&home).state_db())
            .and_then(|s| s.sandbox(sandbox.card.as_str()))
            .map_err(|e| io::Error::other(e.to_string()))?;
        let vm =
            saved.and_then(|s| s.vm).ok_or_else(|| io::Error::other(format!("{} has no sandbox", sandbox.card)))?;
        let id = vm.id.clone().ok_or_else(|| io::Error::other("the sandbox's ID isn't known"))?;
        let maybe_started = record.file.tries > 1 || record.file.process.is_some();
        Ok(Self {
            dir: dir.clone(),
            spec,
            sandbox,
            home,
            vm,
            api: Api { socket: PathBuf::new(), sandbox: id },
            record,
            input: stdin_lines(),
            queue: VecDeque::new(),
            input_over: false,
            maybe_started,
            away: None,
            giving_up: None,
            signalled: None,
        })
    }

    fn sbx(&self) -> Sbx<'_> {
        Sbx { home: &self.home }
    }

    fn end_asked(&self) -> bool {
        self.giving_up.is_some() || mork_sys::term_requested() || self.dir.end().exists()
    }

    fn run(&mut self) -> Result<i32, End> {
        let process = match self.record.file.process.clone() {
            Some(p) => p,
            None => self.begin()?,
        };
        self.follow(&process)
    }

    fn lost_touch(&mut self, why: &str) -> io::Result<()> {
        let since = *self.away.get_or_insert_with(clock::instant);
        if clock::elapsed(since) >= NOTICED { self.record.connection(false, why) } else { Ok(()) }
    }

    fn in_touch(&mut self) -> io::Result<()> {
        self.away = None;
        self.record.connection(true, "")
    }

    // Waits until Docker shows the sandbox up. Asked before each call, since a request to a stopped one starts it.
    fn standing(&mut self) -> Result<(), End> {
        let mut wait = FIRST_WAIT;
        loop {
            let own = Owned { name: &self.vm.name, source: &self.vm.source, id: self.vm.id.as_deref() };
            match self.sbx().shown(own) {
                Ok(Shown::Up(socket)) => {
                    self.api.socket = socket;
                    return Ok(());
                }
                Ok(Shown::Stopped) => return Err(End::Lost("Docker stopped the sandbox, and Claude with it".into())),
                Ok(Shown::Gone) => return Err(End::Lost("Docker no longer has the card's sandbox".into())),
                Err(why) => self.lost_touch(&why)?,
            }
            self.pause(&mut wait)?;
        }
    }

    fn pause(&self, wait: &mut Duration) -> Result<(), End> {
        if !self.maybe_started && self.end_asked() {
            return Err(End::Unstarted);
        }
        clock::sleep(*wait);
        *wait = (*wait * 2).min(LAST_WAIT);
        Ok(())
    }

    // Before Claude runs: asks until Docker answers, and a refusal is the turn's error.
    fn until<T>(&mut self, mut ask: impl FnMut(&Self) -> Result<T, Trouble>) -> Result<T, End> {
        let mut wait = FIRST_WAIT;
        loop {
            self.standing()?;
            match ask(self) {
                Ok(answer) => {
                    self.in_touch()?;
                    return Ok(answer);
                }
                Err(Trouble::Uncertain(why)) => self.lost_touch(&why)?,
                Err(t) => return Err(End::Failed(format!("Claude couldn't start in the sandbox: {}", t.words()))),
            }
            self.pause(&mut wait)?;
        }
    }

    // The process of this turn: one an earlier client started, or a new one once the account is the picked one.
    fn begin(&mut self) -> Result<String, End> {
        self.until(|t| t.api.serves(&t.vm.name))?;
        let label = self.spec.id.as_str().to_owned();
        let turns = self.until(|t| t.api.turns())?;
        let id = if let Some(own) = turns.iter().find(|p| p.label == label) {
            own.id.clone()
        } else if turns.iter().any(|p| p.running) {
            let words = "another turn's Claude still runs in the sandbox, so this turn wasn't started";
            return Err(End::Failed(words.into()));
        } else {
            self.maybe_started = false;
            account::check(self)?;
            if self.end_asked() {
                return Err(End::Unstarted);
            }
            self.maybe_started = true;
            let argv: Vec<String> = ["/bin/sh", "-c", CLAUDE, "claude"]
                .into_iter()
                .map(str::to_owned)
                .chain(self.spec.argv.iter().cloned())
                .collect();
            self.until(|t| {
                let env = serde_json::json!(t.sandbox.env);
                t.api.start(&Start { argv: &argv, env, cwd: &t.spec.cwd, label: &label }, true)
            })?
        };
        self.record.file.process = Some(id.clone());
        self.record.save()?;
        Ok(id)
    }
}
