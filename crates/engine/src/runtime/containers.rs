// The containers of cards' seats, and of candidates, on the engine's side: their names, a connection to each one's Mini-Mork, and
// their removal.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

use mork_core::container::Want;
use mork_core::decide::Event;
use mork_core::state::Change;
use mork_types::container::Phase;
use mork_types::mini::{Ask, Keep, Recorded, Said};
use mork_types::relay::Request;
use mork_types::work::ActionFailure;
use mork_types::{CardId, JobId};
use serde_json::{Value, json};

use super::act_run::{Call, failed};
use super::container_findings::Read;
use super::container_keep::Packing;
use super::login_renewal::Renewals;
use super::{Engine, Input};
use crate::jobs::docker_attach::{AttachError, DockerClient, rootless};
use crate::jobs::mini::{Asking, Folder, Line};
use crate::lock::Lock;
use crate::paths::Home;
use crate::relay::{self, Place, Relayed, Way};
use crate::{clock, random};

const FIRST_WAIT: Duration = Duration::from_millis(100);
const LONGEST_WAIT: Duration = Duration::from_secs(5);
// How long a seat's turn waits for a Mini-Mork that can't be reached before it is held.
const UNREACHED: Duration = Duration::from_secs(10);

// A container's connection, kept by a thread of its own that opens it again whenever it ends.
#[derive(Debug)]
struct Link {
    asking: Arc<Lock<Option<Asking>>>,
    ended: Arc<AtomicBool>,
    // A `ready` was sent and not answered: since when, or since when none could be sent.
    asked: bool,
    waiting: Option<std::time::Instant>,
    // Since when every `ready` was lost with its connection: a new connection or another `ready` doesn't end that.
    unanswered: Option<std::time::Instant>,
    // The last end logged: the same one again isn't.
    logged: String,
}

/// The living containers' connections, by name, the logins their turns run on, and the findings of the turns that ended:
/// none of a turn while a worker reads them.
#[derive(Debug, Default)]
pub struct Links {
    open: BTreeMap<String, Link>,
    pub(super) logins: Renewals,
    pub(super) findings: BTreeMap<JobId, Option<Read>>,
}

/// What a container's threads bring back: words of its Mini-Mork, the end of the connection to it, or the findings that a
/// turn wrote.
#[derive(Debug)]
pub enum Heard {
    Said(Said),
    Lost(String),
    Findings { job: JobId, read: Read },
}

impl Link {
    fn open(home: Home, bin: PathBuf, name: String, tx: Sender<Input>, way: Way) -> Self {
        let (asking, ended) = (Arc::new(Lock::new(None)), Arc::new(AtomicBool::new(false)));
        let link = Self {
            asking: Arc::clone(&asking),
            ended: Arc::clone(&ended),
            asked: false,
            waiting: None,
            unanswered: None,
            logged: String::new(),
        };
        std::thread::spawn(move || {
            let mut wait = FIRST_WAIT;
            while !ended.load(Ordering::SeqCst) {
                let told = |heard| tx.send(Input::Container { name: name.clone(), heard }).is_ok();
                let why = match opened(&home, &bin, &name) {
                    Ok((mut line, protocol)) => {
                        wait = FIRST_WAIT;
                        match line.asking() {
                            Ok(to) => {
                                *asking.lock() = Some(to.clone());
                                let hello = Said::Hello { protocol, container: name.clone() };
                                let parked = listen(&mut line, &name, &to, &way, hello, told);
                                *asking.lock() = None;
                                to.close();
                                if parked {
                                    return;
                                }
                                "its Mini-Mork ended".to_owned()
                            }
                            Err(e) => e.to_string(),
                        }
                    }
                    Err(e) => e.to_string(),
                };
                if ended.load(Ordering::SeqCst) || !told(Heard::Lost(why)) {
                    return;
                }
                clock::sleep(random::jittered(wait));
                wait = (wait * 2).min(LONGEST_WAIT);
            }
        });
        link
    }

    fn close(&self) {
        self.ended.store(true, Ordering::SeqCst);
        if let Some(asking) = self.asking.lock().as_ref() {
            asking.close();
        }
    }

