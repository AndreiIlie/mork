// Deterministic offline tests for the local Docker Engine attach transport and smoke path.
// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use mork_engine::jobs::docker_attach::frame::{StreamKind, encode_frame};
use mork_engine::jobs::docker_attach::smoke::ScopedContainer;
use mork_engine::jobs::docker_attach::{
    AttachEnd, AttachError, AttachEvent, AttachOptions, AttachSession, ContainerCreateConfig, DockerClient, GapReason,
    run_smoke,
};
use serde_json::{Value, json};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

struct MockConfig {
    api_version: Option<String>,
    present_images: BTreeSet<String>,
    chunked_logs: bool,
    logs_unreadable_501: bool,
    coalesce_101_with_startup: bool,
    drip_live_bytes: bool,
    oom_on_exit: bool,
}

impl Default for MockConfig {
    fn default() -> Self {
        let mut present_images = BTreeSet::new();
        present_images.insert("node:24-bookworm-slim".into());
        Self {
            api_version: Some("1.48".into()),
            present_images,
            chunked_logs: true,
            logs_unreadable_501: false,
            coalesce_101_with_startup: true,
            drip_live_bytes: false,
            oom_on_exit: false,
        }
    }
}

struct MockContainer {
    id: String,
    tty: bool,
    open_stdin: bool,
    stdin_once: bool,
    status: String,
    running: bool,
    pid: i64,
    started_at: String,
    restart_count: u64,
    exit_code: i64,
    oom_killed: bool,
    error: String,
    create_payload: Value,
    retained: Vec<(StreamKind, Vec<u8>)>,
    clients: Vec<(u64, UnixStream)>,
    pending_startup: bool,
    removed: bool,
}

impl MockContainer {
    fn new(id: String, tty: bool, open_stdin: bool, stdin_once: bool, create_payload: Value) -> Self {
        Self {
            id,
            tty,
            open_stdin,
            stdin_once,
            status: "created".into(),
            running: false,
            pid: 0,
            started_at: String::new(),
            restart_count: 0,
            exit_code: 0,
            oom_killed: false,
            error: String::new(),
            create_payload,
            retained: Vec::new(),
            clients: Vec::new(),
            pending_startup: false,
            removed: false,
        }
    }
}

struct MockState {
    cfg: MockConfig,
    containers: BTreeMap<String, MockContainer>,
    requests: Vec<String>,
    next_id: u64,
    next_client: u64,
}

