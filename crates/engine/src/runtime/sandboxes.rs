// A pilot card's Docker Sandbox on the engine's side: its name, key and source folder, the host jobs that make it
// ready, its port's reservation, the reload it holds up, and its removal.

use std::path::PathBuf;

use mork_core::decide::Event;
use mork_core::state::{Change, State};
use mork_types::action::ActionWhat;
use mork_types::job::{JobKind, WallMode};
use mork_types::sandbox::{Key, Phase, Sandbox, Step, Vm};
use mork_types::state::Job;
use mork_types::work::{ActionFailure, Purpose};
use mork_types::{CardId, Sha};
use serde_json::{Value, json};

use super::Engine;
use super::act_run::{Call, failed};
use super::handoff;
use super::work::{Plan, json_of, plan};
use super::work_plan::Worktree;
use crate::jobs::sandbox::{CloneSetup, Owned, Sbx, host_env};
use crate::jobs::sandbox_work::inbox;
use crate::jobs::wall_ports::PortEdit;
use crate::jobs::work::Order;
use crate::random;
use crate::secrets::Secrets;

/// The keys of the living sandboxes, for every mask and leak check.
pub(super) fn keys(state: &State) -> Vec<String> {
    state.sandboxes.values().filter_map(|s| s.vm.as_ref()).map(|vm| vm.key.0.clone()).collect()
}

pub(super) fn mask(secrets: &mut Secrets, keys: &[String]) {
    for key in keys {
        secrets.add("a sandbox's key", key);
    }
}

impl Engine {
    /// Where the host puts a file its card's builder reads in its clone: a sandbox's gets it at its next start.
    pub(super) fn builder_dir(&self, card: &CardId) -> PathBuf {
        let Some(vm) = self.state.sandboxes.get(card).and_then(|s| s.vm.as_ref()) else {
            return self.clone_dir(card.as_str());
        };
        let dir = inbox(&self.opts.home.sandboxes(), &vm.name);
        if let Err(e) = std::fs::create_dir_all(dir.join(".git")) {
            self.log(&format!("{}: {e}", dir.display()));
        }
        dir
    }

    /// Saves a new sandbox's name, key and source folder before Docker is asked for it; a named one keeps its own.
    pub(super) fn name_sandbox(&mut self, purpose: &Purpose) -> Result<(), String> {
        let Purpose::Sandbox { card, step: Step::Create } = purpose else { return Ok(()) };
        self.follow_sandbox_ports()?;
        if self.state.sandboxes.get(card).is_some_and(|s| s.vm.is_none()) {
            let vm = self.new_vm(card).map_err(|e| format!("a sandbox's name and key: {e}"))?;
            self.apply(&Event::SandboxNamed { card: card.clone(), vm: Box::new(vm) });
            self.reread_secrets();
        }
        if self.state.sandboxes.get(card).is_none_or(|s| s.vm.is_none()) {
            return Err(format!("{card} has no sandbox to make"));
        }
        Ok(())
    }

    fn new_vm(&self, card: &CardId) -> std::io::Result<Vm> {
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let name = format!("mork-{card}-{}", hex(&random::bytes_exact::<8>()?));
        let folder = self.opts.home.sandboxes();
        std::fs::create_dir_all(&folder)?;
        // Docker reports the path it resolved, so the saved one must hold no link.
        let source = folder.canonicalize()?.join(&name).display().to_string();
        Ok(Vm { name, key: Key(hex(&random::bytes_exact::<32>()?)), source, id: None })
    }

    /// Keeps every wall's proxy off the living sandbox's port.
    pub(super) fn follow_sandbox_ports(&mut self) -> Result<(), String> {
        let ports = self.service_ports(&self.ctx.config);
        if ports != self.reserved_ports {
            PortEdit::prepare(&self.opts.home, &self.reserved_ports, &ports)
                .map_err(|e| format!("the sandbox's port couldn't be reserved: {e}"))?;
            self.reserved_ports = ports;
        }
        Ok(())
    }

    pub(super) fn sandboxes_changed(&mut self, changes: &[Change]) {
        let changed = changes.iter().any(|c| matches!(c, Change::PutSandbox(_) | Change::RemoveSandbox { .. }));
        if changed && let Err(why) = self.follow_sandbox_ports() {
            self.log(&why);
        }
        if changed {
            self.follow_relay(None);
        }
    }

    /// Why a reload would strand a living sandbox: the config the next build reads no longer has its section.
    pub(super) fn sandbox_reload_refusal(&self) -> Option<String> {
        if self.state.sandboxes.is_empty() {
            return None;
        }
        match crate::config::read(&self.opts.config_path) {
            Ok(config) => mork_core::sandbox::config_refusal(&self.state, &config),
            Err(e) => Some(e.to_string()),
        }
    }
}

/// Has a job in a sandbox run on the host with the operator's Docker, and no other setting of Mork's.
pub(super) fn on_host(job: &mut Job) {
    let spec = &mut job.spec;
    spec.wall = WallMode::None;
    spec.env.retain(|k, _| matches!(k.as_str(), "MORK_JOB" | "MORK_IO"));
    spec.env.extend(host_env());
    // The source's git reads no configuration of the operator's, whose filters the checkout could run.
    spec.env.insert("GIT_CONFIG_GLOBAL".into(), "/dev/null".into());
    spec.env.insert("GIT_CONFIG_NOSYSTEM".into(), "1".into());
}

