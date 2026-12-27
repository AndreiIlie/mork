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

use super::container_files::{hand_whole, link_or_copy};
use super::containers::Heard;
use super::{Engine, Input};
use crate::jobs::findings::{Content, Entry, Pack, Said, Unread, plain};
use crate::jobs::folder::JobDir;
use crate::jobs::mini;
use crate::secrets::Secrets;
use crate::snapshots::tree;

/// The folders that an ended turn wrote, or what of the host's own kept them from being read or kept.
pub(super) type Read = Result<Vec<Folder>, String>;

// How many paths tell how a seat changed another's folder.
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
pub(super) fn keep(kept: &Path, hash: &str, content: &Content, job: &str) -> io::Result<()> {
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
    hand_whole(to, job, |part| {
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
        std::fs::set_permissions(&list, Permissions::from_mode(0o644))
    })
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
            link_or_copy(&path, &there)?;
        }
    }
    Ok(())
}

/// Builds finding folders on the host for open findings raised during an earlier host review so seats in containers
/// see and revise them under their original numbers, with any saved host proofs beside `finding.md`.
pub(super) fn import_host_findings(
    home: &crate::paths::Home,
    card: &mork_types::card::Card,
    job: &str,
) -> Result<Vec<(u32, String)>, String> {
    let missing = registry::host_to_import(card);
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    let kept = home.findings().join(card.id.as_str());
    let mut cached: std::collections::BTreeMap<u32, super::review_proofs::HostRound> = Default::default();
    let empty = super::review_proofs::HostRound { proofs: Vec::new(), skipped: Vec::new(), problem: None };
    let mut out = Vec::new();
    for item in missing {
        let mut chosen = None;
        for &(round, pos, count) in &item.rounds {
            let entry =
                cached.entry(round).or_insert_with(|| super::review_proofs::gather_host_round(home, &card.id, round));
            if entry.has_any() {
                chosen = Some((round, pos, count));
                break;
            }
        }
        let (pos, count, host_round) = match chosen {
            Some((round, pos, count)) => (pos, count, cached.get(&round).unwrap_or(&empty)),
            None => (1, 0, &empty),
        };
        let content = host_finding_content(item.raised, pos, count, host_round);
        let hash = content.hash();
        keep(&kept, &hash, &content, &format!("{job}-{}", item.raised.n))
            .map_err(|e| format!("finding {} couldn't be kept: {e}", item.raised.n))?;
        out.push((item.raised.n, hash));
    }
    Ok(out)
}

fn host_finding_content(
    x: &mork_types::review::Raised,
    pos: usize,
    count: usize,
    round: &super::review_proofs::HostRound,
) -> Content {
    let mut content = Content::default();
    let (md, _) = registry::host_finding(x);
    let mut total_bytes = md.len() as u64;
    content.0.insert(FINDING.to_owned(), Entry::File { exec: false, bytes: md.into_bytes() });
    let kept: Vec<&super::review_proofs::Proof> =
        round.proofs.iter().filter(|p| !belongs_to_other(&p.rel, pos, count)).collect();
    let single_sh = entry_script(&kept, pos, count);
    let mut omitted: Vec<String> = round
        .skipped
        .iter()
        .filter(|p| !belongs_to_other(p, pos, count))
        .map(|p| format!("{}: not a plain file or folder", p.display()))
        .collect();
    if let Some(why) = &round.problem {
        omitted.push(why.clone());
    }
    for (idx, p) in kept.into_iter().enumerate() {
        let rel = if Some(idx) == single_sh { Some("index.sh".to_owned()) } else { plain_rel(&p.rel) };
        match rel {
            Some(rel) => add_proof_file(&mut content, &mut total_bytes, &rel, p, &mut omitted),
            None => omitted.push(format!("{}: path isn't allowed in a finding folder", p.rel.display())),
        }
    }
    if !omitted.is_empty() {
        add_omitted_note(&mut content, &mut total_bytes, &omitted);
    }
    content
}