struct MockDaemon {
    dir: PathBuf,
    socket: PathBuf,
    state: Arc<(Mutex<MockState>, Condvar)>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockDaemon {
    fn start(cfg: MockConfig) -> Self {
        let n = NEXT_DIR.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("mork-da-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("docker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();

        let state = Arc::new((
            Mutex::new(MockState {
                cfg,
                containers: BTreeMap::new(),
                requests: Vec::new(),
                next_id: 1,
                next_client: 1,
            }),
            Condvar::new(),
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let st_bg = Arc::clone(&state);
        let stop_bg = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let st = Arc::clone(&st_bg);
                        thread::spawn(move || handle_conn(stream, st));
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self { dir, socket, state, stop, handle: Some(handle) }
    }

    fn client(&self) -> DockerClient {
        DockerClient::from_socket(self.socket.clone()).unwrap()
    }

    fn requests(&self) -> Vec<String> {
        self.state.0.lock().unwrap().requests.clone()
    }

    fn insert_container(&self, container: MockContainer) {
        self.state.0.lock().unwrap().containers.insert(container.id.clone(), container);
    }
}

impl Drop for MockDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.socket);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn handle_conn(mut stream: UnixStream, state: Arc<(Mutex<MockState>, Condvar)>) {
    let _ = stream.set_nonblocking(false);
    let Ok((method, target, body)) = read_http_request(&mut stream) else { return };
    state.0.lock().unwrap().requests.push(format!("{method} {target}"));

    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    let stripped = strip_api_version(path);

    if method == "GET" && stripped == "/_ping" {
        let ver = state.0.lock().unwrap().cfg.api_version.clone();
        let mut head = String::from("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n");
        if let Some(v) = ver {
            head.push_str(&format!("API-Version: {v}\r\n"));
        }
        head.push_str("\r\nOK");
        let _ = stream.write_all(head.as_bytes());
        return;
    }

    if method == "GET"
        && let Some(rest) = stripped.strip_prefix("/images/")
        && let Some(encoded) = rest.strip_suffix("/json")
    {
        let image = percent_encoding::percent_decode_str(encoded).decode_utf8_lossy().into_owned();
        let exists = state.0.lock().unwrap().cfg.present_images.contains(&image);
        if exists {
            write_json(&mut stream, 200, &json!({"Id": "sha256:mock"}));
        } else {
            write_json(&mut stream, 404, &json!({"message": format!("No such image: {image}")}));
        }
        return;
    }

    if method == "POST" && stripped == "/containers/create" {
        let payload: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let mut guard = state.0.lock().unwrap();
        let id = format!("mockctr{:04}", guard.next_id);
        guard.next_id += 1;
        let tty = payload["Tty"].as_bool().unwrap_or(false);
        let open_stdin = payload["OpenStdin"].as_bool().unwrap_or(false);
        let stdin_once = payload["StdinOnce"].as_bool().unwrap_or(false);
        guard.containers.insert(id.clone(), MockContainer::new(id.clone(), tty, open_stdin, stdin_once, payload));
        write_json(&mut stream, 201, &json!({"Id": id}));
        return;
    }

    if let Some(rest) = stripped.strip_prefix("/containers/") {
        route_container(&mut stream, &method, rest, query, &state);
        return;
    }

    write_json(&mut stream, 404, &json!({"message": format!("not found: {target}")}));
}

fn route_container(
    stream: &mut UnixStream,
    method: &str,
    rest: &str,
    query: &str,
    state: &Arc<(Mutex<MockState>, Condvar)>,
) {
    let (id, action) = match rest.split_once('/') {
        Some((i, a)) => (i, Some(a)),
        None => (rest, None),
    };
    match (method, action) {
        ("GET", Some("json")) => handle_inspect(stream, id, state),
        ("POST", Some("start")) => handle_start(stream, id, state),
        ("POST", Some("attach")) => handle_attach(stream, id, state),
        ("GET", Some("logs")) => handle_logs(stream, id, state),
        ("POST", Some("wait")) => handle_wait(stream, id, query, state),
        ("DELETE", None) => handle_delete(stream, id, state),
        _ => write_json(stream, 404, &json!({"message": "unknown container endpoint"})),
    }
}

fn handle_inspect(stream: &mut UnixStream, id: &str, state: &Arc<(Mutex<MockState>, Condvar)>) {
    let guard = state.0.lock().unwrap();
    let Some(c) = guard.containers.get(id).filter(|c| !c.removed) else {
        write_json(stream, 404, &json!({"message": format!("No such container: {id}")}));
        return;
    };
    write_json(
        stream,
        200,
        &json!({
            "Id": c.id,
            "RestartCount": c.restart_count,
            "Config": {
                "Tty": c.tty,
                "OpenStdin": c.open_stdin,
                "StdinOnce": c.stdin_once,
            },
            "State": {
                "Status": c.status,
                "Running": c.running,
                "Pid": c.pid,
                "ExitCode": c.exit_code,
                "OOMKilled": c.oom_killed,
                "Error": c.error,
                "StartedAt": c.started_at,
            }
        }),
    );
}

fn handle_start(stream: &mut UnixStream, id: &str, state: &Arc<(Mutex<MockState>, Condvar)>) {
    let mut guard = state.0.lock().unwrap();
    let drip = guard.cfg.drip_live_bytes;
    let Some(c) = guard.containers.get_mut(id).filter(|c| !c.removed) else {
        write_json(stream, 404, &json!({"message": format!("No such container: {id}")}));
        return;
    };
    c.status = "running".into();
    c.running = true;
    c.pid = 4242;
    c.started_at = "2026-12-19T00:00:00Z".into();
    emit_locked(c, StreamKind::Stdout, b"READY:stdout\n", drip);
    emit_locked(c, StreamKind::Stderr, b"READY:stderr\n", drip);
    drop(guard);
    let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
}

fn handle_attach(stream: &mut UnixStream, id: &str, state: &Arc<(Mutex<MockState>, Condvar)>) {
    let (client_id, writer_clone, coalesce_frame, already_exited) = {
        let mut guard = state.0.lock().unwrap();
        let coalesce = guard.cfg.coalesce_101_with_startup;
        let client_id = guard.next_client;
        guard.next_client += 1;
        let Some(c) = guard.containers.get_mut(id).filter(|c| !c.removed) else {
            write_json(stream, 404, &json!({"message": format!("No such container: {id}")}));
            return;
        };
        let Ok(cloned) = stream.try_clone() else { return };
        let mut frame = Vec::new();
        if coalesce && c.pending_startup {
            c.pending_startup = false;
            encode_frame(StreamKind::Stdout, b"COALESCED:startup\n", &mut frame).unwrap();
            c.retained.push((StreamKind::Stdout, b"COALESCED:startup\n".to_vec()));
        }
        let exited = c.status == "exited";
        if !exited {
            c.clients.push((client_id, cloned));
        }
        (client_id, stream.try_clone().unwrap(), frame, exited)
    };

    let mut head = b"HTTP/1.1 101 UPGRADED\r\nContent-Type: application/vnd.docker.multiplexed-stream\r\n\
                     Connection: Upgrade\r\nUpgrade: tcp\r\n\r\n"
        .to_vec();
    head.extend_from_slice(&coalesce_frame);
    if stream.write_all(&head).is_err() {
        remove_client(state, id, client_id);
        return;
    }
    let _ = stream.flush();
    if already_exited {
        let _ = writer_clone.shutdown(Shutdown::Both);
        return;
    }

    let mut pending = Vec::new();
    let mut buf = [0u8; 256];
    loop {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                pending.extend_from_slice(&buf[..n]);
                while let Some(pos) = pending.iter().position(|&b| b == b'\n') {
                    let line: Vec<u8> = pending.drain(..=pos).collect();
                    let text = String::from_utf8_lossy(&line[..line.len() - 1]).trim_end_matches('\r').to_owned();
                    if process_fixture_line(state, id, &text) {
                        remove_client(state, id, client_id);
                        return;
                    }
                }
            }
        }
    }
    remove_client(state, id, client_id);
}

fn process_fixture_line(state: &Arc<(Mutex<MockState>, Condvar)>, id: &str, line: &str) -> bool {
    if let Some(tok) = line.strip_prefix("PING:") {
        let mut guard = state.0.lock().unwrap();
        let drip = guard.cfg.drip_live_bytes;
        if let Some(c) = guard.containers.get_mut(id) {
            emit_locked(c, StreamKind::Stdout, format!("OUT:{tok}\n").as_bytes(), drip);
            emit_locked(c, StreamKind::Stderr, format!("ERR:{tok}\n").as_bytes(), drip);
        }
        return false;
    }
    if let Some(raw_n) = line.strip_prefix("BURST:") {
        let n: usize = raw_n.parse().unwrap_or(0);
        let mut guard = state.0.lock().unwrap();
        let drip = guard.cfg.drip_live_bytes;
        if let Some(c) = guard.containers.get_mut(id) {
            for i in 1..=n {
                emit_locked(c, StreamKind::Stdout, format!("BURST_OUT:{i}\n").as_bytes(), drip);
                emit_locked(c, StreamKind::Stderr, format!("BURST_ERR:{i}\n").as_bytes(), drip);
            }
        }
        return false;
    }
    if let Some(tok) = line.strip_prefix("DELAY_GAP:") {
        {
            let mut guard = state.0.lock().unwrap();
            let drip = guard.cfg.drip_live_bytes;
            if let Some(c) = guard.containers.get_mut(id) {
                emit_locked(c, StreamKind::Stdout, format!("GAP_ARMED:{tok}\n").as_bytes(), drip);
            }
        }
        let st = Arc::clone(state);
        let cid = id.to_owned();
        let tok = tok.to_owned();
        thread::spawn(move || {
            let (lock, cv) = &*st;
            let mut guard = lock.lock().unwrap();
            // Wait deterministically until all attach clients have detached before emitting gap output.
            while guard.containers.get(&cid).is_some_and(|c| !c.removed && !c.clients.is_empty()) {
                guard = cv.wait(guard).unwrap();
            }
            let drip = guard.cfg.drip_live_bytes;
            if let Some(c) = guard.containers.get_mut(&cid).filter(|c| !c.removed) {
                emit_locked(c, StreamKind::Stdout, format!("GAP_OUT:{tok}\n").as_bytes(), drip);
                emit_locked(c, StreamKind::Stderr, format!("GAP_ERR:{tok}\n").as_bytes(), drip);
                emit_locked(c, StreamKind::Stdout, format!("GAP_DONE:{tok}\n").as_bytes(), drip);
            }
            cv.notify_all();
        });
        return false;
    }
    if let Some(raw_code) = line.strip_prefix("EXIT:") {
        let code: i64 = raw_code.parse().unwrap_or(0);
        let (lock, cv) = &**state;
        let mut guard = lock.lock().unwrap();
        let drip = guard.cfg.drip_live_bytes;
        let oom = guard.cfg.oom_on_exit;
        if let Some(c) = guard.containers.get_mut(id) {
            emit_locked(c, StreamKind::Stdout, format!("FINAL_OUT:{code}\n").as_bytes(), drip);
            emit_locked(c, StreamKind::Stderr, format!("FINAL_ERR:{code}\n").as_bytes(), drip);
            c.status = "exited".into();
            c.running = false;
            c.exit_code = code;
            c.oom_killed = oom;
            for (_, sock) in c.clients.drain(..) {
                let _ = sock.shutdown(Shutdown::Both);
            }
        }
        cv.notify_all();
        return true;
    }
    false
}

fn emit_locked(c: &mut MockContainer, stream: StreamKind, payload: &[u8], drip: bool) {
    c.retained.push((stream, payload.to_vec()));
    let mut framed = Vec::new();
    encode_frame(stream, payload, &mut framed).unwrap();
    c.clients.retain_mut(|(_, sock)| write_bytes(sock, &framed, drip).is_ok());
}

fn write_bytes(sock: &mut UnixStream, bytes: &[u8], drip: bool) -> io::Result<()> {
    if !drip {
        sock.write_all(bytes)?;
        return sock.flush();
    }
    for chunk in bytes.chunks(2) {
        sock.write_all(chunk)?;
        sock.flush()?;
    }
    Ok(())
}

fn remove_client(state: &Arc<(Mutex<MockState>, Condvar)>, id: &str, client_id: u64) {
    let (lock, cv) = &**state;
    let mut guard = lock.lock().unwrap();
    if let Some(c) = guard.containers.get_mut(id) {
        c.clients.retain(|(cid, _)| *cid != client_id);
    }
    cv.notify_all();
}

fn handle_logs(stream: &mut UnixStream, id: &str, state: &Arc<(Mutex<MockState>, Condvar)>) {
    let guard = state.0.lock().unwrap();
    if guard.cfg.logs_unreadable_501 {
        write_json(stream, 501, &json!({"message": "configured logging driver does not support reading"}));
        return;
    }
    let Some(c) = guard.containers.get(id).filter(|c| !c.removed) else {
        write_json(stream, 404, &json!({"message": format!("No such container: {id}")}));
        return;
    };
    let mut body = Vec::new();
    for (kind, data) in &c.retained {
        encode_frame(*kind, data, &mut body).unwrap();
    }
    let chunked = guard.cfg.chunked_logs;
    drop(guard);
    if chunked {
        let mut resp = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
        for piece in body.chunks(7) {
            resp.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
            resp.extend_from_slice(piece);
            resp.extend_from_slice(b"\r\n");
        }
        resp.extend_from_slice(b"0\r\n\r\n");
        let _ = stream.write_all(&resp);
    } else {
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&body);
    }
}