    // False while there is no connection to ask on.
    fn ask(&self, ask: Ask) -> bool {
        self.asking.lock().as_ref().is_some_and(|to| to.ask(ask))
    }
}

// Brings the engine what a Mini-Mork says until either ends. Returns true once it parked on purpose.
fn listen(line: &mut Line, name: &str, to: &Asking, way: &Way, hello: Said, told: impl Fn(Heard) -> bool) -> bool {
    let mut said = hello;
    loop {
        let parked = matches!(said, Said::Parked);
        if let Said::Asked { n, request, hash, typed } = said {
            let by = Relayed { from: Place::Container { name: name.to_owned() }, request, hash };
            answer(n, typed, by, to.clone(), way.clone());
        } else if !told(Heard::Said(said)) {
            return parked;
        }
        if parked {
            return true;
        }
        said = match line.said() {
            Ok(Some(next)) => next,
            _ => return false,
        };
    }
}

fn answer(n: u64, typed: Request, by: Relayed, to: Asking, way: Way) {
    std::thread::spawn(move || relay::contained(n, &typed, by, to, &way));
}

fn opened(home: &Home, bin: &Path, name: &str) -> std::io::Result<(Line, u32)> {
    Folder::of(home, name)?.open(home, bin)
}

impl Engine {
    /// Follows the state's containers: a connection for each one in use, and the next step of each a turn waits for.
    pub(super) fn containers_tick(&mut self) {
        if matches!(self.phase, super::Phase::Reloading { .. }) {
            return;
        }
        let wants = mork_core::container::wants(&self.state, self.ctx_now());
        let wanted: BTreeSet<&str> = wants
            .iter()
            .filter_map(|w| match w {
                Want::Ready(n) | Want::Stop(n) => Some(n.as_str()),
                Want::Name(_) => None,
            })
            .collect();
        self.follow_containers(&wanted);
        let ready = |name: &str| wants.iter().any(|w| matches!(w, Want::Ready(n) if n == name));
        for (_, link) in self.links.open.iter_mut().filter(|(name, _)| !ready(name)) {
            link.unanswered = None;
        }
        for want in wants {
            match want {
                Want::Name(agent) => {
                    let made = self.new_container();
                    self.apply(&Event::ContainerNamed { agent, made });
                }
                Want::Ready(name) => self.ask_ready(&name),
                Want::Stop(name) => self.ask_stop(&name),
            }
        }
    }

    fn new_container(&self) -> Result<(String, String), String> {
        let docker = rootless::socket()?.display().to_string();
        let bytes = random::bytes_exact::<8>().map_err(|e| format!("no random name: {e}"))?;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Ok((format!("mork-{hex}"), docker))
    }

    fn follow_containers(&mut self, wanted: &BTreeSet<&str>) {
        let used = |name: &str| {
            self.state.containers.get(name).is_some_and(|c| {
                matches!(c.phase, Phase::Creating | Phase::Live | Phase::Stopping)
                    || (c.phase == Phase::Stopped && wanted.contains(name))
            })
        };
        self.links.open.retain(|name, link| {
            let keep = used(name);
            if !keep {
                link.close();
            }
            keep
        });
        for name in self.state.containers.keys().filter(|n| used(n)) {
            if !self.links.open.contains_key(name) {
                let (tx, rx) = std::sync::mpsc::channel();
                super::startup::forward(rx, self.tx.clone());
                let way = Way { shared: Arc::clone(&self.shared), tx };
                let (home, bin) = (self.opts.home.clone(), self.opts.bin.clone());
                let link = Link::open(home, bin, name.clone(), self.tx.clone(), way);
                self.links.open.insert(name.clone(), link);
            }
        }
    }

    fn ask_ready(&mut self, name: &str) {
        let (Some(c), Some(link)) = (self.state.containers.get(name), self.links.open.get_mut(name)) else { return };
        if link.asked {
            return;
        }
        link.asked = link.ask(Ask::Ready(Recorded::of(c)));
        link.waiting = if link.asked { None } else { link.waiting.or_else(|| Some(clock::instant())) };
    }

