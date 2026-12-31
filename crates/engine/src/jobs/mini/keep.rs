// The container itself: made once, checked and started for each use, watched while it runs, and removed. Every step can
// be repeated after a crash of either side.

use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mork_types::mini::{Recorded, Said};

use super::{Folder, serve, write_line};
use crate::clock;
use crate::jobs::docker_attach::frame::StreamKind;
use crate::jobs::docker_attach::owned::{LABEL, Spec};
use crate::jobs::docker_attach::{AttachError, ContainerInspect, DockerClient, rootless};
use crate::lock::Lock;

// How long Docker may take to answer again, as when it restarts.
const PATIENCE: Duration = Duration::from_secs(30);
const PAUSE: Duration = Duration::from_millis(500);
// How long the container's own process may take to run.
const RUNS_WITHIN: Duration = Duration::from_secs(10);

pub(super) struct Keeper {
    pub name: String,
    pub(super) folder: Folder,
    // One step at a time, whichever connection asked.
    step: Lock<Watch>,
    // The engine's latest connection, where a turn's news goes: a turn outlives the one that asked for it.
    engine: Lock<Option<Arc<Lock<UnixStream>>>>,
}

// What is known of the container's end.
#[derive(Default)]
struct Watch {
    // It was found ready, and its stop since is still to be told.
    untold: bool,
    // A thread waits for its end: one for all who ask, since Docker answers that wait only at the end.
    waits: bool,
}

/// How a container was found by a turn that runs in it.
pub(super) enum Standing {
    Runs(DockerClient),
    Stopped(DockerClient),
    Gone(String),
    /// Docker doesn't say.
    Unknown(String),
}

// Why a container can't be used, and whether Docker has it no more.
struct Unusable {
    words: String,
    gone: bool,
}

impl From<String> for Unusable {
    fn from(words: String) -> Self {
        Self { words, gone: false }
    }
}

impl From<AttachError> for Unusable {
    fn from(e: AttachError) -> Self {
        Self::from(format!("Docker answered: {e}"))
    }
}

fn connect(docker: &str, patience: Duration) -> Result<DockerClient, String> {
    let start = clock::instant();
    loop {
        match DockerClient::from_socket(PathBuf::from(docker)) {
            Ok(d) => return Ok(d),
            Err(_) if clock::elapsed(start) < patience => clock::sleep(PAUSE),
            Err(e) => return Err(format!("Docker doesn't answer at {docker}: {e}")),
        }
    }
}

impl Keeper {
    pub fn new(folder: Folder, name: String) -> Self {
        Self { name, folder, step: Lock::default(), engine: Lock::new(None) }
    }

    /// Where the container's running turn has its login, on the host.
    pub fn login(&self) -> PathBuf {
        self.folder.login()
    }

    pub fn greeted(&self, out: &Arc<Lock<UnixStream>>) {
        *self.engine.lock() = Some(Arc::clone(out));
    }

    /// Tells the engine, when it is there.
    pub fn say(&self, said: &Said) {
        let engine = self.engine.lock().clone();
        if let Some(out) = engine {
            let _ = write_line(&mut out.lock(), said);
        }
    }

    pub fn standing(&self, c: &Recorded) -> Standing {
        let docker = match connect(&c.docker, Duration::ZERO) {
            Ok(d) => d,
            Err(e) => return Standing::Unknown(e),
        };
        let Some(id) = &c.id else { return Standing::Gone("the container was never made".into()) };
        match docker.find(id) {
            Err(e) => Standing::Unknown(Unusable::from(e).words),
            Ok(None) => Standing::Gone(format!("Docker no longer has the container {}", self.name)),
            Ok(Some(found)) => match self.own(&found) {
                Err(e) => Standing::Gone(e.words),
                Ok(()) if found.state.running => Standing::Runs(docker),
                Ok(()) => Standing::Stopped(docker),
            },
        }
    }

