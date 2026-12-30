// These work whether or not Mork is running.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::time::Duration;

use mork_engine::access::Access;
use mork_engine::jobs::context::Context;
use mork_engine::jobs::{folder, launch};
use mork_engine::paths::Home;
use mork_engine::store::{self, Store};
use mork_engine::{builds, clock, config, doctor, settings};
use serde_json::{Value, json};

use crate::cli::{bin, commit, dirty};
use crate::ctl;

pub(crate) fn fail(e: &(impl std::fmt::Display + ?Sized)) -> i32 {
    eprintln!("{e}");
    1
}

/// A running build's reload preflight of this one: the startup config is valid, and the state
/// holds no work that must drain before upgrade (`store::drain::blocking`).
pub fn check_config() -> i32 {
    let Some(path) = config::path() else { return fail("mork: no config path: set MORK_CONFIG or HOME") };
    if let Err(e) = config::read(&path) {
        return fail(&e);
    }
    let Some(home) = Home::from_env() else { return 0 };
    if let Err(e) = Access::from_env(&home, &bin()) {
        return fail(&e);
    }
    match store::drain::undrained(&home.state_db()) {
        Ok(None) => 0,
        Ok(Some((found, what))) => fail(&builds::live_reason(&home, &commit(), found, &what)),
        Err(e) => fail(&e.to_string()),
    }
}

/// `mork version [--json]`: its commit, and its manifest (1.8.2).
pub fn version(rest: &[String]) -> i32 {
    let v = json!({
        "commit": commit(),
        "dirty": dirty(),
        "state_oldest": store::schema::OLDEST,
        "state_newest": store::schema::NEWEST,
        "protocol": mork_types::protocol::PROTOCOL,
        "job_formats": mork_types::job::JOB_FORMATS,
        "relay_protocols": mork_types::relay::PROTOCOLS,
        "mini_protocols": mork_types::mini::PROTOCOLS,
        "reply_schemas": [mork_types::reply::SCHEMA_VERSION],
        "home": Home::from_env().map(|h| h.root().display().to_string()),
        "config": config::path().map(|p| p.display().to_string()),
    });
    if rest.iter().any(|a| a == "--json") {
        println!("{v}");
    } else {
        println!("mork {}{}", commit(), if dirty() { " (dirty)" } else { "" });
    }
    0
}

pub(crate) fn context(home: &Home) -> Result<Context, String> {
    let telemetry =
        std::env::var_os("HOME").map(|h| settings::read_telemetry(std::path::Path::new(&h))).unwrap_or_default();
    context_with(home, telemetry)
}

/// A context whose jobs get `telemetry` in their environment: the operator's own holds a credential.
pub(crate) fn context_with(home: &Home, telemetry: BTreeMap<String, String>) -> Result<Context, String> {
    let path = config::path().ok_or("no config path")?;
    let config = config::read(&path)?;
    Ok(Context::new(home.clone(), config, bin(), telemetry))
}

