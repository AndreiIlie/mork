//! Trusted-operator `mork container` subcommands (`attach` and `smoke`), refused inside walls.

use std::io::{self, Read, Write};
use std::time::Duration;

use mork_engine::jobs::docker_attach::{
    AttachEnd, AttachEvent, AttachOptions, AttachSession, AttachWriter, DEFAULT_SMOKE_IMAGE, DockerClient, GapReason,
    StreamKind, run_smoke,
};
use serde_json::{Value, json};

const SIGNAL_POLL: Duration = Duration::from_millis(100);

#[derive(Debug, PartialEq, Eq)]
struct AttachArgs {
    container: String,
    logs: bool,
    since: Option<String>,
    json: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct SmokeArgs {
    image: String,
}

/// Dispatches `mork container attach` and `mork container smoke` outside `with_home`.
pub fn run(rest: &[String]) -> i32 {
    run_checked(crate::local::inside_wall(), rest)
}

fn run_checked(in_wall: bool, rest: &[String]) -> i32 {
    if in_wall {
        eprintln!("mork container is refused inside a wall");
        return 1;
    }
    match rest.first().map(String::as_str) {
        Some("attach") => match parse_attach(&rest[1..]) {
            Ok(args) => run_attach(&args),
            Err(()) => usage(),
        },
        Some("smoke") => match parse_smoke(&rest[1..]) {
            Ok(args) => run_smoke_cmd(&args),
            Err(()) => usage(),
        },
        _ => usage(),
    }
}

fn usage() -> i32 {
    eprintln!("mork container attach <container> [--logs] [--since <ts>] [--json]");
    eprintln!("mork container smoke [--image <local-image>]");
    2
}

fn fail(msg: &str) -> i32 {
    eprintln!("{msg}");
    1
}

fn parse_attach(rest: &[String]) -> Result<AttachArgs, ()> {
    let mut container = None;
    let mut logs = false;
    let mut since = None;
    let mut json = false;
    let mut args = rest.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--logs" => logs = true,
            "--json" => json = true,
            "--since" => {
                let value = args.next().filter(|v| !v.is_empty() && !v.starts_with('-')).ok_or(())?;
                if since.replace(value.to_owned()).is_some() {
                    return Err(());
                }
                logs = true;
            }
            pos if !pos.is_empty() && !pos.starts_with('-') && container.is_none() => {
                container = Some(pos.to_owned());
            }
            _ => return Err(()),
        }
    }
    Ok(AttachArgs { container: container.ok_or(())?, logs, since, json })
}

fn parse_smoke(rest: &[String]) -> Result<SmokeArgs, ()> {
    let mut image = None;
    let mut args = rest.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--image" => {
                let value = args.next().filter(|v| !v.is_empty() && !v.starts_with('-')).ok_or(())?;
                if image.replace(value.to_owned()).is_some() {
                    return Err(());
                }
            }
            _ => return Err(()),
        }
    }
    Ok(SmokeArgs { image: image.unwrap_or_else(|| DEFAULT_SMOKE_IMAGE.to_owned()) })
}

fn run_attach(args: &AttachArgs) -> i32 {
    if let Err(e) = mork_sys::install_term_flag() {
        return fail(&format!("mork container attach: cannot install signal handler: {e}"));
    }
    let client = match DockerClient::connect_local() {
        Ok(c) => c,
        Err(e) => return fail(&format!("mork container attach: {e}")),
    };
    let opts = AttachOptions { fetch_retained: args.logs, since: args.since.clone() };
    let session = match AttachSession::open(&client, &args.container, &opts) {
        Ok(s) => s,
        Err(e) => return fail(&format!("mork container attach: {e}")),
    };
    let (writer, mut reader) = session.split();
    forward_stdin_to_container(writer);

    let mut printer = EventPrinter::new(args.json);
    loop {
        match reader.next_event_polling(SIGNAL_POLL, mork_sys::term_requested) {
            Ok(Some(ev)) => {
                if let Err(e) = printer.write_event(&ev) {
                    return fail(&format!("mork container attach: {e}"));
                }
            }
            Ok(None) => break,
            Err(e) => return fail(&format!("mork container attach: {e}")),
        }
    }
    finish_attach(&client, &args.container, reader.end(), args.json)
}

