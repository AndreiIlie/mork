// One turn of the container, or one piece of Mork's own work there, followed from the host to its end over as many links
// as it takes: it is started once, its streams are kept in the job's folder and a turn's input is handed on.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use mork_types::config::Cli;
use mork_types::job::{ExitRecord, Live};
use mork_types::mini::{Run, Said};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::heard::{brief, heard};
use super::keep::{Keeper, Standing};
use super::record::{CHUNK, Ended, PIECE, STEP, Tell, Told};
use crate::cli::live::seq_of;
use crate::container_login::{self, Handed};
use crate::jobs::docker_attach::DockerClient;
use crate::jobs::docker_attach::exec::Started;
use crate::jobs::docker_attach::owned::BINARY;
use crate::jobs::feed::{Before, Feed};
use crate::jobs::findings::PACK_MOST;
use crate::jobs::folder::{JobDir, REPORTED};
use crate::jobs::supervisor;
use crate::{clock, encoding, files, random};

const FIRST_WAIT: Duration = Duration::from_millis(100);
const LONGEST_WAIT: Duration = Duration::from_secs(5);
// How long a turn may be out of reach before the engine is told.
const NOTICED: Duration = Duration::from_secs(30);
// How long a link may say nothing: one that lives says so far more often.
const SILENT: Duration = Duration::from_secs(20);
const WRITE: Duration = Duration::from_secs(30);
// The most that Mork's own work may bring out: the largest result and room for its first line.
const WORK_MOST: u64 = (1 << 30) + (4 << 20);

pub(super) struct Turn {
    keeper: Arc<Keeper>,
    run: Run,
    dir: JobDir,
    job: String,
}

// `container-turn.json`: Docker's ID of the holder's process, saved before it is started.
#[derive(Serialize, Deserialize)]
struct Held {
    exec: String,
}

// INVARIANT: `Lost` only when Docker or the container shows that the CLI is gone and its end unknown. Any other trouble
// is asked again: a turn called lost while its CLI runs would let a second one start.
enum End {
    Ended(Ended),
    Lost(String),
    // It couldn't start, or Mork's own work lost its process while the container remains.
    Failed(String),
    // Asked to end before anything was started.
    Unstarted,
}

// The host's end of the turn's files: the lengths of the two streams are how far they were read.
struct Kept {
    out: File,
    err: File,
    at: (u64, u64),
    // The whole pieces of each stream that this link was told are saved.
    saved: Option<(u64, u64)>,
    // When a link last brought anything.
    heard: Instant,
    fed: File,
    // None for Mork's own work, which is given no input.
    feed: Option<Feed<File>>,
    // A verification container streams its full install or suite log out.
    verify: bool,
    // Its output is more than any result of that work: the rest isn't kept, and it is ended.
    over: bool,
    // The findings that it brings out once it ended, and how much of them the link has sent.
    pack: Option<(File, u64)>,
    // The last check of the container failed: nothing goes on there before another passes, though it may run.
    unchecked: bool,
}

impl Turn {
    pub fn new(keeper: &Arc<Keeper>, run: Run) -> Self {
        let job = Path::new(&run.job).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Self { keeper: Arc::clone(keeper), dir: JobDir::new(&run.job), run, job }
    }

    /// Follows the turn to its end, unless it is followed already.
    pub fn follow(&self) {
        if let Err(e) = self.owned() {
            eprintln!("mini: {}: {e}", self.job);
        }
    }