/// `mork build <commit>` (1.8.3): through the engine when one runs, else here, recording
/// nothing in the state.
pub fn build(home: &Home, rest: &[String]) -> i32 {
    let Some(commit) = rest.first() else { return fail("mork build <commit>") };
    match ctl::request(home, &json!({"build": {"commit": commit}})) {
        Ok(Some(ok)) => return wait_for_build(home, &ok),
        Err(e) => return fail(&e),
        Ok(None) if home.is_anothers() => return fail(&ctl::not_running(home)),
        Ok(None) => {}
    }
    let ctx = match context(home) {
        Ok(c) => c,
        Err(e) => return fail(&e),
    };
    for d in [home.jobs(), home.builds(), home.build_home(), home.run_dir()] {
        let _ = std::fs::create_dir_all(d);
    }
    let spec = match builds::prepare(&ctx, commit, clock::now_ms()) {
        Ok(s) => s,
        Err(e) => return fail(&e),
    };
    let dir = match folder::write(&home.jobs(), &folder::NewFolder { spec: &spec, stdin: b"", io_files: &[] }) {
        Ok(d) => d,
        Err(e) => return fail(&e.to_string()),
    };
    if let Err(e) = launch::start_supervisor(&bin(), &dir.dir, home.root()) {
        return fail(&e.to_string());
    }
    while !dir.exit_path().exists() || dir.lock_held() {
        clock::sleep(Duration::from_millis(100));
    }
    let exit = dir.exit().ok().flatten();
    let err = std::fs::read_to_string(dir.err()).unwrap_or_default();
    let result = builds::finish(home, &spec, exit.is_some_and(|e| e.code == Some(0)), &err);
    for words in builds::contained::remove(&[builds::contained::folder_of(home, spec.id.as_str())]) {
        eprintln!("{words}");
    }
    let _ = std::fs::remove_dir_all(&dir.dir);
    match result {
        Ok(()) => 0,
        Err(e) => fail(&format!("the build failed: {e}")),
    }
}

fn wait_for_build(home: &Home, ok: &Value) -> i32 {
    let job = ok["build"]["job"].as_str().unwrap_or_default();
    loop {
        let Ok(Some(st)) = ctl::request(home, &json!({"status": {"jobs": true, "all": true}})) else {
            return fail("Mork went away");
        };
        let settled =
            st["status"]["jobs"].as_array().into_iter().flatten().find(|j| j["id"] == job && j["settled"] == true);
        if let Some(record) = settled {
            return match record["outcome"].as_str() {
                Some("applied") => 0,
                Some("failed" | "cut" | "stopped") => fail("the build failed; see main"),
                _ => fail("the build job's outcome could not be determined"),
            };
        }
        clock::sleep(Duration::from_millis(200));
    }
}

/// `mork pin <commit>`: through the engine, or, with none running, after the checks a
/// reload makes, written here.
pub fn pin(home: &Home, rest: &[String]) -> i32 {
    let Some(commit) = rest.first() else { return fail("mork pin <commit>") };
    match ctl::request(home, &json!({"pin": {"commit": commit}})) {
        Ok(Some(ok)) => {
            println!("{ok}");
            return 0;
        }
        Err(e) => return fail(&e),
        Ok(None) if home.is_anothers() => return fail(&ctl::not_running(home)),
        Ok(None) => {}
    }
    let ctx = match context(home) {
        Ok(c) => c,
        Err(e) => return fail(&e),
    };
    let (version, unsettled) = match state_for_checks(home) {
        Ok(v) => v,
        Err(e) => return fail(&e),
    };
    let checked = builds::check_target(home, &ctx.config, commit, version, &unsettled, false);
    match checked.and_then(|full| {
        builds::write_pin(home, &full, "operator")
            .map(|()| full)
            .map_err(|source| builds::BuildError::Io { what: "the pin".into(), source })
    }) {
        Ok(full) => {
            println!("{}", json!({"pin": {"commit": full}}));
            0
        }
        Err(e) => fail(&e),
    }
}

// Read-only; a home with no state yet is an empty one at the oldest version (M1 self-review, 2).
fn state_for_checks(home: &Home) -> Result<(u32, mork_core::maintenance::reload::Unsettled), String> {
    if !home.state_db().exists() {
        return Ok((store::schema::OLDEST, mork_core::maintenance::reload::Unsettled::default()));
    }
    let store = Store::open_read_only(&home.state_db()).map_err(|e| e.to_string())?;
    let state = store.load().map_err(|e| e.to_string())?;
    Ok((store.version, builds::unsettled(&state)))
}

