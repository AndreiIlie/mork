// The findings of a container card's review in a seat's clone: those that a turn is handed are put in before its CLI
// starts, and what the seat wrote is brought out once the CLI ended.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use mork_core::reviews::registry::{ENTRIES, EXISTING, FOLDER, NEW};
use mork_types::review::registry::{Handed, HandedFolder};

use super::record::{BEAT, CHUNK, Told};
use crate::jobs::findings::{self, Content, Left, Said, Unread, pack, packed, plain};
use crate::snapshots::tree;
use crate::{clock, encoding, files};

/// What a turn's findings are listed in, beside a folder for each content.
pub const LIST: &str = "list.json";
// In the clone: up to which number the seat's own findings were taken out of `new/`, where they were written.
const NUMBERED: &str = "numbered";
// In the clone: a folder on its way to `existing/`.
const PART: &str = ".part";
// How many paths tell how a copy differs.
const NAMED: usize = 3;

struct Seat {
    clone: PathBuf,
    // What the host put in the container for this turn.
    from: PathBuf,
    handed: Handed,
}

/// Brings the clone's findings in step with what turn `job` was handed.
pub(super) fn put_in(job: &str) -> io::Result<()> {
    Seat::of(job)?.map_or(Ok(()), |seat| seat.put_in())
}

/// Tells what the seat wrote in turn `job`, as one pack. Whatever keeps that from being read leaves the pack without its
/// end, which fails the turn on the host: an error here is only that nobody listens.
pub(super) fn bring_out(job: &str, tell: fn(&Told) -> io::Result<()>) -> io::Result<()> {
    let Some(seat) = Seat::of(job).ok().flatten().filter(|s| s.handed.writes) else { return Ok(()) };
    let mut to = Telling { tell, at: 0, held: Vec::new() };
    let mut beat = clock::instant();
    let mut alive = || {
        if clock::elapsed(beat) >= BEAT {
            beat = clock::instant();
            tell(&Told::Here)?;
        }
        Ok(())
    };
    seat.brought(&mut alive, &mut |at, said| pack(&mut to, at, &said))?;
    packed(&mut to)?;
    to.flush()
}

// A pack on its way to the host.
struct Telling {
    tell: fn(&Told) -> io::Result<()>,
    at: u64,
    held: Vec<u8>,
}

impl Write for Telling {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let room = (CHUNK - self.held.len()).min(bytes.len());
        self.held.extend_from_slice(&bytes[..room]);
        if self.held.len() == CHUNK {
            self.flush()?;
        }
        Ok(room)
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.held.is_empty() {
            (self.tell)(&Told::Found { at: self.at, data: encoding::base64(&self.held) })?;
            self.at += self.held.len() as u64;
            self.held.clear();
        }
        Ok(())
    }
}

type Alive<'a> = &'a mut dyn FnMut() -> io::Result<()>;
type Tell<'a> = &'a mut dyn FnMut(&str, Said) -> io::Result<()>;

impl Seat {
    fn of(job: &str) -> io::Result<Option<Self>> {
        let from = super::handed_findings(job);
        let handed = files::read_json::<Handed>(&from.join(LIST))?;
        Ok(handed.map(|handed| Self { clone: PathBuf::from(&handed.clone), from, handed }))
    }

    fn put_in(&self) -> io::Result<()> {
        let all = Path::new(FOLDER);
        for folder in all.parent().into_iter().chain([all, &all.join(EXISTING)]) {
            self.folder(folder)?;
        }
        if self.handed.writes {
            self.folder(&all.join(NEW))?;
        }
        self.existing(&all.join(EXISTING))?;
        self.moved()
    }

    // Makes the folder, in place of a link or file that the seat left there.
    fn folder(&self, rel: &Path) -> io::Result<()> {
        let there = std::fs::symlink_metadata(self.clone.join(rel));
        if there.is_ok_and(|m| !m.is_dir()) {
            mork_sys::remove_beneath(&self.clone, rel)?;
        }
        mork_sys::mkdir_beneath(&self.clone, rel)
    }

    fn open(&self, rel: &Path) -> io::Result<File> {
        mork_sys::open_dir_beneath(&File::open(&self.clone)?, rel)
    }

    // `existing/` holds what was handed and nothing else. The seat's own stays as it has it; others' are as handed.
    fn existing(&self, at: &Path) -> io::Result<()> {
        let dir = self.open(at)?;
        for name in names(&dir, usize::MAX)? {
            if self.listed(&name).is_none() {
                tree::remove(&self.clone.join(at).join(name))?;
            }
        }
        for f in &self.handed.folders {
            let name = f.n.to_string();
            let kept = if f.own {
                mork_sys::open_dir_beneath(&dir, Path::new(&name)).is_ok()
            } else {
                read(&dir, OsStr::new(&name)).is_ok_and(|c| c.hash() == f.hash)
            };
            if !kept {
                self.place(f, &at.join(name)).map_err(|e| io::Error::other(format!("finding {}: {e}", f.n)))?;
            }
        }
        Ok(())
    }

    fn listed(&self, name: &OsStr) -> Option<&HandedFolder> {
        self.handed.folders.iter().find(|f| name == f.n.to_string().as_str())
    }

    fn place(&self, f: &HandedFolder, to: &Path) -> io::Result<()> {
        let copy = self.copy(f).ok_or_else(|| io::Error::other("its copy from the host isn't whole"))?;
        let part = Path::new(FOLDER).join(PART);
        for old in [&part, to] {
            tree::remove(&self.clone.join(old))?;
        }
        copy.write(&self.clone, &part)?;
        mork_sys::move_dir_beneath(&self.clone, &part, &self.clone, to)
    }

