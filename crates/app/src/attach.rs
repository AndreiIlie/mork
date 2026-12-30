// `mork ctl card.attach`: reads the named files and folders as the caller, and sends their bytes ahead of the command.
// Everything is found first, so what can't be attached refuses the command before anything is sent.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use mork_engine::encoding::base64;
use mork_types::attachments::{limit_refusal, path_refusal};
use mork_types::protocol::MAX_PIECE;
use serde_json::{Value, json};

use crate::ctl::{Link, print_answer, usage};
use crate::transfer::ask;

// A file on disk and the path it is attached under; an empty folder's ends in `/` and has no file.
struct Found {
    at: PathBuf,
    path: String,
}

#[derive(Default)]
struct Tree {
    found: Vec<Found>,
    // Every file and folder, those that hold others included.
    entries: usize,
    bytes: u64,
}

/// Sends the files a `card.attach` names. A failure is printed, its exit code returned, and the command must not be sent.
pub fn send(link: &mut Link, cmd: &Value, sent_as: Option<&str>) -> Result<(), i32> {
    let attach = &cmd["card.attach"];
    let paths = attach["paths"].as_array().into_iter().flatten().filter_map(Value::as_str);
    let mut tree = Tree::default();
    for path in paths {
        tree.root(Path::new(path)).map_err(|why| usage(&format!("{why}; nothing was attached")))?;
    }
    for f in &tree.found {
        send_one(link, &attach["card"], f, sent_as)?;
    }
    Ok(())
}

impl Tree {
    fn root(&mut self, path: &Path) -> Result<(), String> {
        let name = path.file_name().ok_or_else(|| format!("`{}` has no name to attach it under", path.display()))?;
        let name = name.to_str().ok_or_else(|| format!("the name of {path:?} isn't text"))?;
        // Without a trailing slash, which would follow a link.
        self.add(path.with_file_name(name), name.to_owned())
    }

    fn add(&mut self, at: PathBuf, path: String) -> Result<(), String> {
        if let Some(why) = path_refusal(&path) {
            return Err(why);
        }
        let failed = |e: io::Error| format!("{} can't be read: {e}", at.display());
        let meta = std::fs::symlink_metadata(&at).map_err(failed)?;
        if meta.is_dir() {
            self.count(0)?;
            return self.folder(&at, path);
        }
        if !meta.is_file() {
            return Err(format!("{} is a link or a special file", at.display()));
        }
        open(&at).map_err(failed)?;
        self.count(meta.len())?;
        self.found.push(Found { at, path });
        Ok(())
    }

    fn folder(&mut self, at: &Path, path: String) -> Result<(), String> {
        let failed = |e: io::Error| format!("{} can't be read: {e}", at.display());
        let mut entries: Vec<_> = std::fs::read_dir(at).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        if entries.is_empty() {
            self.found.push(Found { at: at.to_owned(), path: format!("{path}/") });
        }
        for e in entries {
            let name = e.file_name();
            let name = name.to_str().ok_or_else(|| format!("the name of {:?} isn't text", e.path()))?;
            self.add(e.path(), format!("{path}/{name}"))?;
        }
        Ok(())
    }

    fn count(&mut self, bytes: u64) -> Result<(), String> {
        (self.entries, self.bytes) = (self.entries + 1, self.bytes + bytes);
        limit_refusal(self.entries, self.bytes).map_or(Ok(()), Err)
    }
}

fn open(at: &Path) -> io::Result<File> {
    let file = mork_sys::open_no_follow(at)?;
    if file.metadata()?.is_file() { Ok(file) } else { Err(io::Error::other("it is no plain file")) }
}

fn send_one(link: &mut Link, card: &Value, f: &Found, sent_as: Option<&str>) -> Result<(), i32> {
    let unread = |e: io::Error| usage(&format!("{} can't be read: {e}; nothing was attached", f.at.display()));
    let mut file = if f.path.ends_with('/') { None } else { Some(open(&f.at).map_err(unread)?) };
    loop {
        let mut piece = Vec::new();
        if let Some(file) = &mut file {
            file.take(MAX_PIECE as u64).read_to_end(&mut piece).map_err(unread)?;
        }
        // A short piece is the end; an empty file, or one of whole pieces, ends in an empty one.
        let last = piece.len() < MAX_PIECE;
        let cmd = json!({"card.attach.file": {"card": card, "path": f.path, "data": base64(&piece), "last": last}});
        ask(link, &cmd, sent_as).map_err(|e| {
            let why = format!("nothing was attached: {}", e.message);
            print_answer(Some(json!({"err": {"code": e.code, "message": why}})))
        })?;
        if last {
            return Ok(());
        }
    }
}
