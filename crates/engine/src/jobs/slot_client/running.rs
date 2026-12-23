use std::path::Path;
use std::process::Child;
use std::time::Duration;

use crate::clock;

pub(super) enum Running {
    Child(Child),
    Pid(i32),
}

impl Running {
    pub(super) fn exited(&mut self) -> Option<i32> {
        match self {
            Self::Child(c) => c.try_wait().ok().flatten().map(|s| s.code().unwrap_or(1)),
            // Our child still, across the exec (1.8.6.5): its real status (M3.24). One that
            // isn't can't be reaped, and its end is no pass.
            Self::Pid(p) => match mork_sys::try_reap(*p) {
                Ok(code) => code,
                Err(_) => (!Path::new(&format!("/proc/{p}")).exists() || zombie(*p)).then_some(1),
            },
        }
    }
    pub(super) fn pid(&self) -> i32 {
        match self {
            Self::Child(c) => i32::try_from(c.id()).unwrap_or(0),
            Self::Pid(p) => *p,
        }
    }
    // The guard is sent SIGTERM first, so its passes kill the descendants it adopted, those that left its group
    // included (M4.6, M5.2); after a second, its group is killed.
    pub(super) fn kill(&mut self) {
        let pid = self.pid();
        let mut ended = false;
        if pid > 0 {
            let _ = mork_sys::kill(pid, crate::jobs::procs::libc_sig::TERM);
            let start = clock::instant();
            while !ended && clock::elapsed(start) < Duration::from_secs(1) {
                ended = self.exited().is_some();
                clock::sleep(Duration::from_millis(20));
            }
            // The guard leads its group (M3.25); a pid that leads none is ended alone. One that
            // ended and was reaped is signalled no more: its pid may be another's now.
            if !ended {
                let _ = mork_sys::kill(-pid, crate::jobs::procs::libc_sig::KILL);
                let _ = mork_sys::kill(pid, crate::jobs::procs::libc_sig::KILL);
            }
        }
        match self {
            Self::Child(c) => {
                let _ = c.wait();
            }
            Self::Pid(p) if !ended => reap(*p),
            Self::Pid(_) => {}
        }
    }
}

// A killed child is not a zombie at once: one try could leave it unreaped.
fn reap(pid: i32) {
    let start = clock::instant();
    while matches!(mork_sys::try_reap(pid), Ok(None)) && clock::elapsed(start) < Duration::from_secs(1) {
        clock::sleep(Duration::from_millis(10));
    }
}

fn zombie(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.rsplit(')').next().is_some_and(|r| r.trim_start().starts_with('Z')))
}
