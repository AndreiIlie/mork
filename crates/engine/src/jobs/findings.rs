//! A finding's folder between a seat's clone and the host (fac-1028): its content, its hash, and the pack that brings a
//! turn's folders out. All of it is its seat's to write: it is read within limits and through no link, and not trusted.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path};

use mork_core::reviews::registry::{BYTES, ENTRIES, LEVELS};
use serde::{Deserialize, Serialize};

use crate::files::sha256_hex;

/// The largest pack: what a turn may bring out, with room for the names in it.
pub const PACK_MOST: u64 = BYTES + 2 * HEAD_MOST;
// The longest line that names a folder's entries.
const HEAD_MOST: u64 = 16 << 20;
const PIECE: u64 = 1 << 20;

/// What a folder holds, by path: each entry of it, sorted, and so a folder before what is in it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Content(pub BTreeMap<String, Entry>);

#[derive(Debug, PartialEq, Eq)]
pub enum Entry {
    Folder,
    File {
        exec: bool,
        bytes: Vec<u8>,
    },
    /// A link, or a file of another kind.
    Special,
    /// Its name is no plain UTF-8, and its path here only shows it.
    Misnamed,
}

/// Why a folder wasn't brought out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Unread {
    /// Nothing that a finding could be is expected there.
    Stray,
    /// Its name is no plain UTF-8, and what names it here only shows it.
    Misnamed,
    NotAFolder,
    Levels,
    Entries,
    Bytes,
    /// Alone it is within the limits, but not with the turn's other folders.
    Together,
    /// It couldn't be read, or changed meanwhile.
    Changed,
}

/// What a pack says of one folder, named by its path under the clone's findings.
#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    Holds(Content),
    /// Another author's, by some of the paths that differ from what the seat was handed.
    Altered(Vec<String>),
    Not(Unread),
}

#[derive(Serialize, Deserialize)]
struct Head {
    at: String,
    what: What,
}

// The bytes of a folder's files follow its line, in its order.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum What {
    Holds(Vec<(String, Shape)>),
    Altered(Vec<String>),
    Not(Unread),
    End,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Shape {
    Folder,
    File { exec: bool, len: u64 },
    Special,
    Misnamed,
}

/// A name that shows as it is, and is one file's or folder's.
pub fn plain(name: &str) -> bool {
    let one = matches!(Path::new(name).components().collect::<Vec<_>>()[..], [Component::Normal(n)] if n == name);
    one && !name.chars().any(char::is_control)
}

/// What the entries and bytes of folders may still come to.
#[derive(Debug, Clone, Copy)]
pub struct Left {
    entries: usize,
    bytes: u64,
}

impl Default for Left {
    fn default() -> Self {
        Self { entries: ENTRIES, bytes: BYTES }
    }
}

impl Left {
    fn entry(&mut self) -> Result<(), Unread> {
        self.entries = self.entries.checked_sub(1).ok_or(Unread::Entries)?;
        Ok(())
    }

    fn file(&mut self, len: u64) -> Result<(), Unread> {
        self.bytes = self.bytes.checked_sub(len).ok_or(Unread::Bytes)?;
        Ok(())
    }

    /// Takes a folder's share. False when it is more than what is left.
    pub fn takes(&mut self, content: &Content) -> bool {
        let mut left = *self;
        let within = left.entry().and_then(|()| {
            content.0.values().try_for_each(|e| {
                left.entry()?;
                left.file(if let Entry::File { bytes, .. } = e { bytes.len() as u64 } else { 0 })
            })
        });
        if within.is_ok() {
            *self = left;
        }
        within.is_ok()
    }
}

/// Reads folder `name` of the open folder `dir`, calling `alive` as it goes: that may take a while.
pub fn read(dir: &File, name: &OsStr, alive: &mut dyn FnMut() -> io::Result<()>) -> Result<Content, Unread> {
    let mut walk = Walk { left: Left::default(), found: BTreeMap::new(), alive };
    walk.left.entry()?;
    let folder = mork_sys::open_dir_beneath(dir, Path::new(name)).map_err(|_| Unread::NotAFolder)?;
    walk.folder(&folder, "", 1)?;
    Ok(Content(walk.found))
}

