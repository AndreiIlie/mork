//! `mork container-link <job> <out> <err>`: in a seat's container, one session of the Mini-Mork with a turn. It brings
//! out what the holder recorded from those two positions on and takes the CLI's input in. Losing it loses nothing.

use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::time::Duration;

use super::record::{BEAT, CHUNK, Ended, STEP, Tell, Told, TurnDir, is_gap, read_at};
use super::vibe_home::cleared;
use crate::jobs::folder::REPORTED;
use crate::jobs::procs::libc_sig;
use crate::{clock, encoding, files};

// How long the holder, already started, may take to make its folder.
const BEGINS: Duration = Duration::from_secs(10);
// How long a holder may take to end its CLI before it is ended itself, the CLI with it.
const HOLDER: Duration = Duration::from_secs(15);

pub fn main(args: &[String]) -> i32 {
    let at = |n: usize| args.get(n).and_then(|a| a.parse::<u64>().ok());
    let (Some(job), Some(out), Some(err)) = (args.first(), at(1), at(2)) else {
        eprintln!("usage: mork container-link <job> <out> <err>");
        return 2;
    };
    let dir = match TurnDir::of(job) {
        Ok(dir) => dir,
        Err(e) => {
            let ended = Ended { error: Some(e.to_string()), ..Ended::default() };
            return i32::from(tell(&Told::Ended(ended)).is_err());
        }
    };
    match brought(&dir, job, out, err) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("container-link: {e}");
            1
        }
    }
}

fn tell(told: &Told) -> io::Result<()> {
    let mut line = serde_json::to_vec(told)?;
    line.push(b'\n');
    let mut to = io::stdout().lock();
    to.write_all(&line)?;
    to.flush()
}

fn brought(dir: &TurnDir, job: &str, mut out: u64, mut err: u64) -> io::Result<()> {
    if let Some(early) = wait_begin(dir)? {
        return tell(&early);
    }
    let start = clock::instant();
    let own = TurnDir(dir.0.clone());
    std::thread::spawn(move || {
        if let Err(e) = taken_in(&own) {
            eprintln!("container-link: {e}");
        }
        // Nobody listens any more.
        std::process::exit(0);
    });
    let (mut beat, mut gap) = (start, false);
    loop {
        if clock::elapsed(beat) >= BEAT {
            beat = clock::instant();
            tell(&Told::Here)?;
        }
        // Read before the output: what is there after them is all there will be.
        let held = dir.held();
        let ended = if held { None } else { dir.ended() };
        let mut moved = false;
        for (stream, at) in [("out", &mut out), ("err", &mut err)] {
            let bytes = read_at(dir, stream, *at)?;
            if bytes.is_empty() {
                continue;
            }
            let data = encoding::base64(&bytes);
            tell(&if stream == "out" { Told::Out { at: *at, data } } else { Told::Err { at: *at, data } })?;
            *at += bytes.len() as u64;
            moved = true;
        }
        if moved {
            continue;
        }
        let lost = |words: &str| tell(&Told::Lost { what: words.into(), left: cleared().err() });
        match ended {
            Some(e) if (e.out, e.err) == (out, err) => {
                if e.error.is_none() && !stopped(dir) {
                    super::findings::bring_out(job, tell)?;
                }
                return tell(&Told::Ended(Ended { left: cleared().err(), ..e }));
            }
            Some(_) => return lost("part of its recorded output is gone from the container"),
            None if !held && !dir.lock().exists() => {
                // Its holder can't be seen any more, and may still be ending.
                let _ = cleared();
                let (what, left) = ("its records were deleted in the container", "its process can't be seen any more");
                return tell(&Told::Lost { what: what.into(), left: Some(left.into()) });
            }
            None if !held => {
                return lost("the process that held its CLI in the container was killed, and the CLI with it");
            }
            None => {
                if !gap && (is_gap(dir, "out", out) || is_gap(dir, "err", err)) {
                    gap = true;
                    tell(&Told::Gap)?;
                }
                clock::sleep(STEP);
            }
        }
    }
}