    /// Checks the container, started first unless it runs, and watches it from then on. `tell` has the answer before the
    /// engine can hear that it stopped again.
    pub fn ready(self: &Arc<Self>, c: &Recorded, tell: impl FnOnce(&Said)) -> Said {
        let mut step = self.step.lock();
        let said = self.readied(c, &mut step).unwrap_or_else(|e| Said::Failed { words: e.words, gone: e.gone });
        tell(&said);
        if let (Said::Ready { .. }, Some(id)) = (&said, &c.id) {
            self.watch(&mut step, &c.docker, id);
        }
        said
    }

    fn readied(&self, c: &Recorded, watch: &mut Watch) -> Result<Said, Unusable> {
        let docker = connect(&c.docker, PATIENCE)?;
        rootless::check(&docker)??;
        let Some(id) = &c.id else { return self.made(&docker, c) };
        let gone = || Unusable { words: format!("Docker no longer has the container {}", self.name), gone: true };
        let found = docker.find(id)?.ok_or_else(gone)?;
        self.own(&found)?;
        let ran = found.state.running;
        if !ran {
            // Once it runs again, the thread that waits for its end can't see that it stopped.
            self.say_stopped(watch);
        }
        let started = !ran && docker.start_container(id)?;
        // Once work may be in it, only the start just made is waited for.
        let checked = self.checked(&docker, id, !ran || !c.live);
        // One that ran already may hold a turn or scripts, which end only for a limit known to be broken.
        if matches!(checked, Ok(Err(_))) || (started && checked.is_err()) {
            docker.stop_container(id)?;
        }
        let since = checked??;
        let left = self.uncleaned(&docker, id, false);
        Ok(Said::Ready { started, since, left })
    }

    // Found under its name, a container was made by a try whose answer was lost.
    fn made(&self, docker: &DockerClient, c: &Recorded) -> Result<Said, Unusable> {
        let mut adopted = true;
        let mut found = docker.find(&self.name)?;
        if found.is_none() {
            let missing =
                || format!("Docker has no image `{}`: build or load it there, since Mork never pulls one", c.image);
            let image_id = docker.image_id(&c.image)?.ok_or_else(missing)?;
            std::fs::File::create(self.folder.asked())
                .and_then(|f| f.sync_all())
                .map_err(|e| format!("{}: {e}", self.folder.asked().display()))?;
            let (sockets, binary) = (self.folder.agent(), self.folder.binary());
            let (sockets, binary) = (sockets.display().to_string(), binary.display().to_string());
            docker.ensure_network(&self.name, LABEL)?;
            let spec = Spec {
                name: &self.name,
                agent: &c.agent,
                image_id: &image_id,
                sockets: &sockets,
                binary: &binary,
                host_ports: &c.host_ports,
            };
            match docker.create_owned(spec) {
                // An earlier try's container came to be meanwhile.
                Err(AttachError::Http { status: 409, .. }) => {}
                other => {
                    other?;
                    adopted = false;
                }
            }
            found = docker.find(&self.name)?;
        }
        let found = found.ok_or_else(|| format!("Docker made {} and doesn't have it", self.name))?;
        self.own(&found)?;
        Ok(Said::Created { id: found.id, image_id: found.image_id, adopted })
    }

    fn own(&self, found: &ContainerInspect) -> Result<(), Unusable> {
        if found.is_owned(&self.name, &self.folder.agent().display().to_string()) {
            return Ok(());
        }
        Err(Unusable { words: format!("Docker's container {} isn't the one Mork made", self.name), gone: true })
    }

    // Since when it runs. The inner error is a limit that it was found to break.
    fn checked(&self, docker: &DockerClient, id: &str, wait: bool) -> Result<Result<String, String>, Unusable> {
        let start = clock::instant();
        loop {
            let found = docker.find(id)?.ok_or_else(|| "it vanished while it started".to_owned())?;
            let said = if wait { docker.container_logs(id, Some(&found.state.started_at))? } else { Vec::new() };
            let text = |kind| -> String {
                let of = said.iter().filter(|f| f.stream == kind);
                of.map(|f| String::from_utf8_lossy(&f.payload)).collect()
            };
            if !found.state.running {
                let err: String = text(StreamKind::Stderr).chars().take(400).collect();
                return Err(Unusable::from(format!(
                    "Mork's build didn't run in the image (exit {}): {}",
                    found.state.exit_code,
                    [found.state.error.trim(), err.trim()].join(" ").trim()
                )));
            }
            if !wait || text(StreamKind::Stdout).lines().any(|l| l == serve::RUNS) {
                let pid =
                    i32::try_from(found.state.pid).map_err(|_| format!("invalid container pid {}", found.state.pid))?;
                return Ok(rootless::limited(pid, id)?.map(|()| found.state.started_at));
            }
            if clock::elapsed(start) > RUNS_WITHIN {
                return Err(Unusable::from("Mork's build said nothing in the image within 10 s".to_owned()));
            }
            clock::sleep(Duration::from_millis(50));
        }
    }