// Host stdin EOF stops writing without closing the attach socket so final live output drains cleanly.
fn forward_stdin_to_container(mut writer: AttachWriter) {
    std::thread::spawn(move || {
        let mut stdin = io::stdin();
        let mut buf = [0u8; 4096];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if writer.write_stdin(&buf[..n]).is_err() || writer.flush().is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    });
}

fn finish_attach(client: &DockerClient, container: &str, end: AttachEnd, json_mode: bool) -> i32 {
    if end == AttachEnd::Detached {
        if json_mode {
            println!("{}", json!({"kind": "detached"}));
        } else {
            eprintln!("[mork container] detached; container left running with stdin open");
        }
        return 0;
    }
    match client.wait_exit(container) {
        Ok(exit) => {
            if json_mode {
                println!(
                    "{}",
                    json!({
                        "kind": "exit",
                        "status_code": exit.status_code,
                        "oom_killed": exit.oom_killed,
                        "error": exit.error,
                    })
                );
            }
            exit_code_from_status(exit.status_code)
        }
        Err(e) => fail(&format!("mork container attach: cannot read container exit status: {e}")),
    }
}

fn run_smoke_cmd(args: &SmokeArgs) -> i32 {
    let client = match DockerClient::connect_local() {
        Ok(c) => c,
        Err(e) => return fail(&format!("mork container smoke: {e}")),
    };
    match run_smoke(&client, &args.image) {
        Ok(report) => {
            println!("container_id={}", report.container_id);
            println!("image={}", report.image);
            println!("api={}", if report.api_prefix.is_empty() { "unversioned" } else { &report.api_prefix });
            println!("exit_code={}", report.exit_code);
            println!("retained_gap_recovered={}", report.retained_gap_recovered);
            println!("cleaned_up=true");
            0
        }
        Err(e) => fail(&format!("mork container smoke: {e}")),
    }
}

struct EventPrinter {
    json: bool,
    saw_retained: bool,
}

impl EventPrinter {
    fn new(json: bool) -> Self {
        Self { json, saw_retained: false }
    }

    fn write_event(&mut self, event: &AttachEvent) -> io::Result<()> {
        if self.json {
            let mut out = io::stdout().lock();
            writeln!(out, "{}", format_json_event(event))?;
            return out.flush();
        }
        match event {
            AttachEvent::Retained { stream, data } => {
                if !self.saw_retained {
                    self.saw_retained = true;
                    let mut err = io::stderr().lock();
                    writeln!(err, "[mork container] --- retained logs (best-effort) ---")?;
                    err.flush()?;
                }
                write_stream(*stream, data)
            }
            AttachEvent::Gap { reason, detail } => write_gap(*reason, detail),
            AttachEvent::Live { stream, data } => write_stream(*stream, data),
        }
    }
}

fn write_stream(stream: StreamKind, data: &[u8]) -> io::Result<()> {
    match stream {
        StreamKind::Stdout => {
            let mut out = io::stdout().lock();
            out.write_all(data)?;
            out.flush()
        }
        StreamKind::Stderr => {
            let mut err = io::stderr().lock();
            err.write_all(data)?;
            err.flush()
        }
    }
}

fn write_gap(reason: GapReason, detail: &str) -> io::Result<()> {
    let mut err = io::stderr().lock();
    writeln!(err, "[mork container] --- gap ({}): {detail} ---", reason.as_str())?;
    err.flush()
}

fn format_json_event(event: &AttachEvent) -> Value {
    match event {
        AttachEvent::Retained { stream, data } => json_payload("retained", *stream, data),
        AttachEvent::Live { stream, data } => json_payload("live", *stream, data),
        AttachEvent::Gap { reason, detail } => json!({
            "kind": "gap",
            "reason": reason.as_str(),
            "detail": detail,
        }),
    }
}