fn wait_begin(dir: &TurnDir) -> io::Result<Option<Told>> {
    let start = clock::instant();
    if !dir.lock().exists()
        && let Some(turns) = dir.0.parent()
        && let Err(e) = std::fs::create_dir_all(turns)
    {
        return Ok(Some(home_unusable(turns, &e)));
    }
    while !dir.lock().exists() {
        if clock::elapsed(start) > BEGINS {
            if let Some(turns) = dir.0.parent()
                && let Some(e) = unwritable(turns)
            {
                return Ok(Some(home_unusable(turns, &e)));
            }
            let what = "nothing of it is recorded in the container".to_owned();
            return Ok(Some(Told::Lost { what, left: Some("its process may still start".into()) }));
        }
        clock::sleep(STEP);
    }
    Ok(None)
}

fn home_unusable(turns: &Path, e: &io::Error) -> Told {
    let error = Some(format!("the image's user can't write its home ({}): {e}", turns.display()));
    Told::Ended(Ended { error, ..Ended::default() })
}

// A directory probe avoids ENOTDIR if a holder's cleanup ever races with it.
fn unwritable(turns: &Path) -> Option<io::Error> {
    if let Err(e) = std::fs::create_dir_all(turns) {
        return Some(e);
    }
    let probe = turns.join(format!(".probe-{}", mork_sys::getpid()));
    match std::fs::create_dir(&probe) {
        Ok(()) => {
            let _ = std::fs::remove_dir(&probe);
            None
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
        Err(e) => Some(e),
    }
}

fn taken_in(dir: &TurnDir) -> io::Result<()> {
    let mut lines = BufReader::new(io::stdin().lock());
    let mut line = Vec::new();
    while lines.by_ref().take(CHUNK as u64 * 2).read_until(b'\n', &mut line)? > 0 {
        match serde_json::from_slice(&line)? {
            Tell::Input { at, data } => {
                let bytes = encoding::unbase64(&data).ok_or_else(|| io::Error::other("input that isn't base64"))?;
                add_input(dir, at, &bytes)?;
            }
            Tell::Close => drop(std::fs::File::create(dir.closed())?),
            Tell::End { reported } => end(dir, reported)?,
            Tell::Saved { out, err } => {
                dir.saved("out", out);
                dir.saved("err", err);
            }
        }
        line.clear();
    }
    Ok(())
}

// Another link may still be adding the same bytes: each adds only what is missing, one at a time.
fn add_input(dir: &TurnDir, at: u64, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().append(true).open(dir.input())?;
    while !mork_sys::try_lock_exclusive(&file)? {
        clock::sleep(STEP);
    }
    let have = file.metadata()?.len();
    let known = have.checked_sub(at).ok_or_else(|| io::Error::other("input before this is missing"))?;
    let known = usize::try_from(known).unwrap_or(usize::MAX).min(bytes.len());
    file.write_all(&bytes[known..])
}

// A turn that was asked to end before it had reported.
fn stopped(dir: &TurnDir) -> bool {
    std::fs::read_to_string(dir.end()).is_ok_and(|why| why != REPORTED)
}

fn end(dir: &TurnDir, reported: bool) -> io::Result<()> {
    files::write_whole(&dir.end(), if reported { REPORTED.as_bytes() } else { b"" })?;
    let dir = TurnDir(dir.0.clone());
    std::thread::spawn(move || {
        clock::sleep(HOLDER);
        let pid = std::fs::read_to_string(dir.lock()).ok().and_then(|p| p.trim().parse().ok());
        if let Some(pid) = pid.filter(|p: &i32| *p > 1 && dir.held()) {
            let _ = mork_sys::kill(pid, libc_sig::KILL);
        }
    });
    Ok(())
}
