use std::collections::BTreeMap;
use std::io;

use mork_engine::jobs::maintenance::{Account, Op, Run};
use mork_engine::jobs::sign_in;
use mork_engine::paths::Home;
use mork_engine::{agy_login, claude_accounts, claude_login, login_files, seat_homes, vibe_login};
use mork_types::config::{Cli, Config};

use crate::local::{context_with, fail};

const USAGE: &str = "mork login claude <pool>|codex|agy|vibe";

// What a sign-in works on, each but Codex's a copy under a lock. Dropped, it leaves the shared login as it is.
enum SignIn<'a> {
    Claude(claude_login::SignIn),
    Codex(&'a Home),
    Agy(agy_login::Trusted),
    Vibe(vibe_login::Trusted),
}

impl<'a> SignIn<'a> {
    fn begin(home: &'a Home, account: Account<'_>) -> io::Result<Self> {
        seat_homes::login_home(home)?;
        match account {
            Account::Claude(pool) => claude_login::SignIn::begin(home, pool).map(Self::Claude),
            Account::Codex => seat_homes::link_codex_login(home).map(|()| Self::Codex(home)),
            Account::Agy => agy_login::Trusted::begin(home).map(Self::Agy),
            Account::Vibe => vibe_login::Trusted::begin(home).map(Self::Vibe),
        }
    }

    // Publishes the login that a successful run left.
    fn finish(self, succeeded: bool) -> Result<(), String> {
        let (held, who) = match self {
            Self::Claude(run) => (run.finish(succeeded), "claude left no usable sign-in: the pool's login"),
            Self::Codex(home) if succeeded => return login_files::publish_codex(home).map_err(|e| e.to_string()),
            Self::Codex(_) => return Ok(()),
            Self::Agy(run) => (run.finish(succeeded), "agy left no usable sign-in: the shared agy login"),
            Self::Vibe(run) => (run.finish(succeeded), "vibe left no usable OIDC sign-in: the shared Vibe login"),
        };
        if !held.map_err(|e| e.to_string())? && succeeded {
            return Err(format!("{who} is unchanged"));
        }
        Ok(())
    }
}

/// `mork login claude <pool>|codex|agy|vibe`: the CLI's own sign-in, on the operator's terminal and in no wall.
pub fn run(home: &Home, rest: &[String]) -> i32 {
    sign_in::apart(|| attempt(home, rest).unwrap_or_else(|e| fail(&e))).unwrap_or_else(|e| fail(&e))
}

fn attempt(home: &Home, rest: &[String]) -> Result<i32, String> {
    let cli = rest.first().and_then(|name| Cli::parse(name)).ok_or(USAGE)?;
    // The operator's own telemetry settings can hold a credential, which no sign-in needs.
    let ctx = context_with(home, BTreeMap::new())?;
    let account = match cli {
        Cli::Claude => Account::Claude(claude_pool(&ctx.config, rest.get(1))?),
        Cli::Codex => Account::Codex,
        Cli::Agy => Account::Agy,
        Cli::Vibe => Account::Vibe,
    };
    let held = SignIn::begin(home, account).map_err(|e| e.to_string())?;
    let code = Run::new(&ctx, Op::SignIn(account)).attended().unwrap_or_else(|e| {
        fail(&e);
        if e.kind() == io::ErrorKind::NotFound { 127 } else { 1 }
    });
    held.finish(code == 0)?;
    let pools: Vec<String> = ctx.config.claude_pools().map(|(name, _)| name.to_owned()).collect();
    if code == 0
        && let Account::Claude(name) = account
        && let Some(other) = claude_accounts::duplicate_of(&home.logins(), &pools, name)
    {
        return Err(format!(
            "Claude pool `{name}` signed in to the account pool `{other}` uses: run `mork login claude {name}` \
             again with another account"
        ));
    }
    Ok(code)
}

// The configured Claude pool that the operator named.
fn claude_pool<'a>(config: &Config, named: Option<&'a String>) -> Result<&'a str, String> {
    if let Some(name) = named.filter(|name| config.claude_pool(name).is_some()) {
        return Ok(name);
    }
    let pools: Vec<&str> = config.claude_pools().map(|(name, _)| name).collect();
    let pools = if pools.is_empty() { "none".to_owned() } else { pools.join(", ") };
    Err(format!("mork login claude <pool>: the configured Claude pools are {pools}"))
}
