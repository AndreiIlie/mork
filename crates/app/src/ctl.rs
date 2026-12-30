// `mork ctl` over a socket: its words are read in `core`, its command sent, its answer printed.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mork_core::ctl::{Pending, Typed, request_line};
use mork_engine::jobs::launch;
use mork_engine::paths::Home;
use mork_types::protocol::HelloLine;
use serde_json::{Value, json};

use crate::{attach, transfer};

const NO_ANSWER: &str = "no answer: the command may or may not have happened; look before sending it again.";

fn agent_socket() -> Option<PathBuf> {
    std::env::var_os("MORK_AGENT_SOCK").filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn socket(home: &Home) -> PathBuf {
    agent_socket().unwrap_or_else(|| home.mork_sock())
}

pub(super) struct Link {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    build: String,
    // From `hello`: inside a wall, the only way to the engine's `builds/` (1.6.4).
    home: Option<PathBuf>,
}

impl Link {
    // The engine runs as another user, so neither can count on reading the other's files.
    fn is_anothers(&self) -> bool {
        agent_socket().is_none()
            && mork_sys::peer_cred(&self.stream).is_ok_and(|engine| engine.uid != mork_sys::effective_uid())
    }
}

fn connect(home: &Home) -> Result<Link, String> {
    online(&socket(home))?.ok_or_else(|| not_running(home))
}

pub(super) fn not_running(home: &Home) -> String {
    format!("no Mork running on {}", home.root().display())
}

fn online(path: &Path) -> Result<Option<Link>, String> {
    use io::ErrorKind::{ConnectionRefused, NotFound};
    match UnixStream::connect(path) {
        Ok(stream) => hello(stream).map(Some),
        Err(e) if matches!(e.kind(), NotFound | ConnectionRefused) => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn hello(stream: UnixStream) -> Result<Link, String> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| format!("couldn't read Mork's hello: {e}"))?;
    if line.is_empty() {
        return Err("Mork sent no hello".to_owned());
    }
    let invalid = || "Mork sent an invalid hello".to_owned();
    let HelloLine { hello } = serde_json::from_str(&line).map_err(|_| invalid())?;
    if hello.build.is_empty() || !line.ends_with('\n') {
        return Err(invalid());
    }
    let home = (!hello.home.is_empty()).then(|| PathBuf::from(hello.home));
    Ok(Link { stream, reader, build: hello.build, home })
}

// The running build lives under the engine home advertised in `hello`. A walled caller has its own HOME (1.6.4).
// Returns only on failure.
fn hand_over(home: &Home, link: &Link, args: &[String]) -> i32 {
    let build = link.build.as_str();
    let engine_home = link.home.clone().map_or_else(|| home.clone(), Home::new);
    let bin = mork_engine::builds::binary(&engine_home, build);
    if !bin.exists() {
        return usage(&format!("Mork runs build {build}, whose binary is missing: {}", bin.display()));
    }
    let err = launch::exec(&bin, args, &[]);
    usage(&format!("couldn't run build {build}: {err}"))
}

/// `mork ctl …`; `args` are everything after `mork`.
pub fn run(home: &Home, own: &str, args: &[String]) -> i32 {
    let asked = match mork_core::ctl::read(args.get(1..).unwrap_or(&[])) {
        Typed::Send(asked) => *asked,
        said => return print(said),
    };
    let sent_as = asked.sent_as.as_deref();
    if let Some(name @ ("watch" | "hook")) = asked.name {
        return watch(home, own, args, &request_line(&asked.cmd, sent_as), name == "hook");
    }
    if asked.cmd.get("wakes").is_some() {
        return wakes(home, own, args, &request_line(&asked.cmd, sent_as));
    }
    let mut link = match connect(home) {
        Ok(l) => l,
        Err(e) => return usage(&e),
    };
    if link.build != own {
        return hand_over(home, &link, args);
    }
    let cmd = match asked.file {
        Some(p) => match text_of(&p).and_then(|text| p.filled(&text, sent_as)) {
            Ok(cmd) => cmd,
            Err(e) => return usage(&e),
        },
        None => asked.cmd,
    };
    let anothers = link.is_anothers();
    if anothers && let Err(status) = transfer::send_images(&mut link, &cmd, sent_as) {
        return status;
    }
    if cmd.get("card.attach").is_some()
        && let Err(status) = attach::send(&mut link, &cmd, sent_as)
    {
        return status;
    }
    let mut answer = exchange(&mut link, &request_line(&cmd, sent_as));
    if anothers && let Some(v) = &mut answer {
        transfer::bring_file(&mut link, &cmd, sent_as, v);
    }
    print_answer(answer)
}

/// Prints words that send nothing; returns their exit code.
pub(super) fn print(said: Typed) -> i32 {
    match said {
        Typed::Print(text) => output_status(write!(io::stdout().lock(), "{text}"), 0),
        Typed::Wrong(line) => usage(&line),
        Typed::Send(_) => 2,
    }
}

// Read only by the running build, after any handover.
fn text_of(p: &Pending) -> Result<String, String> {
    let mut text = String::new();
    let read = if p.path() == "-" {
        io::stdin().read_to_string(&mut text).map(|_| ())
    } else {
        std::fs::read_to_string(p.path()).map(|t| text = t)
    };
    read.map(|()| text).map_err(|e| p.unread(e))
}

pub(super) fn exchange(link: &mut Link, line: &str) -> Option<Value> {
    link.stream.write_all(format!("{line}\n").as_bytes()).ok()?;
    loop {
        let mut l = String::new();
        link.reader.read_line(&mut l).ok()?;
        if !l.ends_with('\n') {
            return None;
        }
        let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
        if v.pointer("/waiting/id") == Some(&json!(1)) {
            if let Some(why) = v.pointer("/waiting/why").and_then(Value::as_str) {
                let _ = writeln!(io::stderr().lock(), "mork ctl: {why}");
            }
            continue;
        }
        // Framing errors (over-limit lines, invalid UTF-8) come back with id 0 (fac-667).
        if v.get("event").is_none() && (v["id"] == 1 || (v["id"] == 0 && v.get("err").is_some())) {
            return Some(v);
        }
    }
}

pub(super) fn print_answer(answer: Option<Value>) -> i32 {
    let Some(v) = answer else {
        let _ = writeln!(io::stderr().lock(), "{NO_ANSWER}");
        return 3;
    };
    if let Some(ok) = v.get("ok") {
        return output_status(writeln!(io::stdout().lock(), "{ok}"), 0);
    }
    output_status(writeln!(io::stdout().lock(), "{}", json!({"err": v["err"]})), 1)
}

pub(super) fn usage(text: &str) -> i32 {
    let _ = writeln!(io::stderr().lock(), "{text}");
    2
}

fn output_status(written: io::Result<()>, status: i32) -> i32 {
    match written {
        Ok(()) => status,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => 0,
        Err(e) => usage(&e.to_string()),
    }
}

// `watch`, and an orchestrator's `hook`: printed as it comes, again after a restart. A hook replaced
// by another stops, and a refused watch or hook too.
fn watch(home: &Home, own: &str, args: &[String], line: &str, hook: bool) -> i32 {
    let mut misses = 0;
    loop {
        let mut link = match connect(home) {
            Ok(l) => l,
            Err(e) => {
                misses += 1;
                if misses > 600 {
                    return usage(&e);
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        misses = 0;
        if link.build != own {
            return hand_over(home, &link, args);
        }
        if link.stream.write_all(format!("{line}\n").as_bytes()).is_err() {
            continue;
        }
        if let Some(status) = stream_answers(&mut link.reader, io::stdout().lock(), hook) {
            return status;
        }
    }
}

fn stream_answers(mut reader: impl BufRead, mut out: impl Write, hook: bool) -> Option<i32> {
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|n| n != 0) {
        let frame: Value = serde_json::from_str(&line).unwrap_or_default();
        // A recovering engine has no subscription to resume on this connection.
        if frame.pointer("/err/code").and_then(Value::as_str) == Some("recovering") {
            std::thread::sleep(Duration::from_millis(200));
            break;
        }
        if let Err(e) = out.write_all(line.as_bytes()).and_then(|()| out.flush()) {
            return Some(output_status(Err(e), 0));
        }
        // A refused watch gets nothing more on its connection: waiting would hang.
        let replaced = hook && frame.pointer("/event/orchestrator").and_then(Value::as_str) == Some("replaced");
        if frame.get("err").is_some() || replaced {
            return Some(i32::from(frame.get("err").is_some()));
        }
        line.clear();
    }
    None
}

fn wakes(home: &Home, own: &str, args: &[String], line: &str) -> i32 {
    loop {
        if let Ok(mut link) = connect(home) {
            if link.build != own {
                return hand_over(home, &link, args);
            }
            match exchange(&mut link, line) {
                Some(v) if v.get("ok").is_some() => return print_wakes(&v["ok"]),
                Some(v) if v.pointer("/err/code").is_some_and(|code| code != "recovering") => {
                    if v["err"]["code"] == "replaced" {
                        let message = v["err"]["message"].as_str().unwrap_or("the `wakes` request was replaced");
                        let _ = writeln!(io::stderr().lock(), "{message}");
                    } else {
                        return output_status(writeln!(io::stdout().lock(), "{}", json!({"err": v["err"]})), 1);
                    }
                    return 1;
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn print_wakes(ok: &Value) -> i32 {
    let entries = ok.get("wakes").and_then(Value::as_array);
    let Some(entries) = entries.and_then(|a| a.iter().map(Value::as_str).collect::<Option<Vec<_>>>()) else {
        return usage("Mork sent an invalid `wakes` answer");
    };
    let mut out = std::io::stdout().lock();
    let written = entries.into_iter().try_for_each(|entry| writeln!(out, "{entry}")).and_then(|()| out.flush());
    output_status(written, 0)
}

/// One command to the engine. `Ok(None)` means the socket had no listener.
pub fn request(home: &Home, cmd: &Value) -> Result<Option<Value>, String> {
    online(&socket(home))?.map(|link| request_link(link, cmd)).transpose()
}

/// The bound dashboard port, or `None` when the operator socket has no listener.
pub(super) fn dashboard_port(home: &Home) -> Result<Option<u16>, String> {
    let Some(link) = online(&home.mork_sock())? else { return Ok(None) };
    let answer = request_link(link, &json!({"status": {}}))?;
    let web = &answer["status"]["web"];
    if let Some(why) = web["unavailable"].as_str() {
        return Err(why.to_owned());
    }
    let port = web["port"]
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .filter(|&p| p != 0)
        .ok_or_else(|| "the running engine did not report a web port".to_owned())?;
    Ok(Some(port))
}

/// `mork web` on another account's Mork: its keyed link, the key asked of the running engine.
pub(super) fn anothers_web(home: &Home, own: &str) -> Result<String, i32> {
    let failed = |e: String| usage(&format!("mork web: {e}"));
    let link = online(&home.mork_sock()).and_then(|l| l.ok_or_else(|| not_running(home))).map_err(failed)?;
    if link.build != own {
        return Err(hand_over(home, &link, &["web".to_owned()]));
    }
    let answer = request_link(link, &json!({"web.key": {}})).map_err(failed)?;
    let key = answer["web.key"]["key"].as_str().ok_or_else(|| failed("Mork sent no key".to_owned()))?;
    let port = dashboard_port(home).and_then(|p| p.ok_or_else(|| not_running(home))).map_err(failed)?;
    Ok(mork_engine::web::key::link(port, key))
}

fn request_link(mut link: Link, cmd: &Value) -> Result<Value, String> {
    let line = json!({"id": 1, "cmd": cmd}).to_string();
    let v = exchange(&mut link, &line).ok_or_else(|| NO_ANSWER.to_owned())?;
    match v.get("ok") {
        Some(ok) => Ok(ok.clone()),
        None => Err(v["err"]["message"].as_str().unwrap_or("refused").to_owned()),
    }
}