struct Walk<'a> {
    left: Left,
    found: BTreeMap<String, Entry>,
    alive: &'a mut dyn FnMut() -> io::Result<()>,
}

impl Walk<'_> {
    fn folder(&mut self, dir: &File, at: &str, level: usize) -> Result<(), Unread> {
        for e in mork_sys::read_dir_of(dir).map_err(changed)? {
            self.left.entry()?;
            (self.alive)().map_err(changed)?;
            let e = e.map_err(changed)?;
            let (name, kind) = (e.file_name(), e.file_type().map_err(changed)?);
            let shown = name.to_string_lossy();
            let path = if at.is_empty() { shown.clone().into_owned() } else { format!("{at}/{shown}") };
            if name.to_str().is_none_or(|n| !plain(n)) {
                self.found.insert(path, Entry::Misnamed);
            } else if kind.is_dir() {
                if level == LEVELS {
                    return Err(Unread::Levels);
                }
                let sub = mork_sys::open_dir_beneath(dir, Path::new(&name)).map_err(changed)?;
                self.found.insert(path.clone(), Entry::Folder);
                self.folder(&sub, &path, level + 1)?;
            } else if kind.is_file() {
                let file = mork_sys::open_file_beneath(dir, Path::new(&name)).map_err(changed)?;
                let entry = self.file(file)?;
                self.found.insert(path, entry);
            } else {
                self.found.insert(path, Entry::Special);
            }
        }
        Ok(())
    }

    fn file(&mut self, mut file: File) -> Result<Entry, Unread> {
        let is = file.metadata().map_err(changed)?;
        if !is.is_file() {
            return Err(Unread::Changed);
        }
        let mut bytes = Vec::new();
        loop {
            (self.alive)().map_err(changed)?;
            let got = Read::by_ref(&mut file).take(PIECE).read_to_end(&mut bytes).map_err(changed)?;
            if got == 0 {
                return Ok(Entry::File { exec: is.permissions().mode() & 0o111 != 0, bytes });
            }
            self.left.file(got as u64)?;
        }
    }
}

fn changed(_: io::Error) -> Unread {
    Unread::Changed
}

impl Content {
    /// The hash that names it: the same for the same paths, bytes and executable files alone.
    pub fn hash(&self) -> String {
        sha256_hex(self.lines().collect::<Vec<_>>().concat().as_bytes())
    }

    // Each entry as one line that no other entry gives.
    fn lines(&self) -> impl Iterator<Item = String> {
        self.0.iter().map(|(path, e)| {
            let what = match e {
                Entry::Folder => "folder".to_owned(),
                Entry::File { exec, bytes } => {
                    format!("{} {}", if *exec { "program" } else { "file" }, sha256_hex(bytes))
                }
                Entry::Special => "special".to_owned(),
                Entry::Misnamed => "misnamed".to_owned(),
            };
            format!("{}\n", serde_json::json!([path, what]))
        })
    }

    /// The paths that aren't alike in both.
    pub fn differs(&self, other: &Self) -> Vec<String> {
        let (mine, theirs): (Vec<String>, Vec<String>) = (self.lines().collect(), other.lines().collect());
        let of = |c: &Self, lines: &[String], those: &[String]| -> Vec<String> {
            c.0.keys().zip(lines).filter(|(_, l)| !those.contains(l)).map(|(path, _)| path.clone()).collect()
        };
        let mut out = of(self, &mine, &theirs);
        out.extend(of(other, &theirs, &mine));
        out.sort();
        out.dedup();
        out
    }

    /// Writes it as folder `rel` beneath `root`, which holds the folder it goes in and nothing of that name. Every user
    /// may read it: the host's copy is read by a container's.
    pub fn write(&self, root: &Path, rel: &Path) -> io::Result<()> {
        let open_to =
            |to: &Path, mode| mork_sys::open_beneath(root, to)?.set_permissions(std::fs::Permissions::from_mode(mode));
        mork_sys::mkdir_beneath(root, rel)?;
        open_to(rel, 0o755)?;
        for (path, e) in &self.0 {
            let to = rel.join(path);
            match e {
                Entry::Folder => mork_sys::mkdir_beneath(root, &to)?,
                Entry::File { bytes, .. } => mork_sys::write_beneath(root, &to, bytes)?,
                Entry::Special | Entry::Misnamed => return Err(io::Error::other(format!("{path} can't be written"))),
            }
            open_to(&to, if matches!(e, Entry::File { exec: false, .. }) { 0o644 } else { 0o755 })?;
        }
        Ok(())
    }
}

