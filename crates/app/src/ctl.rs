// Subcommands and options come from the catalog, so the sockets, the window and the command line
// can't drift (1.7.1).

mod task_file;

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mork_core::maintenance::manuals;
use mork_engine::jobs::launch;
use mork_engine::paths::Home;
use mork_types::catalog::{CATALOG, CommandSpec, signature};
use mork_types::protocol::HelloLine;
use serde_json::{Value, json};

const NO_ANSWER: &str = "no answer: the command may or may not have happened; look before sending it again.";

fn socket(home: &Home) -> PathBuf {
    std::env::var_os("MORK_AGENT_SOCK").filter(|v| !v.is_empty()).map_or_else(|| home.mork_sock(), PathBuf::from)
}

struct Link {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    build: String,
    // From `hello`: inside a wall, the only way to the engine's `builds/` (1.6.4).
    home: Option<PathBuf>,
}

fn connect(home: &Home) -> Result<Link, String> {
    online(&socket(home))?.ok_or_else(|| format!("no Mork running on {}", home.root().display()))
}

fn online(path: &Path) -> Result<Option<Link>, String> {
    use io::ErrorKind::{ConnectionRefused, NotFound};
    match UnixStream::connect(path) {
        Ok(stream) => hello(stream).map(Some),
        Err(e) if matches!(e.kind(), NotFound | ConnectionRefused) => Ok(None),
        Err(e) => Err(e.to_string()),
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
    let rest = args.get(1..).unwrap_or(&[]);
    // `--as orchestrator:<project>`: the command counts as that project's orchestrator's, never the operator's (fac-244).
    let (sent_as, rest) = match rest {
        [flag, who, tail @ ..] if flag == "--as" => (Some(who.as_str()), tail),
        [flag] if flag == "--as" => return usage("mork ctl --as orchestrator:<project> <command>"),
        _ => (None, rest),
    };
    let mut file = None;
    let cmd = match rest.first().map(String::as_str) {
        Some("--json") => match rest.get(1).map(|t| serde_json::from_str::<Value>(t)) {
            Some(Ok(v)) => v,
            _ => return usage("mork ctl --json '<command>'"),
        },
        None | Some("--help" | "help") => return commands(),
        Some("search") => {
            return output_status(search(&rest[1..], io::stdout().lock()), 0);
        }
        Some(name @ ("watch" | "hook")) if !rest.iter().any(|a| a == "--help") => {
            let spec = CATALOG.iter().find(|c| c.name == name);
            return match spec.map(|s| mork_types::words::command(s, &rest[1..])) {
                Some(Ok(cmd)) => watch(home, own, args, &request_line(&cmd, sent_as), name == "hook"),
                Some(Err(e)) => usage(&e),
                None => usage(&format!("mork ctl: unknown command `{name}`")),
            };
        }
        Some("door") if rest.iter().any(|a| a == "--help") => match door_help(&rest[1..]) {
            Some(v) => v,
            None => return output_status(write!(io::stdout().lock(), "{}", mork_types::door::help()), 0),
        },
        Some(name) => match CATALOG.iter().find(|c| c.name == name && (!c.faults_only || name == "debug.sleep")) {
            Some(spec) if rest.iter().any(|a| a == "--help") => return help(spec),
            Some(spec) => match words(spec, &rest[1..]) {
                Ok((v, pending)) => {
                    file = pending;
                    v
                }
                Err(e) => return usage(&e),
            },
            None => return usage(&format!("mork ctl: unknown command `{name}`")),
        },
    };
    if cmd.get("wakes").is_some() {
        return wakes(home, own, args, &request_line(&cmd, sent_as));
    }
    let mut link = match connect(home) {
        Ok(l) => l,
        Err(e) => return usage(&e),
    };
    if link.build != own {
        return hand_over(home, &link, args);
    }
    let line = match file {
        Some(p) => match p.read().and_then(|text| p.line(&text, sent_as)) {
            Ok(l) => l,
            Err(e) => return usage(&e),
        },
        None => request_line(&cmd, sent_as),
    };
    send(&mut link, &line)
}

fn words(spec: &'static CommandSpec, args: &[String]) -> Result<(Value, Option<task_file::Pending>), String> {
    if let Some(p) = task_file::prepare(spec, args)? {
        return Ok((Value::Null, Some(p)));
    }
    mork_types::words::command(spec, args).map(|v| (v, None))
}

fn request_line(cmd: &Value, sent_as: Option<&str>) -> String {
    let mut req = json!({"id": 1, "cmd": cmd});
    if let Some(who) = sent_as {
        req["as"] = json!(who);
    }
    req.to_string()
}

fn exchange(link: &mut Link, line: &str) -> Option<Value> {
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

fn send(link: &mut Link, line: &str) -> i32 {
    let Some(v) = exchange(link, line) else {
        let _ = writeln!(io::stderr().lock(), "{NO_ANSWER}");
        return 3;
    };
    if let Some(ok) = v.get("ok") {
        return output_status(writeln!(io::stdout().lock(), "{ok}"), 0);
    }
    output_status(writeln!(io::stdout().lock(), "{}", json!({"err": v["err"]})), 1)
}

fn usage(text: &str) -> i32 {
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

// Its signature from the catalog, then its section of the reference (fac-14).
fn help(spec: &CommandSpec) -> i32 {
    let mut out = io::stdout().lock();
    let written = match manuals::command_help(spec.name) {
        Some(text) => write!(out, "{text}"),
        None => writeln!(out, "{}", signature(spec)),
    };
    output_status(written, 0)
}

fn search(args: &[String], mut out: impl Write) -> std::io::Result<()> {
    if args.iter().any(|a| a == "--help") {
        return write!(out, "{}", manuals::command_help("search").unwrap_or_default());
    }
    let query = args.iter().filter(|a| *a != "--json").map(String::as_str).collect::<Vec<_>>().join(" ");
    if query.trim().is_empty() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, manuals::SEARCH_SIGNATURE));
    }
    let hits = manuals::search(&query);
    if args.iter().any(|a| a == "--json") {
        serde_json::to_writer(&mut out, &hits)?;
        writeln!(out)
    } else {
        for hit in hits {
            writeln!(out, "{}\n  {}", hit.signature, hit.snippet)?;
        }
        Ok(())
    }
}

