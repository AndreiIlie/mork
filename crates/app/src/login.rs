use mork_engine::jobs::context::Context;
use mork_engine::jobs::launch;
use mork_engine::paths::Home;
use mork_engine::{agy_login, clock, login_files, vibe_login};
use mork_types::config::{Cli, Config};

use crate::local::{context, fail};

enum TrustedRun {
    Agy(agy_login::Trusted),
    Vibe(vibe_login::Trusted),
}

impl TrustedRun {
    fn begin(home: &Home, cli: Cli) -> Result<Option<Self>, String> {
        match cli {
            Cli::Agy => agy_login::Trusted::begin(home).map(|t| Some(Self::Agy(t))).map_err(|e| e.to_string()),
            Cli::Vibe => vibe_login::Trusted::begin(home).map(|t| Some(Self::Vibe(t))).map_err(|e| e.to_string()),
            Cli::Claude | Cli::Codex => Ok(None),
        }
    }

    fn finish(self, code: i32) -> Result<(), String> {
        let (res, missing) = match self {
            Self::Agy(run) => (run.finish(code == 0), "agy left no usable sign-in: the shared agy login is unchanged"),
            Self::Vibe(run) => {
                (run.finish(code == 0), "vibe left no usable OIDC sign-in: the shared Vibe login is unchanged")
            }
        };
        match res {
            Err(e) => Err(e.to_string()),
            Ok(false) if code == 0 => Err(missing.into()),
            Ok(_) => Ok(()),
        }
    }
}

/// `mork login claude <pool>|codex|agy|vibe`: an interactive wall in the login home.
pub fn run(home: &Home, rest: &[String]) -> i32 {
    let Some(cli) = rest.first().and_then(|name| Cli::parse(name)) else {
        return fail("mork login claude <pool>|codex|agy|vibe");
    };
    let ctx = match context(home) {
        Ok(c) => c,
        Err(e) => return fail(&e),
    };
    let pool = match claude_pool(&ctx.config, cli, rest.get(1)) {
        Ok(pool) => pool,
        Err(e) => return fail(&e),
    };
    let argv = match cli {
        Cli::Claude => vec!["claude".into(), "auth".into(), "login".into()],
        Cli::Codex => vec!["codex".into(), "login".into()],
        // agy's pasted code and Vibe's device flow need neither a callback port nor a session bus.
        Cli::Agy => vec!["agy".into(), "acp".into(), "--login".into()],
        Cli::Vibe => vec!["vibe".into(), "--setup".into()],
    };
    for d in [home.login_home(), home.run_dir(), home.builds()] {
        let _ = std::fs::create_dir_all(d);
    }
    // Mork's renewal of the pool's old login could still write over the new one: they take turns.
    let _held = match pool.as_deref().map(|name| login_files::hold_claude(home, name)).transpose() {
        Ok(held) => held,
        Err(e) => return fail(&e.to_string()),
    };
    let trusted = match TrustedRun::begin(home, cli) {
        Ok(trusted) => trusted,
        Err(e) => return fail(&e),
    };
    let spec = match login_spec(home, &ctx, cli, pool.as_deref(), argv) {
        Ok(spec) => spec,
        Err(e) => return fail(&e),
    };
    let code = launch::interactive_wall(&spec, home.root()).unwrap_or_else(|e| fail(&e.to_string()));
    if let Some(run) = trusted
        && let Err(e) = run.finish(code)
    {
        return fail(&e);
    }
    if code == 0
        && cli == Cli::Codex
        && let Err(e) = login_files::publish_codex(home)
    {
        return fail(&e.to_string());
    }
    let pools: Vec<String> = ctx.config.claude_pools().map(|(name, _)| name.to_owned()).collect();
    if code == 0
        && let Some(name) = &pool
        && let Some(other) = mork_engine::claude_accounts::duplicate_of(&home.logins(), &pools, name)
    {
        return fail(&format!(
            "Claude pool `{name}` signed in to the account pool `{other}` uses: run `mork login claude {name}` \
             again with another account"
        ));
    }
    code
}

// The configured Claude pool a Claude login names; codex, agy, and vibe name none.
fn claude_pool(config: &Config, cli: Cli, named: Option<&String>) -> Result<Option<String>, String> {
    if cli != Cli::Claude {
        return Ok(None);
    }
    if let Some(name) = named.filter(|name| config.claude_pool(name).is_some()) {
        return Ok(Some(name.clone()));
    }
    let pools: Vec<&str> = config.claude_pools().map(|(name, _)| name).collect();
    let pools = if pools.is_empty() { "none".to_owned() } else { pools.join(", ") };
    Err(format!("mork login claude <pool>: the configured Claude pools are {pools}"))
}

// The login's job: the login home its folder, a Claude pool's own folder its configuration and credentials.
fn login_spec(
    home: &Home,
    ctx: &Context,
    cli: Cli,
    pool: Option<&str>,
    argv: Vec<String>,
) -> Result<mork_types::job::JobSpec, String> {
    let owner = mork_types::AgentKey::new("login");
    let id = mork_types::JobId::new("login");
    let ah = home.login_home();
    let mut places = ctx.places(&ah, Vec::new(), Vec::new(), None, &[])?;
    let mut env = ctx.env(&id, &owner, None, &[], &home.job(id.as_str()).join("io"));
    mork_engine::seat_homes::env(home, &ah, pool, &mut env);
    if let Some(name) = pool {
        env.insert("CLAUDE_CONFIG_DIR".into(), home.claude_login(name).display().to_string());
    }
    mork_engine::seat_homes::login_places(home, &ah, cli, pool, &mut places).map_err(|e| e.to_string())?;
    env.insert("TERM".into(), std::env::var("TERM").unwrap_or_else(|_| "xterm-256color".into()));
    if cli == Cli::Agy {
        env.insert("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into());
    }
    if cli == Cli::Vibe {
        mork_engine::seat_homes::vibe_env(&mut env);
        env.remove("DISPLAY");
        env.remove("WAYLAND_DISPLAY");
        env.insert("VIBE_CLI_OIDC_FLOW".into(), "device".into());
    }
    Ok(ctx.spec(
        &id,
        mork_types::job::JobKind::Turn,
        &owner,
        argv,
        &ah.display().to_string(),
        &places,
        env,
        Some(ctx.config.mork.ports.clone()),
        clock::now_ms(),
    ))
}
