//! Mork's kept copies of cards' attachments: `attachments/<project>/<card>/<version>/`, the project's name hashed, each `files/` with
//! `list.txt` beside it, written whole under `.incoming/` first and never changed after.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use mork_types::attachments::{Attachments, Entry, Item, folders, item, limit_refusal, path_refusal};
use mork_types::{CardId, ProjectId};

use crate::paths::Home;
use crate::snapshots::tree;

const FILES: &str = "files";
const LIST: &str = "list.txt";
const INCOMING: &str = ".incoming";

/// The files one connection sent for its next attach, on disk until then. Dropping it removes them.
#[derive(Debug)]
pub struct Incoming {
    pub project: ProjectId,
    pub card: CardId,
    dir: PathBuf,
    items: BTreeSet<String>,
    open: Option<(String, File)>,
    files: usize,
    folders: BTreeSet<String>,
    bytes: u64,
}

impl Drop for Incoming {
    fn drop(&mut self) {
        let _ = tree::remove(&self.dir);
    }
}

fn folder(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o755).create(path)
}

fn within(entries: usize, bytes: u64) -> Result<(), String> {
    limit_refusal(entries, bytes).map_or(Ok(()), Err)
}

impl Incoming {
    /// An empty one under `name`, in place of what an earlier one left there.
    pub fn new(home: &Home, (project, card): (&ProjectId, &CardId), name: &str) -> io::Result<Self> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(home.attachments())?;
        let dir = home.attachments().join(INCOMING).join(name);
        tree::remove(&dir)?;
        folder(&dir.join(FILES))?;
        let (items, folders) = (BTreeSet::new(), BTreeSet::new());
        let (project, card) = (project.clone(), card.clone());
        Ok(Self { project, card, dir, items, open: None, files: 0, folders, bytes: 0 })
    }

    // Counts a new path, a file's or an empty folder's, with the folders above it, before anything of it is made.
    fn count(&mut self, path: &str) -> Result<(), String> {
        self.files += usize::from(!path.ends_with('/'));
        self.folders.extend(folders(path).map(str::to_owned));
        self.items.insert(item(path).to_owned());
        within(self.files + self.folders.len(), self.bytes)
    }

    /// Takes the next bytes of `path`, one file after another; `last` finishes it. An empty folder's path ends in `/`.
    pub fn take(&mut self, path: &str, bytes: &[u8], last: bool) -> Result<u64, String> {
        if let Some(why) = path_refusal(path) {
            return Err(why);
        }
        let failed = |e: io::Error| format!("{path} can't be kept: {e}");
        let to = self.dir.join(FILES).join(path);
        if path.ends_with('/') {
            self.count(path)?;
            folder(&to).map_err(failed)?;
            return Ok(0);
        }
        if self.open.as_ref().is_some_and(|(open, _)| open != path) {
            return Err(format!("{path} came before the file ahead of it was finished"));
        }
        let mut file = match self.open.take() {
            Some((_, file)) => file,
            None => {
                self.count(path)?;
                folder(to.parent().unwrap_or(&to)).map_err(failed)?;
                File::create_new(&to).map_err(failed)?
            }
        };
        self.bytes += bytes.len() as u64;
        within(self.files + self.folders.len(), self.bytes)?;
        file.write_all(bytes).map_err(failed)?;
        let size = file.metadata().map_err(failed)?.len();
        if last {
            file.set_permissions(Permissions::from_mode(0o444)).and_then(|()| file.sync_all()).map_err(failed)?;
        } else {
            self.open = Some((path.to_owned(), file));
        }
        Ok(size)
    }

    /// Refused unless exactly the items `names` came, each whole.
    pub fn holds(&self, names: &[String]) -> Result<(), String> {
        if let Some((path, _)) = &self.open {
            return Err(format!("{path} didn't come whole"));
        }
        match names.iter().find(|n| !self.items.contains(*n)) {
            Some(name) => Err(format!("the files of {name} didn't come first: `mork ctl card.attach` sends them")),
            None if names.len() != self.items.len() => Err("files came that no attached path names".into()),
            None => Ok(()),
        }
    }
}

/// Where the version's folder is kept.
pub fn at(home: &Home, set: &Attachments) -> PathBuf {
    // Hashed: a project's name may hold a slash, or be the staging folder's.
    let project = &crate::files::sha256_hex(set.project.as_str().as_bytes())[..16];
    home.attachments().join(project).join(set.card.as_str()).join(set.version.to_string())
}

