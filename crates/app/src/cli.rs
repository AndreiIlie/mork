// 1.7

use std::path::{Path, PathBuf};

use mork_engine::cli::claude_hooks::Hook;
use mork_engine::paths::Home;
use mork_engine::runtime::{self, Options};
use mork_engine::{clock, config, jobs};

use crate::{container, ctl, launcher, local};

/// The commit this binary was built from.
pub fn commit() -> String {
    env!("MORK_COMMIT").to_owned()
}

/// Whether this binary is of a tree with changes (`hello.dirty`).
pub fn dirty() -> bool {
    env!("MORK_DIRTY") == "true"
}

pub fn bin() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("mork"))
}

fn home() -> Result<Home, i32> {
    Home::from_env().ok_or_else(|| {
        eprintln!("mork: no home: set MORK_HOME, XDG_DATA_HOME or HOME");
        2
    })
}

// What a container's own `mork` runs there itself: any other word goes to Mork on the host.
const OWN: [&str; 8] = [
    "container-idle",
    "container-hold",
    "container-link",
    "container-clean",
    "container-work",
    "container-preview",
    "claude-agent-hook",
    "version",
];

/// Runs the command line; returns the exit code.
pub fn run(args: &[String]) -> i32 {
    let rest = args.get(2..).unwrap_or(&[]);
    let sub = args.get(1).map(String::as_str);
    if jobs::mini::inside() && !sub.is_some_and(|s| OWN.contains(&s)) {
        return crate::relay::from_container(args.get(1..).unwrap_or(&[]));
    }
    match sub {
        Some("supervise") => match rest.first() {
            Some(dir) => jobs::supervisor::main(Path::new(dir)),
            None => usage("mork supervise <job folder>"),
        },
        Some("sandbox-turn") => match rest.first() {
            Some(dir) => jobs::sandbox_turn::main(Path::new(dir)),
            None => usage("mork sandbox-turn <job folder>"),
        },
        Some("mini") => match rest.first() {
            Some(dir) => jobs::mini::serve::main(Path::new(dir)),
            None => usage("mork mini <container folder>"),
        },
        Some("container-idle") => jobs::mini::serve::idle(rest),
        Some("container-hold") => jobs::mini::hold::main(rest),
        Some("container-link") => jobs::mini::link::main(rest),
        Some("container-clean") => jobs::mini::clean::main(),
        Some("container-preview") => jobs::mini::preview_hold::main(rest),
        Some("container-work") => jobs::container_work::main(rest),
        Some("container-build") => match rest.first() {
            Some(folder) => jobs::container_build::main(Path::new(folder)),
            None => usage("mork container-build <build folder>"),
        },
        Some("container-candidate") => jobs::container_candidate::main(rest),
        Some("wall-proxy") => match rest.first() {
            Some(dir) => jobs::wall_proxy::main(Path::new(dir)),
            None => usage("mork wall-proxy <job folder>"),
        },
        Some("wall-exec") => {
            eprintln!("{}", jobs::wall_exec::run(rest));
            126
        }
        Some("version") => local::version(rest),
        Some("image") => local::image(rest),
        Some("container") => container::run(rest),
        Some("--check-config") => local::check_config(),
        Some("work") => match rest.first() {
            Some(order) => match jobs::work::run(Path::new(order)) {
                Ok(code) => code,
                Err(e) => {
                    eprintln!("mork work: {e}");
                    1
                }
            },
            None => usage("mork work <order.json>"),
        },
        Some("test") => jobs::slot_client::run(rest, &commit()),
        Some("manual") => ctl::print(mork_core::ctl::manual(rest)),
        Some("relay") => crate::relay::run(rest),
        Some("claude-agent-hook") => claude_hook(Hook::Agent),
        Some("claude-path-hook") => claude_hook(Hook::Path),
        // The door's dispatcher (fac-1, fac-86): the engine's own local child, reaching a target
        // over the operator's ssh alias with the box's own tools, nothing of Mork's installed there.
        Some("door-dispatch") => jobs::door_dispatch::main(rest),
        Some("live-probe") => mork_app::live::probe(rest),
        _ => not_run(sub, rest).unwrap_or_else(|| with_home(sub, args, rest)),
    }
}

const LIVE_CHECK: &str = "mork live-check
Checks the walls and the real Claude and Codex in a scratch home, spending quota on their turns.";

const INSTALL: &str = "mork install [--path]
Writes the desktop launcher, creating or repairing the `~/.local/bin/mork` shortcut it uses.
With `--path`, only points the shortcut at this build.";