fn handle_wait(stream: &mut UnixStream, id: &str, _query: &str, state: &Arc<(Mutex<MockState>, Condvar)>) {
    let (lock, cv) = &**state;
    let mut guard = lock.lock().unwrap();
    let code = loop {
        let Some(c) = guard.containers.get(id).filter(|c| !c.removed) else {
            write_json(stream, 404, &json!({"message": format!("No such container: {id}")}));
            return;
        };
        if !c.running && c.status == "exited" {
            break c.exit_code;
        }
        guard = cv.wait(guard).unwrap();
    };
    drop(guard);
    write_json(stream, 200, &json!({"StatusCode": code, "Error": null}));
}

fn handle_delete(stream: &mut UnixStream, id: &str, state: &Arc<(Mutex<MockState>, Condvar)>) {
    let (lock, cv) = &**state;
    let mut guard = lock.lock().unwrap();
    if let Some(c) = guard.containers.get_mut(id) {
        c.removed = true;
        c.running = false;
        for (_, sock) in c.clients.drain(..) {
            let _ = sock.shutdown(Shutdown::Both);
        }
        cv.notify_all();
        drop(guard);
        let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
    } else {
        drop(guard);
        write_json(stream, 404, &json!({"message": format!("No such container: {id}")}));
    }
}

