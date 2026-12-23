// A pilot card's Docker Sandbox on the engine's side: its name, key and source folder, the host jobs that make it
// ready, its port's reservation, the reload it holds up, and its removal.

use std::path::PathBuf;

use mork_core::decide::Event;
use mork_core::state::{Change, State};
use mork_types::CardId;
use mork_types::action::ActionWhat;
use mork_types::job::{JobKind, WallMode};
use mork_types::sandbox::{Key, Phase, Sandbox, Step, Vm};
use mork_types::state::Job;
use mork_types::work::{ActionFailure, Purpose};
use serde_json::Value;

use super::Engine;
use super::work::{Plan, json_of, plan};
use super::work_plan::Worktree;
use crate::jobs::sandbox::{Owned, Sbx, host_env};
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

/// Runs a sandbox's job on the host with the operator's Docker, and no other setting of Mork's.
pub(super) fn on_host(job: &mut Job) {
    if !matches!(job.purpose, Some(Purpose::Sandbox { .. })) {
        return;
    }
    let spec = &mut job.spec;
    spec.wall = WallMode::None;
    spec.env.retain(|k, _| matches!(k.as_str(), "MORK_JOB" | "MORK_IO"));
    spec.env.extend(host_env());
    // The source's git reads no configuration of the operator's, whose filters the checkout could run.
    spec.env.insert("GIT_CONFIG_GLOBAL".into(), "/dev/null".into());
    spec.env.insert("GIT_CONFIG_NOSYSTEM".into(), "1".into());
}

impl Worktree {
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
        let mut pl = plan(purpose, JobKind::Bundle, self.argv.clone(), "/", &c.project);
        let home = self.home.root().display().to_string();
        let order = match step {
            Step::Start => {
                let skills = self.skills.as_ref().map(|d| d.display().to_string());
                Order::SandboxStart { home, card: c.id.to_string(), fresh: s.phase == Phase::Creating, skills }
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

/// `RemoveSandbox`: Docker's sandbox, its kept volumes and its source folder, or nothing when it isn't Mork's.
pub(super) fn remove(home: &crate::paths::Home, what: &ActionWhat) -> Result<Value, ActionFailure> {
    let ActionWhat::RemoveSandbox { name, source, id, .. } = what else {
        return Err(ActionFailure::Failed { words: "not a sandbox's removal".into() });
    };
    Sbx { home: home.root() }
        .remove(Owned { name, source, id: id.as_deref() })
        .map_err(|words| ActionFailure::Failed { words })
}
