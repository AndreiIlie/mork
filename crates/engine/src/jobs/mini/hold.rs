//! `mork container-hold <job> <Mork's variables, by comma> <program> <args…>`: in a seat's container, the one process that
//! starts a turn's CLI or Mork's own work there, keeps its input open and records what it says and how it ends.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mork_types::config::Cli;

use super::login::{Expected, STARTS, Unproved, agy_home, clean, codex_home};
use super::record::{Ended, Recorder, STEP, TurnDir};
use crate::jobs::docker_attach::owned::BINARY;
use crate::jobs::procs::libc_sig;
use crate::{clock, files};

const KILL_AFTER: Duration = Duration::from_secs(10);
// The most a pipe can hold unless root made it larger: all that a CLI can have left in it.
const LEFT: usize = 1 << 20;

pub fn main(args: &[String]) -> i32 {
    let [job, named, argv @ ..] = args else { return usage() };
    if argv.is_empty() {
        return usage();
    }
    match TurnDir::of(job).and_then(|dir| held(&dir, job, named, argv)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("container-hold: {e}");
            1
        }
    }
}

fn usage() -> i32 {
    eprintln!("usage: mork container-hold <job> <Mork's variables, by comma> <program> <args…>");
    2
}

fn held(dir: &TurnDir, job: &str, named: &str, argv: &[String]) -> io::Result<()> {
    let _lock = begin(dir)?;
    let ended = match others(dir)? {
        // The login's copy there is that turn's.
        Some(why) => refused(why),
        None => {
            let ended = signed_in(dir, job, named, argv);
            let left = super::vibe_home::cleared().err();
            Ended { left, ..ended? }
        }
    };
    files::write_json(&dir.exit(), &ended)
}

fn refused(why: String) -> Ended {
    Ended { error: Some(why), ..Ended::default() }
}

// How the turn's CLI is started.
struct Start<'a> {
    argv: &'a [String],
    named: &'a str,
    // The account Claude must show before it is given anything.
    login: Option<Expected>,
    // The variable that names the CLI's own folder, where Mork chooses it.
    home: Option<(&'static str, PathBuf)>,
    // The turn whose handed login Vibe's copy follows.
    follows: Option<&'a str>,
    // None for Mork's own work: it signs in to nothing, and is asked to end with all it started.
    cli: Option<Cli>,
}

fn signed_in(dir: &TurnDir, job: &str, named: &str, argv: &[String]) -> io::Result<Ended> {
    if argv[0] == BINARY {
        return Ok(ran(dir, &Start { argv, named, login: None, home: None, follows: None, cli: None })?.0);
    }
    // From here on the clone's files are its seat's: no install of Mork's puts them back any more.
    if let Err(e) = std::fs::remove_file(crate::jobs::container_work::UNUSED)
        && !matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
    {
        return Ok(refused(format!("its clone couldn't be handed to it: {e}")));
    }
    if let Err(e) = super::findings::put_in(job) {
        return Ok(refused(format!("the findings of its card's review couldn't be put in its clone: {e}")));
    }
    let cli = crate::cli::of_program(&argv[0]).unwrap_or(Cli::Claude);
    let ready = match cli {
        Cli::Codex => super::skills::linked().and_then(|()| codex_home(job)).map(|dir| Some(("CODEX_HOME", dir))),
        Cli::Agy => super::skills::linked().and_then(|()| agy_home(job)).map(|()| None),
        Cli::Vibe => {
            super::skills::linked().and_then(|()| super::vibe_home::ready(job)).map(|dir| Some(("VIBE_HOME", dir)))
        }
        Cli::Claude => return claude(dir, job, named, argv),
    };
    match ready {
        Ok(home) => {
            let follows = (cli == Cli::Vibe).then_some(job);
            Ok(ran(dir, &Start { argv, named, login: None, home, follows, cli: Some(cli) })?.0)
        }
        Err(why) => Ok(refused(why)),
    }
}