    fn copy(&self, f: &HandedFolder) -> Option<Content> {
        let copy = read(&File::open(&self.from).ok()?, OsStr::new(&f.hash)).ok()?;
        (copy.hash() == f.hash).then_some(copy)
    }

    // A numbered finding is no longer under `new/`. Each number is looked at once: its author may write a later finding of
    // the same name and text.
    fn moved(&self) -> io::Result<()> {
        let (all, marker) = (Path::new(FOLDER), Path::new(FOLDER).join(NUMBERED));
        let had = files::read_to_string_beneath(&self.clone, &marker).ok().and_then(|n| n.parse().ok()).unwrap_or(0);
        let since: Vec<_> = self.handed.numbered.iter().filter(|e| e.n > had).collect();
        let Some(last) = since.iter().map(|e| e.n).max() else { return Ok(()) };
        let new = self.open(&all.join(NEW))?;
        for e in since.iter().filter(|e| plain(&e.name)) {
            if read(&new, OsStr::new(&e.name)).is_ok_and(|c| c.hash() == e.hash) {
                tree::remove(&self.clone.join(all).join(NEW).join(&e.name))?;
            }
        }
        tree::remove(&self.clone.join(&marker))?;
        mork_sys::write_beneath(&self.clone, &marker, last.to_string().as_bytes())
    }

    fn brought(&self, alive: Alive<'_>, tell: Tell<'_>) -> io::Result<()> {
        let mut left = Left::default();
        let mut fits = |read: Result<Content, Unread>| match read {
            Ok(c) if left.takes(&c) => Said::Holds(c),
            Ok(_) => Said::Not(Unread::Together),
            Err(why) => Said::Not(why),
        };
        let clone = File::open(&self.clone).ok();
        let all = clone.map_or(Ok(None), |dir| within(&dir, FOLDER, tell))?;
        let part = |name, tell: Tell<'_>| all.as_ref().map_or(Ok(None), |dir| within(dir, name, tell));
        // In its author's order of names, which is the order of the numbers too.
        if let Some(new) = part(NEW, tell)? {
            for name in listed(&new, NEW, tell)? {
                let said = if name.to_str().is_some_and(plain) {
                    fits(findings::read(&new, &name, alive))
                } else {
                    Said::Not(Unread::Misnamed)
                };
                tell(&format!("{NEW}/{}", name.to_string_lossy()), said)?;
            }
        }
        let existing = part(EXISTING, tell)?;
        let there: BTreeSet<OsString> =
            existing.as_ref().map(|dir| listed(dir, EXISTING, tell)).transpose()?.into_iter().flatten().collect();
        for f in &self.handed.folders {
            let name = f.n.to_string();
            let is = existing.as_ref().filter(|_| there.contains(OsStr::new(&name)));
            let is = is.map(|dir| findings::read(dir, OsStr::new(&name), alive));
            let said = match is {
                Some(Ok(c)) if c.hash() == f.hash => continue,
                Some(is) if f.own => fits(is),
                None if f.own => continue,
                is => Said::Altered(self.altered(f, is.and_then(Result::ok))),
            };
            tell(&format!("{EXISTING}/{name}"), said)?;
        }
        for name in there.iter().filter(|name| self.listed(name).is_none()) {
            tell(&format!("{EXISTING}/{}", name.to_string_lossy()), Said::Not(Unread::Stray))?;
        }
        for name in all.map(|dir| listed(&dir, ".", tell)).transpose()?.into_iter().flatten() {
            if ![NEW, EXISTING, NUMBERED, PART].iter().any(|own| name == *own) {
                tell(&name.to_string_lossy(), Said::Not(Unread::Stray))?;
            }
        }
        Ok(())
    }

    // Where another author's folder isn't as it was handed: a few paths, or none when it is gone or can't be read.
    fn altered(&self, f: &HandedFolder, is: Option<Content>) -> Vec<String> {
        let mut paths = is.zip(self.copy(f)).map(|(is, was)| is.differs(&was)).unwrap_or_default();
        paths.truncate(NAMED);
        paths
    }
}

fn read(dir: &File, name: &OsStr) -> Result<Content, Unread> {
    findings::read(dir, name, &mut || Ok(()))
}

fn names(dir: &File, most: usize) -> io::Result<Vec<OsString>> {
    let all = mork_sys::read_dir_of(dir)?.take(most);
    let mut names = all.map(|e| e.map(|e| e.file_name())).collect::<io::Result<Vec<_>>>()?;
    names.sort();
    Ok(names)
}

// A folder of the seat's findings; none when it isn't there, which is told only if something else is.
fn within(all: &File, name: &str, tell: Tell<'_>) -> io::Result<Option<File>> {
    match mork_sys::open_dir_beneath(all, Path::new(name)) {
        Ok(dir) => Ok(Some(dir)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => tell(name, Said::Not(Unread::NotAFolder)).map(|()| None),
    }
}

// What stands in a folder that the seat writes, unless that is more than any turn brings out.
fn listed(dir: &File, at: &str, tell: Tell<'_>) -> io::Result<Vec<OsString>> {
    let why = match names(dir, ENTRIES + 1) {
        Ok(names) if names.len() <= ENTRIES => return Ok(names),
        Ok(_) => Unread::Entries,
        Err(_) => Unread::Changed,
    };
    tell(at, Said::Not(why)).map(|()| Vec::new())
}