fn write_json(stream: &mut UnixStream, status: u16, value: &Value) {
    let body = serde_json::to_vec(value).unwrap();
    let head = format!(
        "HTTP/1.1 {status} Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
}

fn read_http_request(stream: &mut UnixStream) -> io::Result<(String, String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    let head_end = loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4) {
            break end;
        }
    };
    let mut body = buf.split_off(head_end);
    let mut raw_headers = [httparse::EMPTY_HEADER; 32];
    let mut req = httparse::Request::new(&mut raw_headers);
    req.parse(&buf).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad req"))?;
    let method = req.method.unwrap().to_owned();
    let target = req.path.unwrap().to_owned();
    let content_len = req
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-length"))
        .and_then(|h| std::str::from_utf8(h.value).ok())
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0);
    while body.len() < content_len {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);
    Ok((method, target, body))
}

fn strip_api_version(path: &str) -> &str {
    if let Some(rest) = path.strip_prefix("/v")
        && let Some((ver, _)) = rest.split_once('/')
        && !ver.is_empty()
        && ver.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return &path[2 + ver.len()..];
    }
    path
}

#[test]
fn full_smoke_round_trip_and_cleanup_against_mock_daemon() {
    let daemon = MockDaemon::start(MockConfig::default());
    let client = daemon.client();
    assert_eq!(client.api_prefix(), "/v1.48");

    let report = run_smoke(&client, "node:24-bookworm-slim").unwrap();
    assert_eq!(report.exit_code, 0);
    assert!(report.retained_gap_recovered);
    assert_eq!(report.api_prefix, "/v1.48");

    // Verify isolation parameters recorded at container creation and scoped cleanup.
    let guard = daemon.state.0.lock().unwrap();
    let c = guard.containers.get(&report.container_id).unwrap();
    assert!(c.removed, "smoke container must be force-removed");
    assert_eq!(c.create_payload["Tty"], false);
    assert_eq!(c.create_payload["OpenStdin"], true);
    assert_eq!(c.create_payload["StdinOnce"], false);
    assert_eq!(c.create_payload["NetworkDisabled"], true);
    assert_eq!(c.create_payload["HostConfig"]["NetworkMode"], "none");
    assert_eq!(c.create_payload["HostConfig"]["Binds"], json!([]));
    assert_eq!(c.create_payload["HostConfig"]["AutoRemove"], false);
    drop(guard);

    let reqs = daemon.requests();
    assert!(reqs.iter().any(|r| r == &format!("DELETE /v1.48/containers/{}?force=1", report.container_id)));
    assert!(!reqs.iter().any(|r| r.contains("/stop") || r.contains("/kill")));

    // On retained reconnect, live /attach must open before GET /logs so no blind spot opens between them.
    let attach_positions: Vec<usize> =
        reqs.iter().enumerate().filter(|(_, r)| r.contains("/attach?")).map(|(i, _)| i).collect();
    let last_attach = *attach_positions.last().unwrap();
    let last_logs = reqs.iter().rposition(|r| r.contains("/logs?")).unwrap();
    assert!(last_attach < last_logs, "expected live attach before retained /logs fetch: {reqs:?}");
}