    fn ask_stop(&mut self, name: &str) {
        if self.links.open.get(name).is_none_or(|link| link.asked) {
            return;
        }
        match Folder::of(&self.opts.home, name).and_then(|f| crate::container_login::take_back(&f.login())) {
            Ok(()) => self.links.logins.clear_copy(name),
            Err(e) => {
                let words = format!("{name}: its turn's login couldn't be removed: {e}");
                self.log(&words);
                let said = Said::Failed { words, gone: false };
                self.apply(&Event::ContainerSaid { name: name.to_owned(), said });
                return;
            }
        }
        let (Some(c), Some(link)) = (self.state.containers.get(name), self.links.open.get_mut(name)) else { return };
        link.asked = link.ask(Ask::Stop(Recorded::of(c)));
        link.waiting = if link.asked { None } else { link.waiting.or_else(|| Some(clock::instant())) };
    }

    /// A container's connection brought something.
    pub(super) fn container_heard(&mut self, name: String, heard: Heard) {
        let heard = match heard {
            Heard::Findings { job, read } => return self.findings_read(job, read),
            Heard::Said(said) if self.preview_heard(&said) => return,
            Heard::Said(said) => Ok(said),
            Heard::Lost(why) => {
                self.preview_lost(&name);
                Err(why)
            }
        };
        let Some(link) = self.links.open.get_mut(&name) else { return };
        let said = match heard {
            Ok(said) => {
                if !matches!(said, Said::Hello { .. } | Said::Stopped | Said::Away { .. }) {
                    (link.asked, link.unanswered) = (false, None);
                }
                said
            }
            Err(why) => {
                if std::mem::take(&mut link.asked) {
                    link.unanswered.get_or_insert_with(clock::instant);
                }
                let since = link.unanswered.or(link.waiting);
                if since.is_none_or(|since| clock::elapsed(since) < UNREACHED) {
                    if link.logged != why {
                        link.logged.clone_from(&why);
                        self.log(&format!("{name}: {why}"));
                    }
                    return;
                }
                (link.waiting, link.unanswered) = (None, None);
                Said::Failed { words: why, gone: false }
            }
        };
        let greeted = matches!(said, Said::Hello { .. });
        let known = greeted || matches!(said, Said::Created { .. });
        let parked = matches!(said, Said::Parked);
        self.apply(&Event::ContainerSaid { name: name.clone(), said });
        if parked && let Some(link) = self.links.open.remove(&name) {
            link.close();
        }
        if known {
            self.serve_calls(&name);
        }
        if greeted {
            self.follow_again(&name);
        }
    }

    /// Asks the container's Mini-Mork for something; false while it can't be reached.
    pub(super) fn ask_container(&self, name: &str, ask: Ask) -> bool {
        self.links.open.get(name).is_some_and(|link| link.ask(ask))
    }

    // Its scripts speak between turns too, so its Mini-Mork is told at once whose requests to take, which ports of the
    // host the project gives now, and where its card's preview is.
    fn serve_calls(&self, name: &str) {
        let (Some(c), Some(link)) = (self.state.containers.get(name), self.links.open.get(name)) else { return };
        let Some(id) = c.id.clone() else { return };
        let host_ports = self.ctx.config.projects.get(&c.project).map(|p| p.host_ports.clone()).unwrap_or_default();
        let preview = self.state.cards.get(&c.card).and_then(|card| self.preview_peer(card, c));
        link.ask(Ask::Serve { id, host_ports, preview });
    }

    /// The configuration changed: every Mini-Mork reached now is told its project's ports. Another is once it greets.
    pub(super) fn host_ports_changed(&self) {
        for name in self.links.open.keys() {
            self.serve_calls(name);
        }
    }

