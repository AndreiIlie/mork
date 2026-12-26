// The findings that the seats of a container card's review keep as folders in their clones (fac-1028). What a turn wrote is
// checked and kept on the host before its reply is applied; what a turn is handed goes in before its CLI starts.

use std::fs::{File, Permissions};
use std::io::{self, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mork_core::decide::JobEnd;
use mork_core::reviews::registry::{
    self, BYTES, ENTRIES, EXISTING, FINDING, FINDING_MOST, Folder, Found, LEVELS, NEW, Place,
};
use mork_types::JobId;
use mork_types::reply::Finding;
use mork_types::review::registry::Handed;
use mork_types::state::Job;

use super::containers::Heard;
use super::{Engine, Input};
use crate::jobs::findings::{Content, Entry, Pack, Said, Unread, plain};
use crate::jobs::folder::JobDir;
use crate::jobs::mini;
use crate::secrets::Secrets;
use crate::snapshots::tree;

/// The folders that an ended turn wrote, or what of the host's own kept them from being read or kept.
pub(super) type Read = Result<Vec<Folder>, String>;

// How many faults of one folder are named.
const NAMED: usize = 5;
// The longest path that is shown of a seat's.
const SHOWN: usize = 200;

// The list of a container's turn whose seat writes findings.
fn writes(job: &Job) -> Option<Handed> {
    let list = job.io_files.get(Handed::FILE).filter(|_| job.spec.container.is_some())?;
    serde_json::from_str::<Handed>(list).ok().filter(|h| h.writes)
}

impl Engine {
    /// Whether the ended turn's findings, which its reply needs, are still read and kept by a worker.
    pub(super) fn findings_wait(&mut self, id: &JobId, dir: &JobDir) -> bool {
        let Some(job) = self.state.jobs.get(id).filter(|j| !j.stop_requested && !j.detached) else { return false };
        let Some((handed, within)) = writes(job).zip(job.spec.container.as_ref()) else { return false };
        let name = within.name.clone();
        if !dir.exit_path().exists() || !dir.findings().exists() {
            return false;
        }
        if let Some(read) = self.links.findings.get(id) {
            return read.is_none();
        }
        self.read_lines(id, dir, false);
        self.keep_masks(id);
        let stream = &self.live_of(id).stream;
        if !matches!(&stream.result, Some(Ok(reply)) if registry::brings(reply)) {
            return false;
        }
        let kept = self.opts.home.findings().join(handed.review.as_str());
        let secrets = Arc::clone(&self.live_of(id).stream.masks);
        let reading = Reading { pack: dir.findings(), kept, handed, secrets, job: id.clone() };
        self.links.findings.insert(id.clone(), None);
        let (job, tx) = (id.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let read = reading.folders();
            let _ = tx.send(Input::Container { name, heard: Heard::Findings { job, read } });
        });
        true
    }

    /// A worker is through with such a turn's findings: the turn is settled with them.
    pub(super) fn findings_read(&mut self, job: JobId, read: Read) {
        if self.state.jobs.get(&job).is_some_and(|j| j.settled.is_none()) {
            self.links.findings.insert(job, Some(read));
        } else {
            self.links.findings.remove(&job);
        }
    }

    /// Gives a verdict the folders its seat wrote. Without them all it is none: the turn was lost with them, or it failed,
    /// if `lost` or `error` says so or its container brought none.
    pub(super) fn with_findings(
        &mut self,
        job: &Job,
        lost: Option<String>,
        error: Option<String>,
        end: JobEnd,
    ) -> JobEnd {
        let read = self.links.findings.remove(&job.id).flatten();
        let JobEnd::Finished { reply: Ok(reply), session, folders } = end else { return end };
        if writes(job).is_none() || !registry::brings(&reply) {
            return JobEnd::Finished { reply: Ok(reply), session, folders };
        }
        let without = |why: &str| format!("the findings in its clone weren't brought out: {why}");
        let (reply, folders) = match (read, lost) {
            (Some(Ok(folders)), _) => (Ok(reply), folders),
            (_, Some(lost)) => return JobEnd::Cut { session, lost: Some(without(&lost)) },
            (Some(Err(why)), None) => (Err(format!("the findings in its clone couldn't be kept: {why}")), folders),
            (None, None) => (Err(without(error.as_deref().unwrap_or("its container sent none"))), folders),
        };
        JobEnd::Finished { reply, session, folders }
    }

    /// Puts the findings that the turn is handed where its container sees them, once.
    pub(super) fn hand_findings(&self, id: &JobId) -> io::Result<()> {
        let Some(job) = self.state.jobs.get(id) else { return Ok(()) };
        let (Some(within), Some(list)) = (&job.spec.container, job.io_files.get(Handed::FILE)) else { return Ok(()) };
        let handed: Handed = serde_json::from_str(list)?;
        let to = mini::Folder::of(&self.opts.home, &within.name)?.findings();
        hand(&to, id.as_str(), &handed, &self.opts.home.findings().join(handed.review.as_str()))
    }

    /// The list of what the seat's next turn finds of its card's review in its clone, as a file of the turn's; none for a
    /// seat whose clone holds no findings.
    pub(super) fn findings_list(&self, a: &mork_types::state::Agent) -> Result<Option<String>, String> {
        let handed = registry::handed(&self.state, a);
        handed.map(|h| serde_json::to_string(&h)).transpose().map_err(|e| e.to_string())
    }
}