#[test]
fn smoke_missing_local_image_refuses_without_pulling() {
    let daemon = MockDaemon::start(MockConfig::default());
    let client = daemon.client();
    let err = run_smoke(&client, "missing:local").unwrap_err().to_string();
    assert!(err.contains("never pulls"), "unexpected error: {err}");
    let reqs = daemon.requests();
    assert!(!reqs.iter().any(|r| r.contains("/images/create") || r.contains("/containers/create")));
}

#[test]
fn scoped_container_drop_cleans_up_without_explicit_remove() {
    let daemon = MockDaemon::start(MockConfig::default());
    let client = daemon.client();
    let cid = {
        let scoped = ScopedContainer::create(&client, "node:24-bookworm-slim").unwrap();
        scoped.id().to_owned()
    };
    let guard = daemon.state.0.lock().unwrap();
    assert!(guard.containers.get(&cid).unwrap().removed);
}

#[test]
fn retained_logs_501_unreadable_driver_surfaces_gap_and_continues_live() {
    let daemon = MockDaemon::start(MockConfig { logs_unreadable_501: true, ..MockConfig::default() });
    let client = daemon.client();
    let cid = client
        .create_container(&ContainerCreateConfig {
            image: "node:24-bookworm-slim".into(),
            cmd: vec!["/bin/sh".into()],
            labels: BTreeMap::new(),
        })
        .unwrap();
    client.start_container(&cid).unwrap();

    let session = AttachSession::open(&client, &cid, &AttachOptions { fetch_retained: true, since: None }).unwrap();
    let (mut writer, mut reader) = session.split();
    match reader.next_event().unwrap() {
        Some(AttachEvent::Gap { reason: GapReason::RetainedUnavailable, detail }) => {
            assert!(detail.contains("501"), "expected HTTP 501 detail, got {detail}");
        }
        other => panic!("expected RetainedUnavailable gap, got {other:?}"),
    }
    writer.write_stdin(b"EXIT:7\n").unwrap();
    writer.flush().unwrap();
    let mut saw_out = false;
    let mut saw_err = false;
    while let Some(ev) = reader.next_event().unwrap() {
        if let AttachEvent::Live { stream, data } = ev {
            let text = String::from_utf8_lossy(&data);
            if stream == StreamKind::Stdout && text.contains("FINAL_OUT:7") {
                saw_out = true;
            }
            if stream == StreamKind::Stderr && text.contains("FINAL_ERR:7") {
                saw_err = true;
            }
        }
    }
    assert!(saw_out && saw_err);
    assert_eq!(reader.end(), AttachEnd::StreamEof);
    let exit = client.wait_exit(&cid).unwrap();
    assert_eq!(exit.status_code, 7);
}