/// Adds one folder to a pack.
pub fn pack(to: &mut impl Write, at: &str, said: &Said) -> io::Result<()> {
    let what = match said {
        Said::Holds(content) => What::Holds(content.0.iter().map(|(path, e)| (path.clone(), shape(e))).collect()),
        Said::Altered(paths) => What::Altered(paths.clone()),
        Said::Not(why) => What::Not(*why),
    };
    line(to, &Head { at: at.to_owned(), what })?;
    if let Said::Holds(content) = said {
        for e in content.0.values() {
            if let Entry::File { bytes, .. } = e {
                to.write_all(bytes)?;
            }
        }
    }
    Ok(())
}

/// Ends a pack. One without its end was cut short.
pub fn packed(to: &mut impl Write) -> io::Result<()> {
    line(to, &Head { at: String::new(), what: What::End })
}

fn line(to: &mut impl Write, head: &Head) -> io::Result<()> {
    let mut line = serde_json::to_vec(head)?;
    line.push(b'\n');
    to.write_all(&line)
}

fn bad(why: &str) -> io::Error {
    io::Error::other(format!("what its container sent {why}"))
}

fn shape(e: &Entry) -> Shape {
    match e {
        Entry::Folder => Shape::Folder,
        Entry::File { exec, bytes } => Shape::File { exec: *exec, len: bytes.len() as u64 },
        Entry::Special => Shape::Special,
        Entry::Misnamed => Shape::Misnamed,
    }
}

/// Reads a pack, one folder in memory at a time.
pub struct Pack<R> {
    from: R,
    left: Left,
}

impl<R: BufRead> Pack<R> {
    pub fn new(from: R) -> Self {
        Self { from, left: Left::default() }
    }

    /// The next folder, or none after the last. An error for what no turn's end writes.
    pub fn folder(&mut self) -> io::Result<Option<(String, Said)>> {
        let mut line = Vec::new();
        self.from.by_ref().take(HEAD_MOST).read_until(b'\n', &mut line)?;
        if line.is_empty() {
            return Err(bad("ends too early"));
        }
        let Head { at, what } = serde_json::from_slice(&line)?;
        Ok(Some((
            at,
            match what {
                What::Holds(shapes) => Said::Holds(self.content(shapes)?),
                What::Altered(paths) => Said::Altered(paths),
                What::Not(why) => Said::Not(why),
                What::End if self.from.read(&mut [0])? == 0 => return Ok(None),
                What::End => return Err(bad("goes on after its end")),
            },
        )))
    }

    fn content(&mut self, shapes: Vec<(String, Shape)>) -> io::Result<Content> {
        let past = |_| bad("holds more than a turn may bring out");
        self.left.entry().map_err(past)?;
        let mut found = BTreeMap::new();
        for (path, shape) in shapes {
            self.left.entry().map_err(past)?;
            let entry = match shape {
                Shape::Folder => Entry::Folder,
                Shape::File { exec, len } => {
                    self.left.file(len).map_err(past)?;
                    let mut bytes = Vec::new();
                    if self.from.by_ref().take(len).read_to_end(&mut bytes)? as u64 != len {
                        return Err(bad("ends too early"));
                    }
                    Entry::File { exec, bytes }
                }
                Shape::Special => Entry::Special,
                Shape::Misnamed => Entry::Misnamed,
            };
            // A path is only written once each folder on it was named before it.
            let (parent, name) = path.rsplit_once('/').map_or((None, path.as_str()), |(p, n)| (Some(p), n));
            let placed = parent.is_none_or(|p| found.get(p) == Some(&Entry::Folder));
            if entry != Entry::Misnamed && !(plain(name) && placed) || path.split('/').count() > LEVELS {
                return Err(bad("names a path that no folder has"));
            }
            if found.insert(path, entry).is_some() {
                return Err(bad("names one path twice"));
            }
        }
        Ok(Content(found))
    }
}
