use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::Receiver;

use mork_types::config::{Config, TunnelConfig};
use mork_types::protocol::{ErrorBody, ErrorCode};
use mork_types::web_tunnel::{TunnelStatus as Status, TunnelView};
use serde_json::{Value, json};

use super::Engine;
use crate::jobs::web_tunnels::Worker;
use crate::paths::Home;
use crate::secrets::Secrets;

#[derive(Default)]
pub(super) struct Tunnels {
    worker: Option<Worker>,
    wanted: BTreeSet<String>,
    states: BTreeMap<String, Status>,
    updates: BTreeMap<String, Receiver<Status>>,
    urls: BTreeMap<String, Option<String>>,
}

impl Tunnels {
    pub(super) fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.stop();
        }
        self.states.clear();
        self.updates.clear();
    }

    pub(super) fn rows(&self) -> Vec<TunnelView> {
        self.urls
            .iter()
            .map(|(name, url)| TunnelView {
                name: name.clone(),
                url: url.clone(),
                status: self.states.get(name).cloned().unwrap_or_default(),
            })
            .collect()
    }

    pub(super) fn definitions(&mut self, cfg: &Config, secrets: &Secrets) {
        self.urls = cfg
            .tunnels
            .iter()
            .filter(|(name, _)| secrets.hit(name).is_none())
            .map(|(name, t)| (name.clone(), secrets.hit(&t.url).is_none().then(|| t.url.clone())))
            .collect();
    }

    fn set(&mut self, home: &Home, name: &str, config: Option<TunnelConfig>) -> Result<(), String> {
        let status = if config.is_some() { Status::Opening } else { Status::Closing };
        let worker = self.worker.get_or_insert_with(|| Worker::start(home.clone()));
        let rx = worker.set(name, config)?;
        self.updates.insert(name.into(), rx);
        self.states.insert(name.into(), status);
        Ok(())
    }

    fn remember(&mut self, home: &Home, name: &str, open: bool) -> Result<(), String> {
        let mut wanted = self.wanted.clone();
        if open {
            wanted.insert(name.into());
        } else {
            wanted.remove(name);
        }
        if wanted != self.wanted {
            persist(home, &wanted)?;
            self.wanted = wanted;
        }
        Ok(())
    }

    pub(super) fn prepare_rename(&self, home: &Home, old: &str, new: &str) -> Result<bool, String> {
        if old == new || !self.wanted.contains(old) {
            return Ok(false);
        }
        // Either config name survives a crash between the config and requested-list replacements.
        let mut both = self.wanted.clone();
        both.insert(new.to_owned());
        persist(home, &both)?;
        Ok(true)
    }

    pub(super) fn save_wanted(&self, home: &Home) -> Result<(), String> {
        persist(home, &self.wanted)
    }

    pub(super) fn renamed(&mut self, old: &str, new: &str) -> Result<(), String> {
        if let Some(worker) = &self.worker {
            worker.rename(old, new)?;
        }
        if let Some(status) = self.states.remove(old) {
            self.states.insert(new.into(), status);
        }
        if let Some(rx) = self.updates.remove(old) {
            self.updates.insert(new.into(), rx);
        }
        if self.wanted.remove(old) {
            self.wanted.insert(new.into());
        }
        Ok(())
    }

    pub(super) fn reconnect(&mut self, home: &Home, name: &str, config: &TunnelConfig) -> Result<(), String> {
        if matches!(self.states.get(name), Some(Status::Open | Status::Opening)) {
            self.set(home, name, Some(config.clone()))?;
        }
        Ok(())
    }
}

fn persist(home: &Home, wanted: &BTreeSet<String>) -> Result<(), String> {
    let text: String = wanted.iter().map(|n| format!("{n}\n")).collect();
    std::fs::create_dir_all(home.door())
        .and_then(|()| crate::files::write_whole(&home.door().join("web-tunnels-open"), text.as_bytes()))
        .map_err(|e| format!("Could not remember the requested tunnels: {e}"))
}

impl Engine {
    pub(super) fn start_tunnels(&mut self, boot: bool) -> Result<(), String> {
        let home = &self.opts.home;
        let text = match std::fs::read_to_string(home.door().join("web-tunnels-open")) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("Could not read the requested tunnels: {e}")),
        };
        let saved: BTreeSet<_> = text.lines().map(String::from).collect();
        let wanted = self
            .ctx
            .config
            .tunnels
            .iter()
            .filter(|(n, t)| saved.contains(*n) || (boot && t.auto_open))
            .map(|(n, _)| n.clone())
            .collect();
        if saved != wanted {
            persist(home, &wanted)?;
        }
        self.tunnels.wanted = wanted;
        if self.ctx.config.tunnels.is_empty() {
            return Ok(());
        }
        self.tunnels.definitions(&self.ctx.config, &self.settings_secrets());
        for name in self.tunnels.wanted.clone() {
            let config = self.ctx.config.tunnels[&name].clone();
            if let Some(why) = self.tunnel_port_conflict(config.port) {
                self.tunnels.states.insert(name, Status::Failed(why));
            } else {
                self.tunnels.set(home, &name, Some(config))?;
            }
        }
        Ok(())
    }

    pub(super) fn tunnel_port_conflict(&self, port: u16) -> Option<String> {
        if self.bound_web_port == Some(port) {
            return Some(format!("Port {port} belongs to the dashboard."));
        }
        let card = self
            .state
            .cards
            .values()
            .filter(|c| c.stage.is_live())
            .find(|c| c.port == Some(port) || c.mock.and_then(|m| m.port) == Some(port))?;
        Some(format!("Port {port} belongs to card {}.", card.id))
    }

    pub(super) fn tunnel_request(&mut self, name: &str, open: bool) -> Result<Value, ErrorBody> {
        let refused = |s: String| ErrorBody::new(ErrorCode::Refused, s);
        let cfg = self.ctx.config.tunnels.get(name).ok_or_else(|| refused("Unknown tunnel.".into()))?;
        if open && let Some(why) = self.tunnel_port_conflict(cfg.port) {
            return Err(refused(why));
        }
        let status = self.tunnels.states.get(name).cloned().unwrap_or_default();
        let allowed = match status {
            Status::Closed => open,
            Status::Failed(_) | Status::Dropped(_) => true,
            Status::Open | Status::Opening => !open,
            Status::Closing => false,
        };
        if !allowed {
            return Err(refused("The tunnel's status changed.".into()));
        }
        let home = &self.opts.home;
        self.tunnels.remember(home, name, open).map_err(refused)?;
        self.tunnels.set(home, name, open.then(|| cfg.clone())).map_err(refused)?;
        self.publish_screen();
        Ok(json!({"tunnel":{}}))
    }

    pub(super) fn poll_tunnels(&mut self) {
        let mut updates = Vec::new();
        self.tunnels.updates.retain(|name, rx| {
            let Some(status) = rx.try_iter().last() else { return true };
            let active = status == Status::Open;
            updates.push((name.clone(), status));
            active
        });
        if updates.is_empty() {
            return;
        }
        for (name, mut status) in updates {
            if let Status::Failed(why) | Status::Dropped(why) = &mut status {
                *why = self.settings_secrets().mask(why);
            }
            self.tunnels.states.insert(name, status);
        }
        self.publish_screen();
    }
}