fn belongs_to_other(rel: &Path, pos: usize, count: usize) -> bool {
    let Some(first) = rel.components().next().and_then(|c| c.as_os_str().to_str()) else { return false };
    let Some((digits, _)) = first.split_once('-') else { return false };
    if digits.starts_with('0') {
        return false;
    }
    let Ok(n) = digits.parse::<usize>() else { return false };
    n >= 1 && n != pos && (count == 0 || n <= count)
}

fn entry_script(kept: &[&super::review_proofs::Proof], pos: usize, count: usize) -> Option<usize> {
    if kept.iter().any(|p| p.rel == Path::new("index.sh")) {
        return None;
    }
    let is_top_sh = |p: &super::review_proofs::Proof| {
        p.rel.components().count() == 1 && p.rel.extension().and_then(|e| e.to_str()) == Some("sh")
    };
    let prefix = format!("{pos}-");
    let prefixed: Vec<usize> = kept
        .iter()
        .enumerate()
        .filter(|(_, p)| is_top_sh(p) && p.rel.to_str().is_some_and(|s| s.starts_with(&prefix)))
        .map(|(i, _)| i)
        .collect();
    if prefixed.len() == 1 {
        return Some(prefixed[0]);
    }
    if !prefixed.is_empty() || count > 1 {
        return None;
    }
    let all_sh: Vec<usize> = kept.iter().enumerate().filter(|(_, p)| is_top_sh(p)).map(|(i, _)| i).collect();
    (all_sh.len() == 1).then(|| all_sh[0])
}

fn plain_rel(rel: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for c in rel.components() {
        let std::path::Component::Normal(os) = c else { return None };
        let s = os.to_str().filter(|s| plain(s))?;
        parts.push(s);
    }
    (!parts.is_empty() && parts.len() <= LEVELS).then(|| parts.join("/"))
}

fn add_proof_file(
    content: &mut Content,
    total_bytes: &mut u64,
    rel: &str,
    p: &super::review_proofs::Proof,
    omitted: &mut Vec<String>,
) {
    if rel == FINDING {
        omitted.push(format!("{}: reserved name `{FINDING}`", p.rel.display()));
        return;
    }
    if content.0.contains_key(rel) {
        omitted.push(format!("{}: collides with `{rel}`", p.rel.display()));
        return;
    }
    let mut parents = Vec::new();
    let mut prefix = String::new();
    let parts: Vec<&str> = rel.split('/').collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        if !content.0.contains_key(&prefix) {
            parents.push(prefix.clone());
        }
    }
    let add_bytes = p.bytes.len() as u64;
    // Reserve one entry for the finding folder itself and one for an omitted-files note if needed.
    if content.0.len() + parents.len() + 3 > ENTRIES || *total_bytes + add_bytes > BYTES {
        omitted.push(format!("{}: exceeds container finding limits", p.rel.display()));
        return;
    }
    for dir in parents {
        content.0.insert(dir, Entry::Folder);
    }
    *total_bytes += add_bytes;
    content.0.insert(rel.to_owned(), Entry::File { exec: p.exec, bytes: p.bytes.clone() });
}

fn add_omitted_note(content: &mut Content, total_bytes: &mut u64, omitted: &[String]) {
    let name =
        if content.0.contains_key("omitted-proofs.txt") { "proof-import-omitted.txt" } else { "omitted-proofs.txt" };
    if content.0.contains_key(name) || content.0.len() + 2 > ENTRIES {
        return;
    }
    let mut text = String::from("Some saved proof files could not be imported into this finding folder:\n");
    for line in omitted {
        text.push_str("- ");
        text.push_str(line);
        text.push('\n');
    }
    let room = usize::try_from(BYTES.saturating_sub(*total_bytes)).unwrap_or(usize::MAX);
    if room == 0 {
        return;
    }
    let mut end = text.len().min(room);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let bytes = text.as_bytes()[..end].to_vec();
    *total_bytes += bytes.len() as u64;
    content.0.insert(name.to_owned(), Entry::File { exec: false, bytes });
}