#[test]
fn trailing_bytes_after_101_drip_reads_and_dropped_writer_drain_final_frames() {
    let daemon = MockDaemon::start(MockConfig {
        coalesce_101_with_startup: true,
        drip_live_bytes: true,
        oom_on_exit: true,
        ..MockConfig::default()
    });
    let mut container = MockContainer::new("ctr-coalesce".into(), false, true, false, Value::Null);
    container.status = "running".into();
    container.running = true;
    container.pending_startup = true;
    daemon.insert_container(container);

    let client = daemon.client();
    let session =
        AttachSession::open(&client, "ctr-coalesce", &AttachOptions { fetch_retained: false, since: None }).unwrap();
    let (mut writer, mut reader) = session.split();

    assert!(matches!(reader.next_event().unwrap(), Some(AttachEvent::Gap { reason: GapReason::LiveOnly, .. })));
    assert_eq!(
        reader.next_event().unwrap(),
        Some(AttachEvent::Live { stream: StreamKind::Stdout, data: b"COALESCED:startup\n".to_vec() })
    );

    // Send exit command and immediately drop writer (like host stdin EOF) without calling detach().
    writer.write_stdin(b"EXIT:42\n").unwrap();
    writer.flush().unwrap();
    drop(writer);

    let mut out = String::new();
    let mut err = String::new();
    while let Some(ev) = reader.next_event().unwrap() {
        if let AttachEvent::Live { stream, data } = ev {
            match stream {
                StreamKind::Stdout => out.push_str(&String::from_utf8_lossy(&data)),
                StreamKind::Stderr => err.push_str(&String::from_utf8_lossy(&data)),
            }
        }
    }
    assert_eq!(reader.end(), AttachEnd::StreamEof);
    assert!(out.contains("FINAL_OUT:42"));
    assert!(err.contains("FINAL_ERR:42"));

    let exit = client.wait_exit("ctr-coalesce").unwrap();
    assert_eq!(exit.status_code, 42);
    assert!(exit.oom_killed);
}