    fn owned(&self) -> io::Result<()> {
        let lock = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(self.dir.lock())?;
        // The engine's look at the lock holds it for a moment.
        let mut tries = 5;
        while !mork_sys::try_lock_exclusive(&lock)? {
            tries -= 1;
            if tries == 0 {
                return Ok(()); // it is followed
            }
            clock::sleep(STEP);
        }
        if self.dir.exit_path().exists() {
            return Ok(());
        }
        supervisor::claim(&self.dir)?;
        let mut kept = self.kept()?;
        let end = self.followed(&mut kept)?;
        if let Some((pack, _)) = &kept.pack {
            pack.sync_all()?;
        }
        let mut exit = ExitRecord {
            code: None,
            signal: None,
            ended_ms: clock::now_ms(),
            stopped: false,
            left: Vec::new(),
            error: None,
            lost: None,
        };
        match end {
            End::Ended(e) => {
                let refused = kept.feed.as_ref().and_then(|f| f.refused()).map(str::to_owned);
                let over = kept.over.then(|| "it brought out more than any result may be".to_owned());
                (exit.code, exit.signal, exit.error) = (e.code, e.signal, over.or(e.error).or(refused));
            }
            End::Lost(what) => exit.lost = Some(what),
            End::Failed(words) => exit.error = Some(words),
            End::Unstarted => {}
        }
        files::write_json(&self.dir.exit_path(), &exit)
    }

    fn kept(&self) -> io::Result<Kept> {
        let append = |path| OpenOptions::new().create(true).append(true).read(true).open(path);
        let (out, err, fed) = (append(self.dir.out())?, append(self.dir.err())?, append(self.dir.fed())?);
        let at = (out.metadata()?.len(), err.metadata()?.len());
        // A line cut by a crash was never sent: only whole ones are.
        let text = std::fs::read(self.dir.fed())?;
        let whole = text.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        fed.set_len(whole as u64)?;
        let feed = match &self.run.live {
            None => None,
            Some(live) => {
                let mut feed = Feed::new(&self.dir, live, self.before(live, &text[..whole])?)?;
                feed.speak_to(fed.try_clone()?);
                Some(feed)
            }
        };
        let verify = self.run.live.is_none() && mork_core::container::verify::is_key(&self.run.container.agent);
        let heard = clock::instant();
        let (saved, over, pack, unchecked) = (None, false, None, false);
        Ok(Kept { out, err, at, saved, heard, fed, feed, verify, over, pack, unchecked })
    }

    // What the input that was handed on already says: each CLI's lines name the message they bring in their own way.
    fn before(&self, live: &Live, input: &[u8]) -> io::Result<Before> {
        let lines: Vec<Value> =
            input.split(|b| *b == b'\n').filter_map(|line| serde_json::from_slice(line).ok()).collect();
        let codex = matches!(live, Live::Codex { .. });
        let steers = codex || matches!(live, Live::Vibe { .. });
        let at = if steers { "/params/clientUserMessageId" } else { "/uuid" };
        let seq = |line: &Value| seq_of(&self.job, line.pointer(at)?.as_str()?);
        let given = (!input.is_empty()).then(|| lines.iter().filter_map(seq).collect::<BTreeSet<_>>());
        if !codex {
            let spoken = if steers { lines } else { Vec::new() };
            return Ok(Before { given, spoken, ..Before::default() });
        }
        // The engine puts it back within a moment when it is missing, and asks for the turn again.
        let login = Handed::read(&self.keeper.login(), Cli::Codex).filter(|h| h.mork.job == self.job);
        let login = login.ok_or_else(|| io::Error::other("its container holds no login for it yet"))?;
        Ok(Before { given, spoken: lines, account: Some(login.mork.account) })
    }

    fn followed(&self, kept: &mut Kept) -> io::Result<End> {
        let (mut wait, mut told) = (FIRST_WAIT, None);
        loop {
            let before = kept.heard;
            let why = match self.step(kept)? {
                Ok(end) => return Ok(end),
                Err(why) => why,
            };
            if kept.heard != before {
                wait = FIRST_WAIT;
            }
            if told != Some(kept.heard) && clock::elapsed(kept.heard) >= NOTICED {
                told = Some(kept.heard);
                self.keeper.say(&Said::Away { words: why });
            }
            clock::sleep(random::jittered(wait));
            wait = (wait * 2).min(LONGEST_WAIT);
        }
    }