// What a worker reads: one ended turn's pack, which its container wrote.
struct Reading {
    pack: PathBuf,
    // The review's folders on the host, each named by its content's hash.
    kept: PathBuf,
    handed: Handed,
    secrets: Arc<Secrets>,
    job: JobId,
}

impl Reading {
    fn folders(&self) -> Read {
        let words = |e: io::Error| e.to_string();
        let mut pack = Pack::new(BufReader::new(File::open(&self.pack).map_err(words)?));
        let mut folders: Vec<Folder> = Vec::new();
        while let Some((at, said)) = pack.folder().map_err(words)? {
            let folder = self.folder(&at, said).map_err(words)?;
            if folders.iter().any(|f| f.place == folder.place && !matches!(f.place, Place::Stray(_))) {
                return Err(format!("{} was brought out twice", folder.place));
            }
            folders.push(folder);
        }
        folders.sort_by(|a, b| a.place.cmp(&b.place));
        Ok(folders)
    }

    fn folder(&self, at: &str, said: Said) -> io::Result<Folder> {
        if let Some(kind) = self.secret(at) {
            let found = Found::Faulty(format!("its name holds {kind}: give it another"));
            return Ok(Folder { place: Place::Stray(self.shown(at)), found });
        }
        let place = self.place(at);
        let own = match &place {
            Place::New(_) => true,
            Place::Existing(n) => self.handed.folder(*n).is_some_and(|f| f.own),
            Place::Stray(_) => false,
        };
        let found = match said {
            Said::Not(why) => Found::Faulty(words_of(why)),
            Said::Altered(paths) => Found::Altered(paths.iter().take(NAMED).map(|p| self.shown(p)).collect()),
            Said::Holds(_) if !own => return Err(io::Error::other(format!("{place} isn't the seat's to write"))),
            Said::Holds(content) => match self.checked(&content) {
                Err(why) => Found::Faulty(why),
                Ok(finding) => {
                    let hash = content.hash();
                    keep(&self.kept, &hash, &content, self.job.as_str())?;
                    Found::Kept { hash, finding }
                }
            },
        };
        Ok(Folder { place, found })
    }

    fn place(&self, at: &str) -> Place {
        match at.split_once('/') {
            Some((NEW, name)) if plain(name) => Place::New(name.to_owned()),
            Some((EXISTING, n)) if let Some(f) = self.handed.folders.iter().find(|f| f.n.to_string() == n) => {
                Place::Existing(f.n)
            }
            _ => Place::Stray(self.shown(at)),
        }
    }

    // A seat's own words, as they may be shown.
    fn shown(&self, path: &str) -> String {
        self.secrets.mask(path).chars().filter(|c| !c.is_control()).take(SHOWN).collect()
    }

    // The kind of a secret that Mork knows, in what the seat wrote.
    fn secret(&self, text: &str) -> Option<&str> {
        self.secrets.hit(text).or_else(|| (self.secrets.mask(text) != text).then_some("a login token"))
    }

