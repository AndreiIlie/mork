use super::Engine;
use crate::jobs::wall_ports::{PortEdit, service_ports};
use crate::{config_edit, secrets::Secrets};
use mork_types::config::Config;
use mork_types::config::view::ConfigChange;
use mork_types::protocol::{ErrorBody, ErrorCode};
use serde_json::{Value, json};

pub(super) fn invalid_config_command(cmd: &Value, invalid: mork_types::catalog::Invalid, secrets: &Secrets) -> String {
    let masked = secrets.mask_value(cmd);
    // Serde can escape an offending value, so redact the input before it formats the diagnostic.
    let message = if masked == *cmd {
        invalid.message
    } else {
        mork_types::Command::parse(&masked, false)
            .err()
            .map_or_else(|| format!("Invalid field: {}", invalid.field), |e| e.message)
    };
    secrets.mask(&message)
}

impl Engine {
    pub(super) fn settings_secrets(&self) -> Secrets {
        Secrets::gather(&self.opts.home, &self.ctx.config, &self.ctx.telemetry)
    }

    pub(super) fn config_answer(&self) -> Result<Value, ErrorBody> {
        let secrets = self.settings_secrets();
        let stale =
            std::fs::read_to_string(&self.opts.config_path).ok().as_deref() != Some(self.loaded_config.as_str());
        Ok(json!({"config":config_edit::read(&self.ctx.config,&secrets,stale)}))
    }

    pub(super) fn config_change(&mut self, change: &ConfigChange) -> Result<Value, ErrorBody> {
        let secrets = self.settings_secrets();
        let saved = self.save_config(change, &secrets);
        let (text, mut cfg) = saved.map_err(|msg| ErrorBody::new(ErrorCode::Refused, secrets.mask(&msg)))?;
        cfg.mork.web_port = self.bound_web_port.or(cfg.mork.web_port);
        let previous = std::mem::replace(&mut self.ctx.config, cfg);
        self.loaded_config = text;
        if previous.tunnels != self.ctx.config.tunnels {
            self.apply_tunnel_edit(&previous, change, &secrets);
        }
        if previous.pools != self.ctx.config.pools {
            let claude_pools = self
                .ctx
                .config
                .claude_pools()
                .map(|(name, _)| (name.to_owned(), self.ctx.config.pool_label(name).to_owned()))
                .collect();
            self.views_cache.claude_accounts =
                crate::claude_accounts::Accounts::read(&self.opts.home.login_home(), claude_pools);
        }
        self.refresh_routing(crate::clock::now_ms());
        self.pipe.slots.freed = true;
        self.publish_screen();
        Ok(json!({"config.change":{}}))
    }

    fn save_config(&self, change: &ConfigChange, secrets: &Secrets) -> Result<(String, Config), String> {
        let home = &self.opts.home;
        let mut reservation = None;
        let mut renamed = false;
        let prepare = |cfg: &Config| {
            if let Some((old, new)) = config_edit::tunnels::new_name(cfg, change) {
                let port = cfg.tunnels[new].port;
                if let Some(why) = self.tunnel_port_conflict(port) {
                    return Err(why);
                }
                let ports = service_ports(cfg, self.bound_web_port);
                if ports != self.reserved_ports {
                    reservation =
                        Some(PortEdit::prepare(home, &self.reserved_ports, &ports).map_err(|e| e.to_string())?);
                }
                renamed = self.tunnels.prepare_rename(home, old, new)?;
            }
            Ok(())
        };
        let res =
            config_edit::save(&self.opts.config_path, &self.loaded_config, &self.ctx.config, change, secrets, prepare);
        if res.is_err() {
            if let Some(edit) = reservation {
                edit.rollback().map_err(|e| e.to_string())?;
            }
            if renamed {
                self.tunnels.save_wanted(home)?;
            }
        }
        res
    }

    fn apply_tunnel_edit(&mut self, previous: &Config, change: &ConfigChange, secrets: &Secrets) {
        let cfg = &self.ctx.config;
        self.reserved_ports = service_ports(cfg, self.bound_web_port);
        self.tunnels.definitions(cfg, secrets);
        let Some((old, new)) = config_edit::tunnels::new_name(cfg, change) else { return };
        let before = &previous.tunnels[old];
        let after = &cfg.tunnels[new];
        if old != new {
            self.tunnels.renamed(&self.opts.home, old, new);
        }
        if before.alias != after.alias || before.port != after.port || before.remote_port != after.remote_port {
            self.tunnels.reconnect(&self.opts.home, new, after);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_parse_refusals_explain_the_invalid_input_and_mask_secrets() {
        let mut secrets = Secrets::default();
        let token = "synthetic-\"token";
        secrets.add("test", token);
        let refusal = |read| {
            let cmd = json!({"config.change":{"change":{"section":"reach", "fields":{
                "domains":{"read":read, "value":{"entries":[]}}
            }}}});
            let invalid = mork_types::Command::parse(&cmd, false).unwrap_err();
            invalid_config_command(&cmd, invalid, &secrets)
        };
        assert!(refusal(json!({"entries":[3]})).contains("expected a string"));
        for read in [json!({token:[]}), json!({"entries":token})] {
            let masked = refusal(read);
            assert!(masked.contains("‹secret›"));
            assert!(!masked.contains("synthetic"));
        }
    }
}