    /// A container the operator gave up on: its Mini-Mork ends, and Docker and the folder keep theirs. A builder's new one
    /// is where its card's other seats find the preview from now on.
    pub(super) fn containers_changed(&self, changes: &[Change]) {
        for c in changes {
            if let Change::PutContainer(c) = c
                && c.phase == Phase::Creating
                && c.agent == mork_core::container::clones::builder(&c.card)
            {
                let others = self.state.containers.values().filter(|o| o.card == c.card && o.agent != c.agent);
                others.for_each(|o| self.serve_calls(&o.name));
            }
            let Change::RemoveContainer { name } = c else { continue };
            let left = Folder::of(&self.opts.home, name).ok().filter(|f| f.dir().exists());
            if let Some(folder) = left {
                std::thread::spawn(move || folder.leave());
            }
        }
    }
}

/// The ID that this host's Docker has the image under now.
pub(super) fn image_id(image: &str) -> Result<String, String> {
    let words = |e: AttachError| format!("Docker couldn't say which image {image} is: {e}");
    let docker = DockerClient::from_socket(rootless::socket()?).map_err(words)?;
    docker.image_id(image).map_err(words)?.ok_or_else(|| format!("Docker has no image {image} on this host"))
}

/// `RemoveContainer`: what it is to `keep` is saved first. It goes once its Mini-Mork proved it Mork's, then the Mini-Mork
/// and the folder.
pub(super) fn remove(
    c: &Call,
    card: &CardId,
    name: &str,
    recorded: &Recorded,
    keep: Option<&Keep>,
) -> Result<Value, ActionFailure> {
    let words = |e: io::Error| failed(format!("{name}: {e}"));
    let folder = Folder::of(&c.home, name).map_err(words)?;
    if keep.is_none() && recorded.protocol.is_some_and(|p| !mork_types::mini::PROTOCOLS.contains(&p)) {
        return remove_incompatible(&folder, name, recorded);
    }
    let packing = Packing { c, card, folder: &folder, recorded };
    let retired = match retire(&packing, keep) {
        // It outlives a killed Mork, ends once it has removed the container for it, and tells nobody else: ask a new one.
        Err(e) if ended(&e) => retire(&packing, keep),
        said => said,
    };
    let (found, kept) = match retired {
        Err(e) if keep.is_none() && e.kind() == io::ErrorKind::Unsupported => {
            return remove_incompatible(&folder, name, recorded);
        }
        said => said.map_err(words)?,
    };
    std::fs::remove_dir_all(folder.dir()).map_err(words)?;
    Ok(match kept {
        Some(kept) => json!({"found": found, "handoff": kept}),
        None => json!({"found": found}),
    })
}

// Whether Docker still had it, and what was kept of it.
fn retire(packing: &Packing<'_>, keep: Option<&Keep>) -> io::Result<(bool, Option<Value>)> {
    let (mut line, _) = packing.folder.open(&packing.c.home, &packing.c.bin)?;
    let kept = keep.map(|k| packing.save(&mut line, k)).transpose()?.flatten();
    line.ask(&Ask::Retire(packing.recorded.clone()))?;
    loop {
        match line.said()? {
            Some(Said::Retired { found }) => return Ok((found, kept)),
            Some(Said::Failed { words, .. }) => return Err(io::Error::other(words)),
            Some(_) => {}
            None => {
                let why = "its Mini-Mork ended before it removed the container";
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, why));
            }
        }
    }
}

// Whether the Mini-Mork ended while it was asked. One that ends with something unread resets the connection.
fn ended(e: &io::Error) -> bool {
    use io::ErrorKind::{BrokenPipe, ConnectionReset, UnexpectedEof};
    matches!(e.kind(), UnexpectedEof | ConnectionReset | BrokenPipe)
}

fn remove_incompatible(folder: &Folder, name: &str, recorded: &Recorded) -> Result<Value, ActionFailure> {
    let words = |e: std::io::Error| failed(format!("{name}: {e}"));
    folder.leave();
    let found = match crate::jobs::mini::retire_direct(folder, name, recorded) {
        Said::Retired { found } => found,
        Said::Failed { words, .. } => return Err(failed(words)),
        other => return Err(failed(format!("{name}: unexpected result removing container: {other:?}"))),
    };
    match std::fs::remove_dir_all(folder.dir()) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(words(e)),
    }
    Ok(json!({"found": found, "incompatible": true}))
}