#[test]
fn preflight_refuses_tty_closed_stdin_and_stdin_once_containers() {
    let daemon = MockDaemon::start(MockConfig::default());
    daemon.insert_container(MockContainer::new("bad-tty".into(), true, true, false, Value::Null));
    daemon.insert_container(MockContainer::new("bad-nostdin".into(), false, false, false, Value::Null));
    daemon.insert_container(MockContainer::new("bad-stdinonce".into(), false, true, true, Value::Null));

    let client = daemon.client();
    for id in ["bad-tty", "bad-nostdin", "bad-stdinonce"] {
        let err = AttachSession::open(&client, id, &AttachOptions::default()).err().unwrap();
        assert!(matches!(err, AttachError::UnsupportedContainer(_)), "expected unsupported error for {id}, got {err}");
    }
    assert!(!daemon.requests().iter().any(|r| r.contains("/attach")));
}

#[test]
fn unversioned_ping_fallback_and_since_query_parameter_work() {
    let daemon = MockDaemon::start(MockConfig { api_version: None, ..MockConfig::default() });
    let mut c = MockContainer::new("ctr-unver".into(), false, true, false, Value::Null);
    c.status = "running".into();
    c.running = true;
    c.retained.push((StreamKind::Stdout, b"old-line\n".to_vec()));
    daemon.insert_container(c);

    let client = daemon.client();
    assert_eq!(client.api_prefix(), "");
    let session = AttachSession::open(
        &client,
        "ctr-unver",
        &AttachOptions { fetch_retained: true, since: Some("1700000000".into()) },
    )
    .unwrap();
    let (writer, mut reader) = session.split();
    assert_eq!(
        reader.next_event().unwrap(),
        Some(AttachEvent::Retained { stream: StreamKind::Stdout, data: b"old-line\n".to_vec() })
    );
    assert!(matches!(reader.next_event().unwrap(), Some(AttachEvent::Gap { reason: GapReason::RetainedCatchUp, .. })));
    writer.detach();

    let reqs = daemon.requests();
    assert!(reqs.iter().any(|r| r == "GET /containers/ctr-unver/logs?stdout=1&stderr=1&since=1700000000"));
}

#[test]
fn polling_detach_unblocks_blocked_reader_without_stopping_container() {
    let daemon = MockDaemon::start(MockConfig::default());
    let mut c = MockContainer::new("ctr-poll".into(), false, true, false, Value::Null);
    c.status = "running".into();
    c.running = true;
    daemon.insert_container(c);

    let client = daemon.client();
    let session =
        AttachSession::open(&client, "ctr-poll", &AttachOptions { fetch_retained: false, since: None }).unwrap();
    let (_writer, mut reader) = session.split();
    assert!(matches!(reader.next_event().unwrap(), Some(AttachEvent::Gap { reason: GapReason::LiveOnly, .. })));

    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let trigger = thread::spawn(move || {
        thread::sleep(Duration::from_millis(30));
        stop_bg.store(true, Ordering::SeqCst);
    });
    let ev = reader.next_event_polling(Duration::from_millis(10), || stop.load(Ordering::SeqCst)).unwrap();
    trigger.join().unwrap();
    assert_eq!(ev, None);
    assert_eq!(reader.end(), AttachEnd::Detached);

    // Container must still be running and accept a follow-up reconnect.
    let info = client.inspect_container("ctr-poll").unwrap();
    assert!(info.state.running);
    let session2 =
        AttachSession::open(&client, "ctr-poll", &AttachOptions { fetch_retained: false, since: None }).unwrap();
    let (mut w2, mut r2) = session2.split();
    assert!(matches!(r2.next_event().unwrap(), Some(AttachEvent::Gap { reason: GapReason::LiveOnly, .. })));
    w2.write_stdin(b"PING:still-alive\n").unwrap();
    w2.flush().unwrap();
    assert_eq!(
        r2.next_event().unwrap(),
        Some(AttachEvent::Live { stream: StreamKind::Stdout, data: b"OUT:still-alive\n".to_vec() })
    );
    w2.detach();
}