    // What the folder says, or everything that keeps it from being a finding.
    fn checked(&self, content: &Content) -> Result<Finding, String> {
        let mut wrong = Vec::new();
        let finding = said(content).map_err(|why| wrong.push(why));
        for (path, e) in &content.0 {
            if let Some(kind) = self.secret(path) {
                wrong.push(format!("the name of a file or folder in it, `{}`, holds {kind}", self.shown(path)));
                continue;
            }
            match e {
                Entry::Folder => {}
                Entry::Special => wrong.push(format!("`{path}` is a link or a special file: use a plain file instead")),
                Entry::Misnamed => wrong.push(format!("the name of `{path}` isn't plain text")),
                Entry::File { bytes, .. } => {
                    if let Some(kind) = self.secret(&String::from_utf8_lossy(bytes)) {
                        wrong.push(format!("`{path}` holds {kind}: take it out"));
                    }
                }
            }
        }
        let more = wrong.len().saturating_sub(NAMED);
        wrong.truncate(NAMED);
        if more > 0 {
            wrong.push(format!("and {more} more"));
        }
        finding.ok().filter(|_| wrong.is_empty()).ok_or_else(|| wrong.join("; "))
    }
}

fn said(content: &Content) -> Result<Finding, String> {
    let Some(Entry::File { bytes, .. }) = content.0.get(FINDING) else { return Err(format!("it has no `{FINDING}`")) };
    if bytes.len() > FINDING_MOST {
        return Err(format!("its `{FINDING}` is larger than {} KiB: put long output beside it", FINDING_MOST >> 10));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| format!("its `{FINDING}` isn't UTF-8 text"))?;
    registry::finding(text).map_err(|why| format!("in its `{FINDING}`, {why}"))
}

fn words_of(why: Unread) -> String {
    let all = format!("{ENTRIES} files and folders or {} MiB", BYTES >> 20);
    match why {
        Unread::Stray => format!("Mork put nothing of that name there: a finding is a folder under `{NEW}/`"),
        Unread::Misnamed => "its name isn't plain text: give it another".into(),
        Unread::NotAFolder => format!("it isn't a folder: a finding is one, with its `{FINDING}`"),
        Unread::Levels => format!("it is more than {LEVELS} levels deep"),
        Unread::Entries => format!("it holds more than {ENTRIES} files and folders"),
        Unread::Bytes => format!("it holds more than {} MiB", BYTES >> 20),
        Unread::Together => format!("with it, what this turn brings out is more than {all}"),
        Unread::Changed => "something in it couldn't be read, or changed meanwhile".into(),
    }
}

// Keeps the content under its hash, on the disk and whole before it has that name.
fn keep(kept: &Path, hash: &str, content: &Content, job: &str) -> io::Result<()> {
    let to = kept.join(hash);
    if to.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(kept)?;
    let name = format!(".{job}");
    let part = kept.join(&name);
    tree::remove(&part)?;
    content.write(kept, Path::new(&name))?;
    for path in content.0.keys().map(|p| part.join(p)).chain([part.clone()]) {
        File::open(path)?.sync_all()?;
    }
    match std::fs::rename(&part, &to) {
        // Another seat's turn brought the same out meanwhile.
        Err(_) if to.exists() => tree::remove(&part),
        done => done.and_then(|()| File::open(kept)?.sync_all()),
    }
}

// Hands the listed findings in under `to/<job>`, whole at once, in place of what an earlier turn was handed.
fn hand(to: &Path, job: &str, handed: &Handed, kept: &Path) -> io::Result<()> {
    let dest = to.join(job);
    if dest.exists() {
        return Ok(());
    }
    tree::remove(to)?;
    let part = to.join(format!(".{job}"));
    for dir in [to, part.as_path()] {
        std::fs::create_dir(dir)?;
        std::fs::set_permissions(dir, Permissions::from_mode(0o755))?;
    }
    for f in &handed.folders {
        let there = part.join(&f.hash);
        if !there.exists() {
            linked(&kept.join(&f.hash), &there).map_err(|e| {
                let from = kept.join(&f.hash);
                io::Error::new(e.kind(), format!("finding {} from {}: {e}", f.n, from.display()))
            })?;
        }
    }
    let list = part.join(mini::findings::LIST);
    std::fs::write(&list, serde_json::to_vec(handed)?)?;
    std::fs::set_permissions(&list, Permissions::from_mode(0o644))?;
    std::fs::rename(part, dest)
}

// The kept files themselves, which the container sees read-only.
fn linked(from: &Path, to: &Path) -> io::Result<()> {
    let entries = std::fs::read_dir(from)?;
    std::fs::create_dir(to)?;
    std::fs::set_permissions(to, Permissions::from_mode(0o755))?;
    for e in entries {
        let e = e?;
        let (path, there) = (e.path(), to.join(e.file_name()));
        if e.file_type()?.is_dir() {
            linked(&path, &there)?;
        } else {
            std::fs::hard_link(&path, &there).or_else(|_| std::fs::copy(&path, &there).map(drop))?;
        }
    }
    Ok(())
}