/// The card's next version: `old` without `gone`, with what came in. Whole on disk once this returns, not yet recorded.
pub fn build(
    home: &Home,
    old: Option<&Attachments>,
    (incoming, gone): (&Incoming, &[String]),
    (by, at_ms): (&mork_types::state::Sender, i64),
) -> Result<Attachments, String> {
    let failed = |e: io::Error| format!("the attachments can't be kept: {e}");
    let stays = |name: &str| !incoming.items.contains(name) && !gone.iter().any(|g| g == name);
    let root = incoming.dir.join(FILES);
    let mut kept: Vec<Entry> = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    if let Some(old) = old {
        items.extend(old.items.iter().filter(|i| stays(&i.name)).cloned());
        kept.extend(old.files.iter().filter(|f| stays(f.item())).cloned());
        link(&at(home, old).join(FILES), &root, &kept)?;
    }
    let files = scan(&root).map_err(failed)?;
    let same: Vec<Entry> = files.iter().filter(|f| stays(f.item())).cloned().collect();
    if let Some(path) = differs(&kept, &same) {
        return Err(format!("Mork's own copy of {path} has changed: attach {} again too", item(&path)));
    }
    items.extend(incoming.items.iter().map(|name| Item { name: name.clone(), by: by.clone(), at_ms }));
    items.sort_by(|a, b| a.name.cmp(&b.name));
    let (project, card) = (incoming.project.clone(), incoming.card.clone());
    let version = old.map_or(1, |o| o.version + 1);
    let prs = old.map(|o| o.prs.clone()).unwrap_or_default();
    let set = Attachments { card, project, version, items, files, prs, by: by.clone(), at_ms };
    within(set.entries(), set.bytes())?;
    if !set.files.is_empty() {
        put(home, &incoming.dir, &set).map_err(failed)?;
    }
    Ok(set)
}

fn link(from: &Path, to: &Path, kept: &[Entry]) -> Result<(), String> {
    for f in kept {
        let dest = to.join(&f.path);
        let made = if f.is_folder() {
            folder(&dest)
        } else {
            folder(dest.parent().unwrap_or(to)).and_then(|()| fs::hard_link(from.join(&f.path), &dest))
        };
        made.map_err(|e| format!("Mork's own copy of {} can't be read ({e}): attach {} again too", f.path, f.item()))?;
    }
    Ok(())
}

fn put(home: &Home, staged: &Path, set: &Attachments) -> io::Result<()> {
    listing(staged, set)?;
    File::open(staged.join(FILES))?.sync_all()?;
    File::open(staged)?.sync_all()?;
    let to = at(home, set);
    let card = to.parent().unwrap_or(&to);
    folder(card)?;
    // An earlier try's, cut before its record: no turn was ever given it.
    tree::remove(&to)?;
    fs::rename(staged, &to)?;
    File::open(card)?.sync_all()
}

fn listing(dir: &Path, set: &Attachments) -> io::Result<()> {
    let mut list = File::create_new(dir.join(LIST))?;
    list.write_all(set.listing().as_bytes())?;
    list.set_permissions(Permissions::from_mode(0o444))?;
    list.sync_all()
}

/// Removes a version made but not recorded.
pub fn discard(home: &Home, set: &Attachments) {
    let _ = tree::remove(&at(home, set));
}