fn json_payload(kind: &str, stream: StreamKind, data: &[u8]) -> Value {
    match std::str::from_utf8(data) {
        Ok(text) => json!({ "kind": kind, "stream": stream.as_str(), "text": text }),
        Err(_) => json!({
            "kind": kind,
            "stream": stream.as_str(),
            "text": String::from_utf8_lossy(data),
            "hex": hex_encode(data),
        }),
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn exit_code_from_status(code: i64) -> i32 {
    if code == 0 {
        0
    } else if (1..=255).contains(&code) {
        code as i32
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_s(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_attach_and_smoke_arguments_strictly() {
        assert_eq!(
            parse_attach(&vec_s(&["cid123"])).unwrap(),
            AttachArgs { container: "cid123".into(), logs: false, since: None, json: false }
        );
        assert_eq!(
            parse_attach(&vec_s(&["cid123", "--since", "1700000000", "--json"])).unwrap(),
            AttachArgs { container: "cid123".into(), logs: true, since: Some("1700000000".into()), json: true }
        );
        assert!(parse_attach(&vec_s(&[])).is_err());
        assert!(parse_attach(&vec_s(&["cid123", "--unknown"])).is_err());
        assert!(parse_attach(&vec_s(&["cid123", "--since"])).is_err());
        assert!(parse_attach(&vec_s(&["cid123", "extra"])).is_err());
        assert!(parse_attach(&vec_s(&["cid123", "--since", "1", "--since", "2"])).is_err());

        assert_eq!(parse_smoke(&vec_s(&[])).unwrap(), SmokeArgs { image: DEFAULT_SMOKE_IMAGE.into() });
        assert_eq!(
            parse_smoke(&vec_s(&["--image", "alpine:3.20"])).unwrap(),
            SmokeArgs { image: "alpine:3.20".into() }
        );
        assert!(parse_smoke(&vec_s(&["--image"])).is_err());
        assert!(parse_smoke(&vec_s(&["--image", "a", "--image", "b"])).is_err());
        assert!(parse_smoke(&vec_s(&["extra"])).is_err());
    }

    #[test]
    fn formats_json_events_and_maps_exit_codes() {
        let live = format_json_event(&AttachEvent::Live { stream: StreamKind::Stdout, data: b"hi\n".to_vec() });
        assert_eq!(live, json!({"kind": "live", "stream": "stdout", "text": "hi\n"}));

        let bin = format_json_event(&AttachEvent::Retained { stream: StreamKind::Stderr, data: vec![0xff, 0x0a] });
        assert_eq!(bin["kind"], "retained");
        assert_eq!(bin["stream"], "stderr");
        assert_eq!(bin["hex"], "ff0a");

        let gap = format_json_event(&AttachEvent::Gap { reason: GapReason::LiveOnly, detail: "missed".into() });
        assert_eq!(gap, json!({"kind": "gap", "reason": "live_only", "detail": "missed"}));

        assert_eq!(exit_code_from_status(0), 0);
        assert_eq!(exit_code_from_status(42), 42);
        assert_eq!(exit_code_from_status(255), 255);
        assert_eq!(exit_code_from_status(-1), 1);
        assert_eq!(exit_code_from_status(300), 1);
    }

    #[test]
    fn refuses_inside_wall_and_generic_create_or_rm_subcommands() {
        assert_eq!(run_checked(true, &vec_s(&["smoke"])), 1);
        assert_eq!(run_checked(true, &vec_s(&["attach", "cid"])), 1);
        assert_eq!(run_checked(false, &vec_s(&[])), 2);
        assert_eq!(run_checked(false, &vec_s(&["create", "alpine"])), 2);
        assert_eq!(run_checked(false, &vec_s(&["rm", "cid"])), 2);
    }
}