/// `mork status`: one line per live card. Reads the state file when the socket has no listener.
pub fn status(home: &Home) -> i32 {
    match ctl::request(home, &json!({"status": {}})) {
        Ok(Some(ok)) => {
            for l in ok["status"]["lines"].as_array().into_iter().flatten() {
                println!("{}", l.as_str().unwrap_or_default());
            }
            0
        }
        Err(e) => fail(&e),
        Ok(None) if home.is_anothers() => fail(&ctl::not_running(home)),
        Ok(None) if !home.state_db().exists() => 0,
        Ok(None) => match Store::open_read_only(&home.state_db()).and_then(|s| s.load()) {
            Ok(state) => {
                for l in mork_core::views::status::status_lines(&state) {
                    println!("{l}");
                }
                0
            }
            Err(e) => fail(&e.to_string()),
        },
    }
}

/// `mork doctor` (1.9): one line per finding; exit 1 with findings.
pub fn doctor(home: &Home) -> i32 {
    let mut found = Vec::new();
    let (jobs, state) = match ctl::request(home, &json!({"status": {"jobs": true, "all": true}})) {
        Ok(Some(ok)) => {
            let mut seen: doctor::JobsSeen = ok["status"]["jobs"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|j| {
                    (
                        j["id"].as_str().unwrap_or_default().to_owned(),
                        j["settled_ms"].as_i64().filter(|_| j["settled"] == true),
                    )
                })
                .collect();
            // Online, `status` names only the jobs still of use; the state names every one (M5.30).
            let store = Store::open_read_only(&home.state_db()).inspect_err(|e| found.push(e.to_string())).ok();
            let state = store.as_ref().and_then(|s| doctor::read_state(home, s, &mut found));
            for (id, settled) in store.as_ref().and_then(doctor::every_job).unwrap_or_default() {
                seen.entry(id).or_insert(settled);
            }
            (Some(seen), state)
        }
        _ => doctor::from_file(home, &mut found),
    };
    found.extend(doctor::findings(home, jobs.as_ref(), state.as_ref(), clock::now_ms(), &std::env::temp_dir()));
    for f in &found {
        println!("{f}");
    }
    i32::from(!found.is_empty())
}

/// Installs the desktop entry through the terminal shortcut, or updates just the shortcut with `--path`.
pub fn install(rest: &[String]) -> i32 {
    let Some(home) = std::env::var_os("HOME") else { return fail("no HOME") };
    if rest.iter().any(|a| a == "--path") {
        return match builds::link_path(Path::new(&home), &bin()) {
            Ok(link) => {
                println!("{} → {}", link.display(), bin().display());
                0
            }
            Err(why) => fail(&why),
        };
    }
    install_desktop(Path::new(&home)).map_or_else(|e| fail(&e), |()| 0)
}

fn install_desktop(home: &Path) -> io::Result<()> {
    let home = std::path::absolute(home)?;
    let shortcut = builds::ensure_shortcut(&home, &std::env::current_exe()?)?;
    let exec = desktop_exec(&shortcut)?;
    let dir = home.join(".local/share/applications");
    let entry =
        format!("[Desktop Entry]\nType=Application\nName=Mork\nExec={exec}\nTerminal=false\nCategories=Development;\n");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("mork.desktop"), entry)
}

fn desktop_exec(path: &Path) -> io::Result<String> {
    let invalid = || io::Error::other(format!("cannot use {} as a desktop entry executable", path.display()));
    let mut exec = String::from("\"");
    // Desktop entry value escapes are decoded before the Exec argument is unquoted.
    for ch in path.to_str().ok_or_else(invalid)?.chars() {
        match ch {
            '\\' => exec.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                exec.push_str(r"\\");
                exec.push(ch);
            }
            '%' => exec.push_str("%%"),
            '\n' => exec.push_str(r"\n"),
            '\r' => exec.push_str(r"\r"),
            '\t' => exec.push_str(r"\t"),
            '=' => return Err(invalid()),
            ch if ch.is_control() => return Err(invalid()),
            ch => exec.push(ch),
        }
    }
    exec.push('"');
    Ok(exec)
}