// Every file and empty folder beneath `root`, as a set records them; anything else there is an error, its path named.
fn scan(root: &Path) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    let mut dirs = vec![(root.to_owned(), String::new())];
    while let Some((dir, rel)) = dirs.pop() {
        let unread = |e: io::Error| at_path(if rel.is_empty() { FILES } else { &rel }, e);
        let mut empty = true;
        for e in fs::read_dir(&dir).map_err(unread)? {
            let e = e.map_err(unread)?;
            empty = false;
            let name = e.file_name().into_string().map_err(|n| io::Error::other(format!("{n:?} isn't text")))?;
            let path = format!("{rel}{name}");
            let meta = fs::symlink_metadata(e.path()).map_err(|e| at_path(&path, e))?;
            if meta.is_dir() {
                dirs.push((e.path(), format!("{path}/")));
            } else if meta.is_file() {
                let modified_ns = meta.mtime() * 1_000_000_000 + meta.mtime_nsec();
                out.push(Entry { path, size: meta.len(), modified_ns });
            } else {
                return Err(io::Error::other(format!("{path} is no plain file")));
            }
        }
        if empty && !rel.is_empty() {
            out.push(Entry { path: rel, size: 0, modified_ns: 0 });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn at_path(path: &str, e: io::Error) -> io::Error {
    io::Error::other(format!("{path}: {e}"))
}

// The first path the two lists don't have alike.
fn differs(want: &[Entry], have: &[Entry]) -> Option<String> {
    let (w, h): (BTreeMap<_, _>, BTreeMap<_, _>) =
        (want.iter().map(|f| (&f.path, f)).collect(), have.iter().map(|f| (&f.path, f)).collect());
    let lacks = want.iter().find(|f| h.get(&f.path) != Some(f));
    lacks.or_else(|| have.iter().find(|f| !w.contains_key(&f.path))).map(|f| f.path.clone())
}

fn matches(dir: &Path, set: &Attachments) -> Result<(), String> {
    let have = scan(&dir.join(FILES)).map_err(|e| format!("can't be read: {e}"))?;
    if let Some(path) = differs(&set.files, &have) {
        return Err(format!("differs at {path}"));
    }
    match fs::read(dir.join(LIST)) {
        Ok(list) if list == set.listing().as_bytes() => Ok(()),
        Ok(_) => Err(format!("differs at {LIST}")),
        Err(e) => Err(format!("has no readable {LIST}: {e}")),
    }
}

// A bind shows the files as they are, so a wall's seat reads one only if the engine's user can.
fn readable(dir: &Path, set: &Attachments) -> Result<(), String> {
    for f in set.files.iter().filter(|f| !f.is_folder()) {
        mork_sys::open_no_follow(&dir.join(FILES).join(&f.path))
            .map_err(|e| format!("can't be read: {}: {e}", f.path))?;
    }
    Ok(())
}

/// Holds a turn when the kept version isn't as recorded or can't be read, with what to do about it.
pub fn check(home: &Home, set: &Attachments) -> Result<(), String> {
    let dir = at(home, set);
    matches(&dir, set)
        .and_then(|()| readable(&dir, set))
        .map_err(|why| held(&format!("Mork's copy of {}'s attachments, version {}, {why}", set.card, set.version)))
}

// Why a turn can't have its attachments, with how to put it right.
fn held(why: &str) -> String {
    format!(
        "{why}. Put right what this names, or attach that item again (once a full card's outline is approved, after \
         `brief`), then `resume` the seat"
    )
}

/// Makes `root` hold a copy of each set, by its card, and nothing else. `again` copies even what is there and looks the
/// same, for a folder its seat can write.
pub fn copy_to(home: &Home, sets: &[&Attachments], root: &Path, again: bool) -> Result<(), String> {
    copies(home, sets, root, again).map_err(|why| held(&why))
}

fn copies(home: &Home, sets: &[&Attachments], root: &Path, again: bool) -> Result<(), String> {
    let failed = |e: io::Error| format!("the seat's attachments folder can't be made: {e}");
    if again || sets.is_empty() {
        tree::remove(root).map_err(failed)?;
    }
    if sets.is_empty() {
        return Ok(());
    }
    dir(root).map_err(failed)?;
    for old in fs::read_dir(root).map_err(failed)? {
        let old = old.map_err(failed)?;
        if !sets.iter().any(|s| old.file_name() == s.card.as_str()) {
            tree::remove(&old.path()).map_err(failed)?;
        }
    }
    for set in sets {
        let to = root.join(set.card.as_str());
        if matches(&to, set).is_err() {
            copy(&at(home, set), &to, set)?;
        }
    }
    Ok(())
}

// Whatever the engine's umask, a container's user reads it.
fn dir(path: &Path) -> io::Result<()> {
    folder(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o755))
}

fn copy(from: &Path, to: &Path, set: &Attachments) -> Result<(), String> {
    let failed = |path: &str, e: io::Error| format!("{path} of {}'s attachments can't be copied: {e}", set.card);
    tree::remove(to).and_then(|()| dir(to)).and_then(|()| dir(&to.join(FILES))).map_err(|e| failed(FILES, e))?;
    for f in &set.files {
        let mut parent = to.join(FILES);
        let folders = f.path.rsplit_once('/').map_or("", |(folders, _)| folders);
        for name in folders.split('/').filter(|n| !n.is_empty()) {
            parent.push(name);
            dir(&parent).map_err(|e| failed(&f.path, e))?;
        }
        if !f.is_folder() {
            one(&from.join(FILES).join(&f.path), &to.join(FILES).join(&f.path), f).map_err(|e| failed(&f.path, e))?;
        }
    }
    listing(to, set).map_err(|e| failed(LIST, e))
}

fn one(from: &Path, to: &Path, f: &Entry) -> io::Result<()> {
    let (mut src, mut out) = (mork_sys::open_no_follow(from)?, File::create_new(to)?);
    if io::copy(&mut src, &mut out)? != f.size {
        return Err(io::Error::other("its size changed"));
    }
    out.set_permissions(Permissions::from_mode(0o444))?;
    out.set_modified(src.metadata()?.modified()?)
}

/// Removes every version that isn't its card's current one and that `used` doesn't name.
pub fn sweep<'s>(home: &Home, sets: impl Iterator<Item = &'s Attachments>, used: &BTreeSet<PathBuf>) {
    let current: BTreeSet<PathBuf> = sets.map(|s| at(home, s)).collect();
    let within = |dir: &Path| crate::files::child_dirs(dir).unwrap_or_default();
    let projects = within(&home.attachments()).into_iter().filter(|p| p.file_name().is_none_or(|n| n != INCOMING));
    for version in projects.flat_map(|p| within(&p)).flat_map(|card| within(&card)) {
        if !current.contains(&version) && !used.contains(&version) {
            let _ = tree::remove(&version);
        }
    }
}

/// Removes what connections of an earlier process sent and never attached.
pub fn drop_incoming(home: &Home) {
    let _ = tree::remove(&home.attachments().join(INCOMING));
}