// The exit code of a command that takes effect at once and wasn't asked to: its help, or arguments it doesn't take.
fn not_run(sub: Option<&str>, rest: &[String]) -> Option<i32> {
    let (help, taken) = match sub? {
        "live-check" => (LIVE_CHECK, rest.is_empty()),
        "install" => (INSTALL, rest.is_empty() || rest == ["--path"]),
        _ => return None,
    };
    if rest.iter().any(|a| a == "--help") {
        println!("{help}");
        return Some(0);
    }
    (!taken).then(|| usage(help))
}

fn with_home(sub: Option<&str>, args: &[String], rest: &[String]) -> i32 {
    let home = match home() {
        Ok(h) => h,
        Err(c) => return c,
    };
    if home.is_anothers()
        && let Some(code) = on_anothers(sub, &home)
    {
        return code;
    }
    match sub {
        None | Some("--no-browser") => app(&home, args, None),
        Some("--reloaded") => match rest.first() {
            Some(id) => app(&home, args, Some(id.clone())),
            None => usage("mork --reloaded <id>"),
        },
        Some("ctl") => ctl::run(&home, &commit(), &args[1..]),
        Some("build") => local::build(&home, rest),
        Some("pin") => local::pin(&home, rest),
        Some("status") => local::status(&home),
        Some("doctor") => local::doctor(&home),
        Some("login") => crate::login::run(&home, rest),
        Some("init") => local::init(&home, rest),
        Some("install") => local::install(rest),
        Some("web") => local::web(&home),
        Some("live-check") => mork_app::live::run(&home, &bin()),
        Some(other) => usage(&format!("mork: unknown command `{other}`; see 1.7")),
    }
}

// What differs on another account's Mork: it is never started here, and what needs its private home is refused.
fn on_anothers(sub: Option<&str>, home: &Home) -> Option<i32> {
    let why = match sub {
        None | Some("--no-browser") => match ctl::dashboard_port(home) {
            Ok(None) => format!("{}; only the account it runs as can start it", ctl::not_running(home)),
            Ok(Some(port)) if sub.is_none() => match open_dashboard(home, port) {
                Ok(()) => return Some(0),
                Err(e) => format!("couldn't open the dashboard: {e}"),
            },
            Ok(Some(_)) => format!("Mork already runs on {}", home.root().display()),
            Err(e) => e,
        },
        Some(name @ ("--reloaded" | "doctor" | "login" | "init" | "live-check")) => {
            format!("run `mork {name}` as the account that runs Mork on {}", home.root().display())
        }
        Some(_) => return None,
    };
    eprintln!("mork: {why}");
    Some(1)
}

fn open_dashboard(home: &Home, port: u16) -> Result<(), String> {
    jobs::launch::browser(home.root(), &mork_engine::web::key::address(port)).map_err(|e| e.to_string())
}

fn usage(text: &str) -> i32 {
    eprintln!("{text}");
    2
}

fn claude_hook(hook: Hook) -> i32 {
    match hook.check(std::io::stdin().lock()) {
        Ok(()) => 0,
        Err(reason) => {
            eprintln!("{reason}");
            2
        }
    }
}

// Without `--reloaded`, the launcher rule runs first (1.7.4).
fn app(home: &Home, args: &[String], reloaded: Option<String>) -> i32 {
    let began = clock::instant();
    if reloaded.is_none()
        && let Some(code) = launcher::hand_over(home, &commit(), args)
    {
        return code;
    }
    let Some(config_path) = config::path() else { return usage("mork: no config path: set MORK_CONFIG or HOME") };
    let open_web = args.len() == 1;
    let opts = Options {
        home: home.clone(),
        config_path,
        bin: bin(),
        commit: commit(),
        release_tag: option_env!("MORK_RELEASE_VERSION"),
        dirty: dirty(),
        began,
        reloaded,
        open_web,
    };
    match runtime::run(opts) {
        Ok(code) => code,
        Err(runtime::StartError::AlreadyRunning(why)) if open_web => open_running_dashboard(home, &why),
        Err(runtime::StartError::AlreadyRunning(why) | runtime::StartError::Failed(why)) => {
            eprintln!("mork: {why}");
            1
        }
    }
}

fn open_running_dashboard(home: &Home, why: &str) -> i32 {
    let result = match ctl::dashboard_port(home) {
        Ok(Some(port)) => open_dashboard(home, port),
        Ok(None) => {
            eprintln!("mork: Mork is still starting");
            return 1;
        }
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("mork: {why}. Couldn't open the dashboard: {e}");
            1
        }
    }
}
