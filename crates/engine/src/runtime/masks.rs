// What masks a turn's commands, and its words when it fails: today's secrets, and each login token that was known while
// it ran. A digest of each such token stays beside the turn's output, as the token itself must not once it is replaced.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use mork_types::JobId;
use mork_types::config::Cli;
use mork_types::job::JobKind;
use mork_types::state::Job;

use super::Engine;
use crate::jobs::folder::JobDir;
use crate::jobs::mini::Folder;
use crate::login_files::{self, Stamp};
use crate::secrets::{Digest, Secrets};

fn kept(dir: &JobDir) -> Vec<Digest> {
    let text = std::fs::read_to_string(dir.masks()).unwrap_or_default();
    text.lines().filter_map(Digest::parse).collect()
}

fn keep(dir: &JobDir, digests: &[Digest]) -> std::io::Result<()> {
    let had: BTreeSet<String> = kept(dir).iter().map(Digest::line).collect();
    // Two files can hold one token, and the seat's turn before knew most of these too.
    let new: BTreeSet<String> = digests.iter().map(Digest::line).filter(|l| !had.contains(l)).collect();
    let new: String = new.into_iter().map(|l| l + "\n").collect();
    if new.is_empty() {
        return Ok(());
    }
    // A line that a crash cut short must not run into the next.
    let torn = std::fs::read(dir.masks()).is_ok_and(|b| b.last().is_some_and(|c| *c != b'\n'));
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(dir.masks())?;
    file.write_all(format!("{}{new}", if torn { "\n" } else { "" }).as_bytes())
}

impl Engine {
    /// What masks the output that the turn has so far.
    pub(super) fn turn_masks(&self, id: &JobId) -> Arc<Secrets> {
        let (known, digests) = (self.known_secrets(), kept(&self.job_dir(id)));
        if digests.is_empty() { known } else { Arc::new(Secrets::clone(&known).with_digests(&digests)) }
    }

    /// Has the turn's masks cover the login that its CLI reads now, beside those it had.
    pub(super) fn keep_masks(&mut self, id: &JobId) {
        // Before the secrets are read, so a change meanwhile is seen the next time.
        let Some(login) = self.login_read(id).filter(|l| self.live_of(id).login != Some(*l)) else { return };
        // Only these two sign in from the turn's own home. Another turn's HOME can be the operator's, as in a Sandbox.
        let copied = matches!(super::watch::cli_of(&self.state, id), Some(Cli::Agy | Cli::Vibe));
        let own = self.own_home(id).filter(|_| copied).map(Path::to_path_buf);
        let mut digests = Secrets::login_digests(&self.opts.home, own.as_deref());
        if self.live_of(id).login.is_none() {
            digests.extend(self.earlier_digests(id));
        }
        if let Err(e) = keep(&self.job_dir(id), &digests) {
            self.log(&format!("{id}: the digests of its login couldn't be kept: {e}"));
        }
        let now = self.reread_secrets();
        let live = self.live_of(id);
        live.stream.masks = Arc::new(live.stream.masks.with(&now).with_digests(&digests));
        live.login = Some(login);
    }

    // Those of the seat's turn before: a resumed session can print again what it printed then.
    fn earlier_digests(&self, id: &JobId) -> Vec<Digest> {
        let Some(job) = self.state.jobs.get(id) else { return Vec::new() };
        let before = |j: &&Job| {
            j.owner == job.owner && j.kind == JobKind::Turn && j.id != *id && j.spec.created_ms <= job.spec.created_ms
        };
        let last = self.state.jobs.values().filter(before).max_by_key(|j| j.spec.created_ms);
        last.map(|j| kept(&self.job_dir(&j.id))).unwrap_or_default()
    }

    // The login file that the turn's CLI reads.
    fn login_read(&self, id: &JobId) -> Option<Stamp> {
        let job = self.state.jobs.get(id)?;
        let cli = super::watch::cli_of(&self.state, id)?;
        if let Some(c) = &job.spec.container {
            let dir = Folder::of(&self.opts.home, &c.name).ok()?.login();
            let file = if cli == Cli::Codex { login_files::CODEX_HANDED } else { login_files::CLAUDE_CREDENTIALS };
            return login_files::stamp(&dir, Path::new(file));
        }
        let logins = self.opts.home.logins();
        match cli {
            Cli::Claude => {
                let dir = login_files::claude_dir(job.account.as_deref()?);
                login_files::stamp(&logins, &dir.join(login_files::CLAUDE_CREDENTIALS))
            }
            Cli::Codex => login_files::stamp(&logins, Path::new(login_files::CODEX)),
            Cli::Agy => crate::agy_login::stamp(self.own_home(id)?),
            Cli::Vibe => crate::vibe_login::stamp(self.own_home(id)?),
        }
    }

    fn own_home(&self, id: &JobId) -> Option<&Path> {
        self.state.jobs.get(id)?.spec.env.get("HOME").map(Path::new)
    }
}
