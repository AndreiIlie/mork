// Unified per-pool configuration under `[pools.<name>]` (fac-856).

use serde::{Deserialize, Serialize};

use super::{Cli, Config, bench};

/// Built-in non-Claude quota pool keys.
pub const BUILT_IN_POOLS: &[&str] = &["codex", "agy gemini", "agy 3p", "vibe"];

/// One `[pools.<name>]` entry: pricing, quota conversion rates, and Claude subscription metadata.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolConfig {
    /// Set to `claude` for a configured Claude subscription pool; omitted for built-in pools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli: Option<Cli>,
    /// Display label in Usage and the model picker; defaults to `claude <name>` for Claude pools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Full Claude model IDs this subscription cannot run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_models: Option<Vec<String>>,
    /// Monthly subscription price in whole dollars; omitted leaves the pool unpriced for engine choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly: Option<u32>,
    /// Quota percentage points burned per API dollar; defaults to `bench::points_per_dollar`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points_per_dollar: Option<f64>,
    /// Claude Fable weekly sub-cap points per API dollar; defaults to `bench::points_per_dollar`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fable_points_per_dollar: Option<f64>,
    /// Five-hour window points per API dollar; defaults to the weekly rate times `bench::five_hour_multiple`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hour_points_per_dollar: Option<f64>,
}

impl PoolConfig {
    /// Whether this pool permits the model in its configuration.
    pub fn allows_model(&self, model: &str) -> bool {
        self.exclude_models.as_ref().is_none_or(|ids| ids.iter().all(|id| id != model))
    }

    /// Convenience constructor for a configured Claude subscription pool with optional monthly price.
    pub fn claude(label: Option<String>, monthly: Option<u32>) -> Self {
        Self { cli: Some(Cli::Claude), label, monthly, ..Self::default() }
    }
}

impl Config {
    /// Configured pool keys in `mork.toml` order, then any omitted keys alphabetically.
    pub fn ordered_pool_names(&self) -> impl Iterator<Item = &String> {
        let rest = self.pools.keys().filter(|name| !self.pool_order.contains(name));
        self.pool_order.iter().filter(|name| self.pools.contains_key(*name)).chain(rest)
    }

    /// Configured Claude subscription pools `(name, config)` in file order.
    pub fn claude_pools(&self) -> impl Iterator<Item = (&str, &PoolConfig)> {
        self.ordered_pool_names()
            .filter_map(|name| self.pools.get(name).filter(|p| p.cli == Some(Cli::Claude)).map(|p| (name.as_str(), p)))
    }

    /// A configured Claude subscription pool by its config key.
    pub fn claude_pool(&self, name: &str) -> Option<&PoolConfig> {
        self.pools.get(name).filter(|p| p.cli == Some(Cli::Claude))
    }

    /// Display label for a pool key: configured `label`, trimmed, or its pool ID `claude <name>` for Claude pools.
    pub fn pool_label(&self, name: &str) -> String {
        if let Some(pool) = self.claude_pool(name) {
            return pool
                .label
                .as_deref()
                .map(str::trim)
                .map_or_else(|| crate::usage::pool_key(Cli::Claude, "account", Some(name)), str::to_owned);
        }
        name.to_owned()
    }

    /// Monthly subscription price for a runtime pool key (`codex`, `agy gemini`, `agy 3p`, `vibe`, or `claude <name>`).
    pub fn pool_monthly(&self, pool: &str) -> Option<u32> {
        if let Some(name) = pool.strip_prefix("claude ") {
            self.claude_pool(name)?.monthly
        } else {
            self.pools.get(pool)?.monthly
        }
    }

    /// Quota percentage points burned per API dollar for `(cli, bucket, account)`, falling back to `bench`; always
    /// `None` for Vibe, whose monthly rate comes from verified billing rather than config.
    pub fn pool_points_per_dollar(&self, cli: Cli, bucket: &str, account: Option<&str>) -> Option<f64> {
        if cli == Cli::Vibe {
            return None;
        }
        let configured = self.quota_pool(cli, bucket, account).and_then(|pool| {
            if cli == Cli::Claude && bucket == "fable" { pool.fable_points_per_dollar } else { pool.points_per_dollar }
        });
        configured.or_else(|| bench::points_per_dollar(cli, bucket))
    }

    /// Five-hour window points per API dollar for `(cli, bucket, account)`: configured, else the weekly rate times
    /// `bench::five_hour_multiple`; none for Vibe, which has no five-hour window.
    pub fn pool_five_hour_points_per_dollar(&self, cli: Cli, bucket: &str, account: Option<&str>) -> Option<f64> {
        if cli == Cli::Vibe {
            return None;
        }
        let configured = self.quota_pool(cli, bucket, account).and_then(|pool| pool.five_hour_points_per_dollar);
        configured.or_else(|| {
            Some(self.pool_points_per_dollar(cli, bucket, account)? * bench::five_hour_multiple(cli, bucket)?)
        })
    }

    fn quota_pool(&self, cli: Cli, bucket: &str, account: Option<&str>) -> Option<&PoolConfig> {
        if cli == Cli::Claude {
            account.and_then(|name| self.claude_pool(name))
        } else {
            self.pools.get(&crate::usage::pool_name(cli, bucket))
        }
    }

    /// Resolves a Claude subscription selector by exact config name, `claude <name>` key, or display label.
    pub fn resolve_claude_account(&self, selector: &str) -> Option<&str> {
        let selector = selector.trim();
        if self.claude_pool(selector).is_some() {
            return self.pools.get_key_value(selector).map(|(k, _)| k.as_str());
        }
        if let Some(name) = selector.strip_prefix("claude ")
            && self.claude_pool(name).is_some()
        {
            return self.pools.get_key_value(name).map(|(k, _)| k.as_str());
        }
        self.claude_pools().find(|(name, _)| self.pool_label(name) == selector).map(|(name, _)| name)
    }
}