// Runs Claude, started again only while it neither shows its account nor was told or said anything.
fn claude(dir: &TurnDir, job: &str, named: &str, argv: &[String]) -> io::Result<Ended> {
    let mut starts = 0;
    loop {
        starts += 1;
        let login = match Expected::of(job) {
            Ok(login) => login,
            Err(why) => return Ok(refused(why)),
        };
        let start = Start { argv, named, login: Some(login), home: None, follows: None, cli: Some(Cli::Claude) };
        let (ended, unproved) = ran(dir, &start)?;
        let (Some(why), Some(login)) = (unproved, &start.login) else { return Ok(ended) };
        let untouched = (ended.out, ended.err) == (0, 0) && ended.error.is_none() && !dir.end().exists();
        if why != Unproved::Silent || starts == STARTS || !untouched {
            return Ok(Ended { error: Some(login.words(why)), ..ended });
        }
    }
}

// The folder appears whole and locked, once: a second holder of the turn finds it and goes no further.
fn begin(dir: &TurnDir) -> io::Result<File> {
    let (Some(all), Some(name)) = (dir.0.parent(), dir.0.file_name()) else {
        return Err(io::Error::other("no folder for the turn"));
    };
    let new = TurnDir(all.join(format!(".new-{}", name.to_string_lossy())));
    std::fs::create_dir_all(&new.0)?;
    let mut lock = OpenOptions::new().create(true).truncate(true).write(true).open(new.lock())?;
    if !mork_sys::try_lock_exclusive(&lock)? {
        return Err(io::Error::other("another holder begins this turn"));
    }
    write!(lock, "{}", mork_sys::getpid())?;
    File::create(new.input())?;
    std::fs::rename(&new.0, &dir.0)?;
    Ok(lock)
}

// Removes the turns before this one, unless the CLI of one still runs.
fn others(dir: &TurnDir) -> io::Result<Option<String>> {
    let all = dir.0.parent().map(std::fs::read_dir).transpose()?.into_iter().flatten();
    for other in all.filter_map(Result::ok).map(|e| TurnDir(e.path())).filter(|o| o.0 != dir.0) {
        if other.held() {
            return Ok(Some("another turn's CLI still runs in the container, so this one wasn't started".into()));
        }
        std::fs::remove_dir_all(&other.0)?;
    }
    Ok(None)
}

// The CLI's end, and why it was given nothing, if so.
fn ran(dir: &TurnDir, start: &Start<'_>) -> io::Result<(Ended, Option<Unproved>)> {
    let argv = start.argv;
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    match start.cli {
        // The image may point Git at another repository or configuration than the clone's.
        None => crate::jobs::launch::without_git_env(&mut cmd),
        Some(cli) => clean(&mut cmd, cli, start.named),
    }
    if let Some((name, home)) = &start.home {
        cmd.env(name, home);
    }
    // It dies with this process: nobody else would know that it runs.
    mork_sys::prepare_held_spawn(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Ok((refused(format!("`{}` can't run in the container: {e}", argv[0])), None));
        }
    };
    let (exited, broken, unproved) = (AtomicBool::new(false), AtomicBool::new(false), OnceLock::new());
    let (stdin, out, err) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    std::thread::scope(|s| {
        let record = |stream, pipe: Option<Box<dyn Pipe>>| {
            let (exited, broken) = (&exited, &broken);
            s.spawn(move || {
                let kept = pipe.map_or(Ok(0), |p| recorded(dir, stream, p, exited));
                broken.fetch_or(kept.is_err(), Ordering::SeqCst);
                kept
            })
        };
        let out = record("out", out.map(|p| Box::new(p) as Box<dyn Pipe>));
        let err = record("err", err.map(|p| Box::new(p) as Box<dyn Pipe>));
        if let (Some(job), Some((_, home))) = (start.follows, &start.home) {
            s.spawn(|| super::vibe_home::follow(dir, job, home, &exited));
        }
        s.spawn(|| {
            let pipe = stdin?;
            let Some(why) = start.login.as_ref().and_then(|l| l.unproved(&exited)) else {
                return fed(dir, pipe, &exited).ok();
            };
            let _ = unproved.set(why);
            broken.store(true, Ordering::SeqCst);
            // Its input stays open until it is gone: closed, it would begin a turn of nothing.
            while !exited.load(Ordering::SeqCst) {
                clock::sleep(STEP);
            }
            None
        });
        let status = watched(dir, &mut child, &broken, start.cli.is_none());
        exited.store(true, Ordering::SeqCst);
        let join = |t: std::thread::ScopedJoinHandle<'_, io::Result<u64>>| {
            t.join().unwrap_or_else(|_| Err(io::Error::other("its recorder ended")))
        };
        let (status, out, err) = (status?, join(out), join(err));
        let why = out.as_ref().err().or(err.as_ref().err()).map(|e| format!("its output couldn't be recorded: {e}"));
        let (out, err) = (out.unwrap_or(0), err.unwrap_or(0));
        let ended = Ended { code: status.code(), signal: status.signal(), error: why, out, err, left: None };
        Ok((ended, unproved.get().copied()))
    })
}