    // For Mork's own work only a missing container goes in exit.lost. Its loss must travel with the result, since the
    // engine can read the exit file before a message or restart without ever hearing it.
    fn lost(&self, words: String, gone: bool) -> End {
        if self.run.live.is_none() {
            return if gone { End::Lost(words) } else { End::Failed(words) };
        }
        if gone {
            self.keeper.say(&Said::Failed { words: words.clone(), gone });
        }
        End::Lost(words)
    }

    // Its end leaves the note standing: the engine is told, and a holder that is still to start finds no login.
    fn unsure(&self, why: &str) -> String {
        if let Err(e) = container_login::take_back(&self.keeper.login()) {
            eprintln!("mini: {}: its login couldn't be taken back: {e}", self.job);
        }
        let words = self.keeper.unsure(why);
        self.keeper.say(&Said::Failed { words: words.clone(), gone: false });
        words
    }

    // The turn is over in the container: what is said beside its end when a copy of its login may be `left` there.
    fn cleared(&self, left: Option<&str>) -> Option<String> {
        if !self.keeper.is_noted(&self.run.job) {
            return None;
        }
        let why = left.map(brief).or_else(|| self.keeper.unnote().err().map(|e| e.to_string()))?;
        Some(self.unsure(&why))
    }

    // Lost while its container remains.
    fn lost_in(&self, what: String, left: Option<&str>) -> End {
        let unsure = self.cleared(left).map(|why| format!("{what}. {why}"));
        self.lost(unsure.unwrap_or(what), false)
    }

    // Why the turn can't begin there: an earlier one's copy of Vibe's login may be left.
    fn barred(&self, docker: &DockerClient, id: &str) -> Option<String> {
        let first = self.run.live.is_some() && !self.keeper.is_noted(&self.run.job);
        if first { self.keeper.uncleaned(docker, id, true) } else { None }
    }

    fn note(&self) -> io::Result<()> {
        if matches!(self.run.live, Some(Live::Vibe { .. })) { self.keeper.note(&self.run.job) } else { Ok(()) }
    }

    // One try: the turn's end, or why it has to be asked again. The outer error is this host's own.
    fn step(&self, kept: &mut Kept) -> io::Result<Result<End, String>> {
        // INVARIANT: looked at with the job's lock held and before its process is made, so once this file is written
        // and the lock is free, a turn with no process has none ever.
        if self.dir.end().exists() && !self.dir.container_turn().exists() {
            return Ok(Ok(End::Unstarted));
        }
        let docker = match self.keeper.standing(&self.run.container) {
            Standing::Runs(d) if !kept.unchecked => d,
            Standing::Unknown(why) => return Ok(Err(why)),
            Standing::Gone(words) => return Ok(Ok(self.lost(words, true))),
            Standing::Runs(d) | Standing::Stopped(d) => {
                let tried = self.readied();
                kept.unchecked = tried.is_err();
                match tried {
                    Ok(()) => d,
                    Err(end) => return Ok(end),
                }
            }
        };
        match self.started(&docker)? {
            Ok(None) => self.linked(&docker, kept),
            Ok(Some(end)) => Ok(Ok(end)),
            Err(why) => Ok(Err(why)),
        }
    }

    // Has a container that stopped checked and started again, or says what came of the try.
    fn readied(&self) -> Result<(), Result<End, String>> {
        let said = self.keeper.ready(&self.run.container, |said| {
            if matches!(said, Said::Ready { .. }) {
                self.keeper.say(said);
            }
        });
        Err(match said {
            Said::Ready { .. } => return Ok(()),
            Said::Failed { words, gone: true } => Ok(self.lost(words, true)),
            Said::Failed { words, gone: false } => match self.keeper.standing(&self.run.container) {
                // Docker is away again, or the check of a container that runs again failed: both are asked again.
                Standing::Unknown(_) | Standing::Runs(_) => Err(words),
                Standing::Gone(why) => Ok(self.lost(why, true)),
                // Its CLI ended with the container.
                Standing::Stopped(_) => {
                    let what = format!("Docker stopped the container, and it can't be started again: {words}");
                    Ok(self.lost_in(what, Some("its container can't be started")))
                }
            },
            _ => Err("the container's check gave no answer".into()),
        })
    }

