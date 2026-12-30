// The host's note that a copy of Vibe's login may be in the container. It is written before a turn could make one, and only
// a confirmed removal takes it away: while it stands no turn starts there. The container's folder goes with the container.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::path::Path;
use std::time::Duration;

use mork_types::config::Cli;

use super::clean::Cleaned;
use super::keep::Keeper;
use crate::container_login::{self, Handed};
use crate::jobs::docker_attach::DockerClient;
use crate::jobs::docker_attach::frame::{FrameReader, PrefixedReader, StreamKind};
use crate::jobs::docker_attach::owned::BINARY;
use crate::jobs::folder::JobDir;

const ANSWERS: Duration = Duration::from_secs(20);
// The longest answer that is read.
const MOST: u64 = 16 << 10;

impl Keeper {
    /// Notes that the turn whose folder on the host is `job` may make a copy.
    pub fn note(&self, job: &str) -> io::Result<()> {
        let path = self.folder.vibe_copy();
        let mut file = File::create(&path)?;
        file.write_all(job.as_bytes())?;
        file.sync_all()?;
        File::open(path.parent().unwrap_or(&path))?.sync_all()
    }

    /// The folder of the turn that the note names, while it stands.
    pub fn noted(&self) -> io::Result<Option<String>> {
        match std::fs::read_to_string(self.folder.vibe_copy()) {
            Ok(job) => Ok(Some(job)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn is_noted(&self, job: &str) -> bool {
        self.noted().is_ok_and(|n| n.as_deref() == Some(job))
    }

    /// The copy's removal was confirmed.
    pub fn unnote(&self) -> io::Result<()> {
        std::fs::remove_file(self.folder.vibe_copy()).or_else(|e| match e.kind() {
            ErrorKind::NotFound => Ok(()),
            _ => Err(e),
        })
    }

    /// Has the running container remove a copy that the note stands for, and says why it may still be there. The copy of a
    /// living turn is no trouble unless the container is wanted for `another`, or to be stopped.
    pub fn uncleaned(&self, docker: &DockerClient, id: &str, another: bool) -> Option<String> {
        let why = match self.noted() {
            Ok(None) => return None,
            Err(e) => e.to_string(),
            // It is followed, and its end tells.
            Ok(Some(job)) if !another && JobDir::new(&job).lock_held() => return None,
            Ok(Some(job)) if let Err(e) = self.revoked(&job) => e.to_string(),
            Ok(Some(_)) => match cleaned(docker, id) {
                Ok(Cleaned::Held) if !another => return None,
                Ok(Cleaned::Held) => "the turn that has it still runs".into(),
                Ok(Cleaned::Failed(why)) | Err(why) => why,
                Ok(Cleaned::Removed) => match self.unnote() {
                    Ok(()) => return None,
                    Err(e) => e.to_string(),
                },
            },
        };
        Some(self.unsure(&why))
    }

    // A holder of the turn's that starts only now finds no login.
    fn revoked(&self, job: &str) -> io::Result<()> {
        let its = |h: &Handed| Path::new(job).file_name().is_some_and(|n| *n == *h.mork.job);
        let handed = Handed::read(&self.login(), Cli::Vibe).filter(its);
        handed.map_or(Ok(()), |_| container_login::take_back(&self.login()))
    }

    /// What the operator is told while the note stands.
    pub fn unsure(&self, why: &str) -> String {
        format!(
            "Mork's copy of Vibe's login may still be in it, since its removal couldn't be confirmed ({why}), so no turn \
             starts there. If that can't be put right, `docker rm -f {}` removes the copy with the container, and any work \
             that is only in there",
            self.name
        )
    }
}

fn cleaned(docker: &DockerClient, id: &str) -> Result<Cleaned, String> {
    let argv = [BINARY, "container-clean"].map(str::to_owned);
    let words = |e: &dyn std::fmt::Display| format!("Docker answered: {e}");
    let up = docker
        .create_exec(id, &argv, &BTreeMap::new(), None, false)
        .and_then(|exec| docker.attach_exec(&exec))
        .map_err(|e| words(&e))?;
    up.stream.set_read_timeout(Some(ANSWERS)).map_err(|e| words(&e))?;
    let mut frames = FrameReader::new(PrefixedReader::new(up.trailing, up.stream.take(MOST)));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    while let Some(f) = frames.next_frame().map_err(|e| words(&e))? {
        if f.stream == StreamKind::Stdout { out.extend(f.payload) } else { err.extend(f.payload) }
    }
    serde_json::from_slice(&out).map_err(|_| {
        let said: String = String::from_utf8_lossy(&err).chars().filter(|c| !c.is_control()).take(200).collect();
        format!("the check in the container gave no answer: {said}")
    })
}