// Waits for the CLI, and ends it alone when asked to, when its sign-in isn't proved, or when nothing it says can be kept
// any more.
fn watched(dir: &TurnDir, child: &mut Child, broken: &AtomicBool, group: bool) -> io::Result<ExitStatus> {
    let mut asked = None;
    // It leads a group of its own, which Mork's own work never leaves.
    let pid = child.id().cast_signed();
    let whom = if group { -pid } else { pid };
    loop {
        if let Some(status) = child.try_wait()? {
            // What it left running in its group ends with it: the clone is the next job's or turn's now.
            if group {
                let _ = mork_sys::kill(whom, libc_sig::KILL);
            }
            return Ok(status);
        }
        if broken.load(Ordering::SeqCst) || !dir.lock().exists() {
            mork_sys::kill(whom, libc_sig::KILL)?;
        } else if let Some(at) = asked {
            if clock::elapsed(at) >= KILL_AFTER {
                mork_sys::kill(whom, libc_sig::KILL)?;
            }
        } else if dir.end().exists() {
            asked = Some(clock::instant());
            let _ = mork_sys::kill(whom, libc_sig::TERM);
        }
        clock::sleep(STEP);
    }
}

trait Pipe: Read + AsRawFd + Send {}
impl<T: Read + AsRawFd + Send> Pipe for T {}

// Until the pipe ends, or the CLI has and nothing of it is left there: a script it started may keep the pipe open, and
// write to it, for good.
fn recorded(dir: &TurnDir, stream: &'static str, mut pipe: Box<dyn Pipe>, exited: &AtomicBool) -> io::Result<u64> {
    mork_sys::set_nonblocking(pipe.as_raw_fd())?;
    let mut to = Recorder { dir, stream, at: 0, file: None };
    let mut bytes = vec![0; 64 << 10];
    let mut left = LEFT;
    loop {
        let last = exited.load(Ordering::SeqCst);
        match pipe.read(&mut bytes) {
            Ok(0) => return Ok(to.at),
            Ok(n) => {
                to.keep(&bytes[..n])?;
                left = if last { left.saturating_sub(n) } else { LEFT };
                if left == 0 {
                    return Ok(to.at);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && last => return Ok(to.at),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => clock::sleep(STEP),
            Err(e) => return Err(e),
        }
    }
}

// The input as links add to it, until they say that it ends or the CLI has.
fn fed(dir: &TurnDir, mut pipe: ChildStdin, exited: &AtomicBool) -> io::Result<()> {
    mork_sys::set_nonblocking(pipe.as_raw_fd())?;
    let mut from = File::open(dir.input())?;
    let mut bytes = vec![0; 64 << 10];
    loop {
        let closed = dir.closed().exists();
        let n = from.read(&mut bytes)?;
        let mut rest = &bytes[..n];
        while !rest.is_empty() && !exited.load(Ordering::SeqCst) {
            match pipe.write(rest) {
                Ok(n) => rest = &rest[n..],
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {
                    clock::sleep(STEP);
                }
                Err(e) => return Err(e),
            }
        }
        if exited.load(Ordering::SeqCst) || (n == 0 && closed) {
            return Ok(());
        }
        if n == 0 {
            clock::sleep(STEP);
        }
    }
}