    // Starts the holder unless Docker has already. None once it may run.
    fn started(&self, docker: &DockerClient) -> io::Result<Result<Option<End>, String>> {
        let id = self.run.container.id.as_deref().unwrap_or_default();
        let known = files::read_json::<Held>(&self.dir.container_turn())?;
        let first = known.is_none();
        let exec = match known {
            Some(held) => {
                // Started only now, it makes its copy after a check that found none.
                self.note()?;
                held.exec
            }
            None => {
                if let Some(why) = self.barred(docker, id) {
                    return Ok(Ok(Some(End::Failed(why))));
                }
                self.note()?;
                let named = self.run.env.keys().map(String::as_str).collect::<Vec<_>>().join(",");
                let words = [BINARY, "container-hold", &self.job, &named].map(str::to_owned);
                let argv: Vec<String> = words.into_iter().chain(self.run.argv.iter().cloned()).collect();
                let exec = match docker.create_exec(id, &argv, &self.run.env, self.run.cwd.as_deref(), false) {
                    Ok(exec) => exec,
                    Err(e) => return Ok(Err(format!("Docker didn't take the turn: {e}"))),
                };
                files::write_json(&self.dir.container_turn(), &Held { exec: exec.clone() })?;
                exec
            }
        };
        Ok(match docker.start_exec(&exec) {
            Ok(Started::Refused(words)) if first => {
                Ok(Some(End::Failed(format!("the turn couldn't start in the container: {words}"))))
            }
            Ok(_) => Ok(None),
            Err(e) => Err(format!("Docker didn't start the turn: {e}")),
        })
    }

    fn linked(&self, docker: &DockerClient, kept: &mut Kept) -> io::Result<Result<End, String>> {
        let id = self.run.container.id.as_deref().unwrap_or_default();
        let words = [BINARY, "container-link", &self.job].map(str::to_owned);
        let argv: Vec<String> = words.into_iter().chain([kept.at.0.to_string(), kept.at.1.to_string()]).collect();
        let up = docker.create_exec(id, &argv, &BTreeMap::new(), None, true).and_then(|exec| docker.attach_exec(&exec));
        let up = match up {
            Ok(up) => up,
            Err(e) => return Ok(Err(format!("Docker opened no link to the turn: {e}"))),
        };
        let mut to = up.stream.try_clone()?;
        to.set_write_timeout(Some(WRITE))?;
        let told = heard(up);
        let end = self.exchanged(&mut to, &told, kept);
        let _ = to.shutdown(Shutdown::Both);
        end
    }