impl Worktree {
    fn plan_docker(&self, purpose: &Purpose) -> Plan {
        let pl = plan(purpose, JobKind::Bundle, self.argv.clone(), "/", &self.card.project);
        Plan { docker: true, ..pl }
    }

    /// The capture of the clone the card's builder works in, when that is a sandbox's.
    pub(super) fn plan_capture(&self, purpose: &Purpose) -> Option<Result<Plan, String>> {
        let s = self.sandbox.as_ref().filter(|s| s.phase == Phase::Live)?;
        let c = &self.card;
        let past = c.fork.as_ref().or(s.base.as_ref()).map(ToString::to_string).unwrap_or_default();
        let home = self.home.root().display().to_string();
        let mut pl = self.plan_docker(purpose);
        Some(json_of(&Order::SandboxBundle { home, card: c.id.to_string(), past }).map(|order| {
            pl.files.insert("work.json".into(), order);
            pl
        }))
    }

    /// The order of a sandbox's step, the commits its clone starts from bundled out of the mirror.
    pub(super) fn plan_sandbox(
        &self,
        purpose: &Purpose,
        step: Step,
        exports: &mut Vec<PathBuf>,
    ) -> Result<Plan, String> {
        let c = &self.card;
        let missing = || format!("{} has no sandbox", c.id);
        let s: &Sandbox = self.sandbox.as_ref().ok_or_else(missing)?;
        let vm = s.vm.clone().ok_or_else(missing)?;
        let mut pl = self.plan_docker(purpose);
        let home = self.home.root().display().to_string();
        let order = match step {
            Step::Start => {
                let skills = self.skills.as_ref().map(|d| d.display().to_string());
                let setup = || CloneSetup { author: self.author.clone(), base: self.project.base.clone() };
                let fresh = (s.phase == Phase::Creating).then(setup);
                Order::SandboxStart { home, card: c.id.to_string(), fresh, skills }
            }
            Step::Create => {
                let start = s.base.as_ref().ok_or("the sandbox has no commit to start at")?;
                let tip = c.base_tip.as_ref().filter(|t| *t != start);
                let tip = tip.map(|t| self.bundle_in(&mut pl, exports, "base", t, "refs/mork/base".into()));
                Order::SandboxCreate {
                    home,
                    name: vm.name,
                    source: vm.source,
                    cpus: s.cpus,
                    memory: s.memory.clone(),
                    branch: c.branch.clone().ok_or("the card has no branch")?,
                    start: self.bundle_in(&mut pl, exports, "start", start, "refs/mork/start".into())?,
                    base: self.project.base.clone(),
                    tip: tip.transpose()?,
                }
            }
        };
        pl.files.insert("work.json".into(), json_of(&order)?);
        Ok(pl)
    }
}

/// `RemoveSandbox`: what its builder left goes into the card's records, then Docker's sandbox goes with its kept volumes
/// and its folders here, or nothing when it isn't Mork's.
pub(super) fn remove(c: &Call) -> Result<Value, ActionFailure> {
    let ActionWhat::RemoveSandbox { card, name, source, id, save } = &c.action.what else {
        return Err(failed("not a sandbox's removal"));
    };
    let own = Owned { name, source, id: id.as_deref() };
    let sbx = Sbx { home: c.home.root() };
    let kept = if *save { keep(c, card, &sbx, own)? } else { None };
    let mut gone = sbx.remove(own).map_err(failed)?;
    let in_dir = inbox(&c.home.sandboxes(), name);
    for left in [in_dir.with_extension("taken"), in_dir, unpacked(c, name)] {
        let _ = std::fs::remove_dir_all(left);
    }
    gone["handoff"] = kept.unwrap_or_default();
    Ok(gone)
}

fn unpacked(c: &Call, name: &str) -> PathBuf {
    c.home.sandboxes().join(format!("{name}.left"))
}

// A copy recorded whole was made by an earlier try, whose sandbox may be gone since.
fn keep(c: &Call, card: &CardId, sbx: &Sbx<'_>, own: Owned<'_>) -> Result<Option<Value>, ActionFailure> {
    let k = c.card()?;
    let to = c.home.records().join(c.project.as_str()).join(mork_core::memory::handoff_dir(card, k.run));
    let words =
        |e: std::io::Error| failed(format!("{card}'s work in its sandbox wasn't kept, so the sandbox stays: {e}"));
    let mut copied = handoff::recorded(&to).map_err(words)?;
    if copied.is_none() {
        let into = unpacked(c, own.name);
        super::work::fresh_dir(&into).map_err(failed)?;
        let known: Vec<&str> = [&k.head, &k.fork, &k.base_tip].into_iter().flatten().map(Sha::as_str).collect();
        let there = sbx.keep(own, &known, &into.join("all"));
        if there.map_err(|e| words(std::io::Error::other(e)))? {
            copied = handoff::preserve_folder(&into, "all", &to).map_err(words)?;
        }
    }
    Ok(copied.map(|h| json!({"dir": to, "files": h.files, "skipped": h.skipped})))
}
