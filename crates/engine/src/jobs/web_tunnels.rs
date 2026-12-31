//! Tracked SSH forwards (fac-35) own their connections: no daemon or shared SSH master
//! may keep a forward alive after its tracker or the app exits.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use mork_types::config::TunnelConfig;
use mork_types::web_tunnel::TunnelStatus as Status;

use super::{
    door_ssh::{self, Scratch},
    launch, proclog,
};
use crate::{clock, paths::Home};

enum Request {
    Set { name: String, config: Option<TunnelConfig>, updates: Sender<Status> },
    Rename(String, String),
}

pub(crate) struct Worker {
    requests: Sender<Request>,
    thread: std::thread::JoinHandle<()>,
}

impl Worker {
    pub(crate) fn start(home: Home) -> Self {
        let (requests, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || run(&home, rx));
        Self { requests, thread }
    }

    pub(crate) fn set(&self, name: &str, config: Option<TunnelConfig>) -> Result<Receiver<Status>, String> {
        let (updates, receiver) = mpsc::channel();
        self.send(Request::Set { name: name.into(), config, updates })?;
        Ok(receiver)
    }

    pub(crate) fn rename(&self, old: &str, new: &str) -> Result<(), String> {
        self.send(Request::Rename(old.into(), new.into()))
    }

    fn send(&self, request: Request) -> Result<(), String> {
        self.requests.send(request).map_err(|_| "The SSH tunnel tracker stopped.".into())
    }

    pub(crate) fn stop(self) {
        drop(self.requests);
        let _ = self.thread.join();
    }
}

fn run(home: &Home, requests: Receiver<Request>) {
    let mut active = BTreeMap::<String, (Tunnel, Sender<Status>)>::new();
    loop {
        match requests.recv_timeout(Duration::from_millis(100)) {
            Ok(Request::Rename(old, new)) => {
                if let Some(tunnel) = active.remove(&old) {
                    active.insert(new, tunnel);
                }
            }
            Ok(Request::Set { name, config, updates }) => {
                active.remove(&name);
                if let Some(cfg) = config {
                    match Tunnel::open(home, &cfg) {
                        Ok(t) => {
                            active.insert(name, (t, updates));
                        }
                        Err(why) => {
                            let _ = updates.send(Status::Failed(why));
                        }
                    }
                } else {
                    let _ = updates.send(Status::Closed);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        active.retain(|_, (tunnel, updates)| match tunnel.poll() {
            None => true,
            Some(status) => {
                let ready = status == Status::Open;
                let _ = updates.send(status);
                ready
            }
        });
    }
}

fn argv(cfg: &TunnelConfig, socket: &Path) -> Vec<String> {
    let mut a = door_ssh::base(&[
        "ExitOnForwardFailure=yes",
        "ControlMaster=yes",
        "ControlPersist=no",
        "ForkAfterAuthentication=no",
    ]);
    a.extend(["-N".into(), "-S".into(), socket.display().to_string()]);
    a.extend([
        "-L".into(),
        format!("127.0.0.1:{}:127.0.0.1:{}", cfg.port, cfg.remote_port),
        "--".into(),
        cfg.alias.clone(),
    ]);
    a
}

struct Tunnel {
    child: Child,
    scratch: Scratch,
    errors: PathBuf,
    started: Instant,
    ready: bool,
}

impl Tunnel {
    fn open(home: &Home, cfg: &TunnelConfig) -> Result<Self, String> {
        let input =
            super::service_ports::tunnel_input(home, cfg.port).map_err(|e| format!("tunnel reservation: {e}"))?;
        let scratch =
            Scratch::make(&home.run_dir().join("web-tunnels"), &crate::random::uuid().map_err(|e| e.to_string())?)?;
        let errors = scratch.secret("ssh.err", "")?;
        let args = argv(cfg, &scratch.socket());
        proclog::record(home.root(), "web-tunnel", &args, "");
        let mut cmd = launch::guard(&args);
        launch::without_git_env(&mut cmd);
        cmd.stdin(Stdio::from(input)).stdout(Stdio::null()).stderr(File::create(&errors).map_err(|e| e.to_string())?);
        let child = cmd.spawn().map_err(|e| format!("SSH didn't start: {e}"))?;
        Ok(Self { child, scratch, errors, started: clock::instant(), ready: false })
    }

    fn poll(&mut self) -> Option<Status> {
        let failure = match self.child.try_wait() {
            Ok(Some(s)) => Some(format!("SSH exited ({s})")),
            Err(e) => Some(format!("SSH couldn't be checked: {e}")),
            Ok(None) if !self.ready && clock::elapsed(self.started) >= Duration::from_secs(20) => {
                Some("SSH didn't open before its deadline".into())
            }
            Ok(None) => None,
        };
        if let Some(why) = failure {
            let mut errors = String::new();
            if let Ok(file) = File::open(&self.errors) {
                let _ = file.take(4096).read_to_string(&mut errors);
            }
            let why = if errors.trim().is_empty() { why } else { format!("{why}: {}", errors.trim()) };
            return Some(if self.ready { Status::Dropped(why) } else { Status::Failed(why) });
        }
        // A TCP listener may belong to someone else; this private master socket is made only
        // after SSH authenticated and installed its forwards with ExitOnForwardFailure.
        if !self.ready && std::fs::symlink_metadata(self.scratch.socket()).is_ok_and(|m| m.file_type().is_socket()) {
            self.ready = true;
            return Some(Status::Open);
        }
        None
    }
}
impl Drop for Tunnel {
    fn drop(&mut self) {
        // An exited child may already be reaped by poll; its PID must never be signalled again.
        if matches!(self.child.try_wait(), Ok(None))
            && let Ok(pid) = i32::try_from(self.child.id())
        {
            let _ = mork_sys::kill(pid, super::procs::libc_sig::TERM);
        }
        let _ = self.child.wait();
    }
}