// A build without `faults` lists none of the faults-only commands.
fn commands() -> i32 {
    output_status(write_commands(io::stdout().lock()), 0)
}

fn write_commands(mut out: impl Write) -> io::Result<()> {
    writeln!(
        out,
        "Every command: its required fields in order, then its optional ones as --<field>; boolean flags take no value; list fields accept comma-separated items or a JSON array of strings in one quoted argument, preserving commas inside items. `mork ctl --json '<command>'` sends one exactly as written; `mork ctl <command> --help` gives its reference."
    )?;
    for spec in CATALOG.iter().filter(|c| mork_engine::faults::TEST_SETTINGS || !c.faults_only) {
        writeln!(out, "{}", signature(spec))?;
    }
    writeln!(out, "{}", manuals::SEARCH_SIGNATURE)
}

// A target's description is the engine's: `targets.toml` is in no wall.
fn door_help(args: &[String]) -> Option<Value> {
    let target = args.iter().position(|a| a == "--target").and_then(|i| args.get(i + 1));
    target.map(|t| json!({"door.help": {"target": t}}))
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

fn request_link(mut link: Link, cmd: &Value) -> Result<Value, String> {
    let line = json!({"id": 1, "cmd": cmd}).to_string();
    let v = exchange(&mut link, &line).ok_or_else(|| NO_ANSWER.to_owned())?;
    match v.get("ok") {
        Some(ok) => Ok(ok.clone()),
        None => Err(v["err"]["message"].as_str().unwrap_or("refused").to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    use serde_json::{Value, json};

    use super::{Link, exchange, search, stream_answers, words};

    fn search_text(args: &[&str]) -> String {
        let mut output = Vec::new();
        let args: Vec<_> = args.iter().map(|s| s.to_string()).collect();
        search(&args, &mut output).unwrap();
        String::from_utf8(output).unwrap()
    }

    #[test]
    fn search_outputs_the_signature_and_matching_help_in_both_formats() {
        let hits: Vec<Value> = serde_json::from_str(&search_text(&["PAUSE --agent", "--json"])).unwrap();
        let stop = hits.iter().find(|hit| hit["signature"].as_str().unwrap().starts_with("mork ctl stop ")).unwrap();
        assert_eq!(stop["signature"], "mork ctl stop [--card <a string>] [--agent <a string>]");
        assert!(stop["snippet"].as_str().unwrap().contains("its agents pause"));
        let plain: String = hits
            .iter()
            .map(|hit| format!("{}\n  {}\n", hit["signature"].as_str().unwrap(), hit["snippet"].as_str().unwrap()))
            .collect();
        assert_eq!(search_text(&["--agent", "pause"]), plain);
    }

    #[test]
    fn spawn_help_shows_the_two_task_forms_on_its_first_line() {
        let help = mork_core::maintenance::manuals::command_help("spawn").unwrap();
        assert!(help.lines().next().unwrap().contains("(<task: a string> | --task-file <path, or - for stdin>)"));
    }

    #[test]
    fn say_uses_file_text_and_shows_the_agent_kind_requirement() {
        let help = mork_core::maintenance::manuals::command_help("say").unwrap();
        let syntax = help.lines().next().unwrap();
        assert!(syntax.contains("--text-file"));
        assert!(syntax.contains("required for agents"));
        assert!(syntax.contains("--choice <a whole number from 1>"));
        let spec = super::CATALOG.iter().find(|c| c.name == "say").unwrap();
        let args = |tail: &[&str]| {
            ["fac-1", "--to", "foreman", "--kind", "request", "--text-file", "-"]
                .into_iter()
                .chain(tail.iter().copied())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let file = words(spec, &args(&[])).unwrap().1.unwrap();
        let request: Value =
            serde_json::from_str(&file.line("Look at \"this\".\nNext line.\r\n", None).unwrap()).unwrap();
        assert_eq!(
            request["cmd"]["say"],
            json!({"place": "fac-1", "to": "foreman", "kind": "request", "text": "Look at \"this\".\nNext line."})
        );
        assert!(words(spec, &args(&["inline"])).is_err());
        assert!(words(spec, &args(&["--text", "inline"])).is_err());
    }

    #[test]
    fn watch_outputs_id_zero_refusals_and_stops_on_a_closed_pipe() {
        let frame = b"{\"id\":0,\"err\":{\"code\":\"too_large\"}}\n";
        let mut output = Vec::new();
        assert_eq!(stream_answers(&frame[..], &mut output, false), Some(1));
        assert_eq!(output, frame);
        let (output, reader) = UnixStream::pair().unwrap();
        drop(reader);
        assert_eq!(stream_answers(&b"{\"event\":{}}\n"[..], output, false), Some(0));
    }

    #[test]
    fn search_signature_match_uses_summary_and_all_words_are_required() {
        let help = search_text(&["--help"]);
        assert_eq!(search_text(&["merge", "--help", "--json"]), help);
        assert_eq!(search_text(&["--help", "merge"]), help);
        let (signature, body) = help.split_once("\n\n").unwrap();
        let summary = body.lines().next().unwrap();
        assert_eq!(search_text(&["<QUERY>"]), format!("{signature}\n  {summary}\n"));
        assert_eq!(search_text(&["<QUERY>", "absent-string-1234"]), "");
        assert_eq!(search_text(&["<QUERY>", "absent-string-1234", "--json"]), "[]\n");
        assert!(search(&["--json".into()], Vec::new()).is_err());
    }

    #[test]
    fn exchange_returns_id_zero_engine_errors() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let reader = BufReader::new(client.try_clone().unwrap());
        let mut link = Link { stream: client, reader, build: String::new(), home: None };
        let peer = std::thread::spawn(move || {
            let mut req = String::new();
            BufReader::new(&server).read_line(&mut req).unwrap();
            let lines = [
                json!({"event": {"kind": "tick"}}),
                json!({"id": 0, "ok": {}}),
                json!({"id": 0, "err": {"code": "too_large", "message": "the line is over 1 MiB"}}),
            ];
            for line in lines {
                writeln!(server, "{line}").unwrap();
            }
        });
        let answer = exchange(&mut link, r#"{"id":1,"cmd":{"status":{}}}"#).unwrap();
        peer.join().unwrap();
        assert_eq!(answer["id"], 0);
        assert_eq!(answer["err"]["code"], "too_large");
        assert_eq!(answer["err"]["message"], "the line is over 1 MiB");
    }
}