    fn exchanged(
        &self,
        to: &mut UnixStream,
        told: &Receiver<Result<Told, String>>,
        kept: &mut Kept,
    ) -> io::Result<Result<End, String>> {
        let (mut sent, mut closed, mut ending, mut gap) = (0, false, false, false);
        // A link before this one may have ended before it dropped what the host has, and the CLI waits for that.
        kept.saved = None;
        let mut heard = clock::instant();
        loop {
            let said = told.recv_timeout(STEP);
            if matches!(said, Ok(Ok(_))) {
                heard = clock::instant();
                kept.heard = heard;
            }
            match said {
                Ok(Ok(Told::Ended(e))) => {
                    self.cleared(e.left.as_deref());
                    return Ok(Ok(End::Ended(Ended { error: e.error.as_deref().map(brief), ..e })));
                }
                Ok(Ok(Told::Lost { what, left })) => {
                    return Ok(Ok(self.lost_in(brief(&what), left.as_deref())));
                }
                // Its reply could never be whole: its CLI is ended, and the turn lost once it is gone.
                Ok(Ok(Told::Gap)) => gap = true,
                Ok(Ok(Told::Found { at, data })) => {
                    if !kept.found(&self.dir, at, &data)? {
                        return Ok(Err("the link brought findings out of their order".into()));
                    }
                }
                Ok(Ok(said)) => {
                    if !kept.keep(&said)? {
                        return Ok(Err("the link brought output out of its order".into()));
                    }
                }
                Ok(Err(why)) => return Ok(Err(why)),
                Err(RecvTimeoutError::Timeout) if clock::elapsed(heard) >= SILENT => {
                    return Ok(Err("Docker brings nothing from the container any more".into()));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(Err("the link to the turn ended".into())),
            }
            if let Some(feed) = &mut kept.feed {
                feed.step(&self.dir);
            }
            let mut asks = kept.input(&mut sent)?;
            if !closed && asks.is_empty() && kept.feed.as_ref().is_none_or(Feed::is_over) {
                closed = true;
                asks.push(Tell::Close);
            }
            if !ending && (gap || kept.over || self.dir.end().exists()) {
                ending = true;
                let said = std::fs::read_to_string(self.dir.end()).is_ok_and(|why| why == REPORTED);
                asks.push(Tell::End { reported: said && !gap && !kept.over });
            }
            asks.extend(kept.saved()?);
            for ask in asks {
                let mut line = serde_json::to_vec(&ask)?;
                line.push(b'\n');
                if let Err(e) = to.write_all(&line) {
                    return Ok(Err(format!("the link to the turn broke: {e}")));
                }
            }
        }
    }
}

impl Kept {
    // False when bytes before these are missing.
    fn keep(&mut self, said: &Told) -> io::Result<bool> {
        let (file, len, at, data, bounded) = match said {
            Told::Out { at, data } => (&mut self.out, &mut self.at.0, *at, data, self.feed.is_none() && !self.verify),
            Told::Err { at, data } => (&mut self.err, &mut self.at.1, *at, data, self.feed.is_none()),
            Told::Here | Told::Gap | Told::Found { .. } | Told::Ended(_) | Told::Lost { .. } => return Ok(true),
        };
        let Some(bytes) = encoding::unbase64(data).filter(|_| at == *len) else { return Ok(false) };
        *len += bytes.len() as u64;
        if bounded && *len > WORK_MOST {
            self.over = true;
            return Ok(true);
        }
        file.write_all(&bytes)?;
        Ok(true)
    }

    // False when bytes before these are missing. Each link sends them from the start.
    fn found(&mut self, dir: &JobDir, at: u64, data: &str) -> io::Result<bool> {
        if at == 0 {
            self.pack = Some((File::create(dir.findings())?, 0));
        }
        let Some((file, len)) = self.pack.as_mut().filter(|(_, len)| *len == at) else { return Ok(false) };
        let Some(bytes) = encoding::unbase64(data) else { return Ok(false) };
        *len += bytes.len() as u64;
        // Longer than any turn's, it is left without its end, and so read as none.
        if *len <= PACK_MOST {
            file.write_all(&bytes)?;
        }
        Ok(true)
    }

    // What the link wasn't sent yet of the input.
    fn input(&mut self, sent: &mut u64) -> io::Result<Vec<Tell>> {
        let mut asks = Vec::new();
        loop {
            let mut bytes = Vec::new();
            self.fed.seek(SeekFrom::Start(*sent))?;
            Read::by_ref(&mut self.fed).take(CHUNK as u64).read_to_end(&mut bytes)?;
            if bytes.is_empty() {
                return Ok(asks);
            }
            asks.push(Tell::Input { at: *sent, data: encoding::base64(&bytes) });
            *sent += bytes.len() as u64;
        }
    }

    // Once a whole piece more is on the disk, the container may drop it.
    fn saved(&mut self) -> io::Result<Option<Tell>> {
        let whole = Some((self.at.0 / PIECE, self.at.1 / PIECE));
        if self.saved == whole {
            return Ok(None);
        }
        self.out.sync_data()?;
        self.err.sync_data()?;
        self.saved = whole;
        Ok(Some(Tell::Saved { out: self.at.0, err: self.at.1 }))
    }
}
