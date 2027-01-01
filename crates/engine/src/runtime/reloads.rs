// A reload's last steps in the old app (1.8.6.4 and .5): `pin.next`, then the exec of the target,
// with the lock and the listener kept open.

use mork_core::decide::Event;
use std::os::fd::AsRawFd;

use super::startup::INHERIT;
use super::{Engine, Phase};
use crate::builds::{self, PinNext};
use crate::jobs::launch;
use crate::{clock, files};

impl Engine {
    /// When a reload's hold is over, exec its target.
    pub(super) fn reload_due(&mut self) {
        let Phase::Reloading { target, id, at, who } = self.phase.clone() else { return };
        if clock::instant() < at {
            return;
        }
        // Outward work under way gets up to 10 s to finish; the rest is left to recovery.
        let busy = !self.pipe.in_flight.is_empty();
        // A login's renewal is waited for to its own end: cut halfway, it can lose the refresh token.
        if self.renewing() || busy && clock::instant() < at + std::time::Duration::from_secs(10) {
            return;
        }
        let next = PinNext { target: target.clone(), id: id.clone(), from: self.opts.commit.clone(), who };
        if let Err(e) = files::write_json(&self.opts.home.pin_next(), &next) {
            self.reload_failed(&format!("pin.next couldn't be written: {e}"));
            return;
        }
        // The exec ends every thread mid-work: work that has to last needs an end step of its own here, one that never waits.
        self.end_limits_read();
        self.hooks_settle();
        self.previews_end();
        // Batches written during preview teardown settle before exec (fac-665).
        self.settle_waiting_wakes();
        let fds = [self.keep.lock.as_raw_fd(), self.keep.mork];
        for &fd in &fds {
            if let Err(e) = mork_sys::keep_across_exec(fd) {
                self.reload_failed(&format!("a descriptor couldn't be kept: {e}"));
                return;
            }
        }
        let inherit = fds.iter().map(i32::to_string).collect::<Vec<_>>().join(",");
        let args = ["--reloaded".to_owned(), id];
        self.tunnels.stop();
        let err = launch::exec(&builds::binary(&self.opts.home, &target), &args, &[(INHERIT.to_owned(), inherit)]);
        // The exec failed: the kept descriptors close on the next exec again (M1.3).
        for fd in fds {
            let _ = mork_sys::close_on_exec(fd);
        }
        if let Err(why) = self.start_tunnels(false) {
            self.log(&why);
        }
        self.reload_failed(&format!("the exec of {} failed: {err}", &target[..7.min(target.len())]));
    }

    // The old app carries on and says why (1.8.6.7).
    fn reload_failed(&mut self, why: &str) {
        let _ = std::fs::remove_file(self.opts.home.pin_next());
        self.phase = Phase::Ready;
        // The actions decided meanwhile were left pending: they run now.
        self.run_pending();
        self.log(why);
        self.apply(&Event::EngineSays { place: "main".into(), text: format!("The reload failed: {why}"), key: None });
    }
}