    // Tells the engine once when the container stops.
    fn watch(self: &Arc<Self>, watch: &mut Watch, docker: &str, id: &str) {
        watch.untold = true;
        if std::mem::replace(&mut watch.waits, true) {
            return;
        }
        let (keeper, docker, id) = (Arc::clone(self), docker.to_owned(), id.to_owned());
        std::thread::spawn(move || {
            while !keeper.ended(&docker, &id) {
                clock::sleep(PAUSE);
            }
        });
    }

    // Waits for the container's end, and tells it. False when it runs, as again after a stop, or Docker doesn't say.
    fn ended(&self, docker: &str, id: &str) -> bool {
        let Ok(docker) = connect(docker, PATIENCE) else { return false };
        let _ = docker.wait_container(id);
        let mut watch = self.step.lock();
        let ended = docker.find(id).is_ok_and(|found| found.is_none_or(|f| !f.state.running));
        if ended {
            self.say_stopped(&mut watch);
            watch.waits = false;
        }
        ended
    }

    fn say_stopped(&self, watch: &mut Watch) {
        if std::mem::take(&mut watch.untold) {
            self.say(&Said::Stopped);
        }
    }

    pub fn stop(&self, c: &Recorded) -> Said {
        let mut step = self.step.lock();
        step.untold = false;
        match self.stopped(c) {
            Ok(()) => Said::Parked,
            Err(e) => Said::Failed { words: e.words, gone: e.gone },
        }
    }

    fn stopped(&self, c: &Recorded) -> Result<(), Unusable> {
        let docker = connect(&c.docker, PATIENCE)?;
        let Some(id) = &c.id else {
            return Err(Unusable { words: "the container was never made".into(), gone: true });
        };
        let gone = || Unusable { words: format!("Docker no longer has the container {}", self.name), gone: true };
        let found = docker.find(id)?.ok_or_else(gone)?;
        self.own(&found)?;
        // A copy that may be left goes first, or the container goes instead of being kept.
        let noted = self.noted().map_err(|e| e.to_string())?.is_some();
        if noted && !found.state.running {
            docker.start_container(id)?;
            self.checked(&docker, id, true)??;
        }
        let left = if noted { self.uncleaned(&docker, id, true) } else { None };
        if noted || found.state.running {
            docker.stop_container(id)?;
        }
        left.map_or(Ok(()), |words| Err(words.into()))
    }

    pub fn retire(&self, c: &Recorded) -> Said {
        let mut step = self.step.lock();
        step.untold = false;
        match self.retired(c) {
            Ok(found) => Said::Retired { found },
            Err(e) => Said::Failed { words: e.words, gone: false },
        }
    }

    fn retired(&self, c: &Recorded) -> Result<bool, Unusable> {
        if c.id.is_none() && !self.folder.asked().exists() {
            return Ok(false);
        }
        let docker = connect(&c.docker, PATIENCE)?;
        let by = c.id.as_deref().unwrap_or(&self.name);
        // Someone else's container of that name is left alone.
        let found = docker.find(by)?.filter(|f| self.own(f).is_ok());
        if let Some(found) = &found {
            docker.remove_container(&found.id)?;
            if docker.find(&found.id)?.is_some() {
                return Err(Unusable::from(format!("Docker still has the container {}", self.name)));
            }
        }
        docker.remove_network(&self.name, LABEL)?;
        Ok(found.is_some())
    }
}