/// `mork web` (fac-671): prints the local web bridge's keyed link; refused inside walls.
pub fn web(home: &Home) -> i32 {
    if inside_wall() {
        return fail("mork web is refused inside a wall");
    }
    if home.is_anothers() {
        return ctl::anothers_web(home, &commit()).map_or_else(
            |code| code,
            |link| {
                println!("{link}");
                0
            },
        );
    }
    let port = match web_port(home) {
        Ok(port) => port,
        Err(e) => return fail(&format!("mork web: {e}")),
    };
    let key_path = home.web_key();
    let key = match mork_engine::web::key::read(&key_path) {
        Ok(k) => k,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return fail("mork web: web.key does not exist yet (the bridge has not started)");
        }
        Err(e) => return fail(&format!("mork web: {}: {e}", key_path.display())),
    };
    println!("{}", mork_engine::web::key::link(port, &key));
    0
}

fn web_port(home: &Home) -> Result<u16, String> {
    if let Some(port) = ctl::dashboard_port(home)? {
        return Ok(port);
    }
    match std::fs::File::open(home.app_lock()) {
        Ok(lock) => {
            if !mork_sys::lock_is_free(&lock).map_err(|e| e.to_string())? {
                return Err("Mork is still starting".into());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let path = config::path().ok_or("no config path: set MORK_CONFIG or HOME")?;
    match config::read(&path)?.mork.web_port {
        None => Err("[mork] web_port is not set in mork.toml".into()),
        Some(0) => Err("web_port = 0 uses an ephemeral port; start Mork to get its bound port".into()),
        Some(port) => Ok(port),
    }
}

pub(crate) fn inside_wall() -> bool {
    ["MORK_JOB", "MORK_AGENT_SOCK"].iter().any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
}

pub fn init(home: &Home, rest: &[String]) -> i32 {
    use mork_engine::init::{Options, register};
    if inside_wall() {
        return fail("mork init is refused inside a wall");
    }
    let mut opts = Options::default();
    let mut args = rest.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let field = match arg {
            "--name" => &mut opts.name,
            "--prefix" => &mut opts.prefix,
            "--test" => &mut opts.test,
            "--image" => &mut opts.image,
            repo if !repo.starts_with('-') && opts.repo.is_none() => {
                opts.repo = Some(repo);
                continue;
            }
            _ => return init_usage(),
        };
        let Some(value) = args.next().filter(|v| !v.starts_with("--")) else { return init_usage() };
        if field.replace(value).is_some() {
            return init_usage();
        }
    }
    match register(home, &opts, &bin()) {
        Ok(message) => {
            println!("{message}");
            0
        }
        Err(error) => fail(&format!("mork init: {}", error.lines().collect::<Vec<_>>().join(" "))),
    }
}

fn init_usage() -> i32 {
    eprintln!("mork init [<repo>] --image <image> [--name <project>] [--prefix <letters>] [--test <command>]");
    eprintln!("New registrations require --image (never pulled or checked against Docker); reruns omit or ignore it.");
    eprintln!("Container seats run Claude, Codex, agy or Vibe, signed in on the host and present in the image.");
    2
}

/// `mork image build <recipe>`: builds a local Docker agent image from a standalone trusted recipe.
pub fn image(rest: &[String]) -> i32 {
    if inside_wall() {
        return fail("mork image is refused inside a wall");
    }
    let Some(sub) = rest.first().map(String::as_str) else {
        return image_usage();
    };
    if sub != "build" || rest.len() != 2 || rest[1].is_empty() || rest[1].starts_with('-') {
        return image_usage();
    }
    match mork_engine::images::build(Path::new(&rest[1])) {
        Ok(built) => {
            eprintln!("mork image build: tagged {}", built.tag);
            println!("{}", built.image_id);
            0
        }
        Err(error) => fail(&format!("mork image build: {error}")),
    }
}

fn image_usage() -> i32 {
    eprintln!("mork image build <recipe>");
    2
}
