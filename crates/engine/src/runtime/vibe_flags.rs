// What a Vibe turn's refusal says of its pool: nothing, when the refused login isn't the pool's present one.

use mork_core::decide::Event;
use mork_types::config::Cli;
use mork_types::state::Job;
use mork_types::usage::{Account, LIMIT_WINDOW, VibeAuth};

use super::Engine;
use crate::container_login::{Handed, Login, Pool};
use crate::jobs::mini::Folder;
use crate::{cli, clock};

// The client refuses an access that has less than this left.
const FRESH_MS: i64 = 30_000;

impl Engine {
    pub(super) fn settle_vibe_flags(&mut self, job: &Job, stream: &cli::StreamState) {
        if job.login_replaced {
            return;
        }
        if let Some(reset) = stream.limit_rejected {
            let identity = self.views_cache.vibe_status.identity.as_ref();
            let w = cli::limits::Window {
                account: identity.map(|id| Account { id: id.key(), plan: "pro".into() }),
                seen_ms: None,
                bucket: "account".into(),
                window: LIMIT_WINDOW.into(),
                percent: None,
                resets_at: reset,
                reached: true,
            };
            let limits = super::limits_of(Cli::Vibe, &[w], clock::now_ms());
            self.apply(&Event::LimitsSeen { limits, at: None, whole: None });
        }
        if stream.auth_expired && self.views_cache.vibe_status.auth == VibeAuth::Ready && !self.outlived(job) {
            self.views_cache.vibe_status.auth = VibeAuth::Expired;
            self.views_cache.vibe_status.budget = None;
            self.views_cache.vibe_status.detail = Some("Vibe sign-in expired; run `mork login vibe`".into());
            self.limits_read.reset_vibe_timer();
            self.publish_screen();
        }
    }

    // Whether the container's turn was refused for the age of its access alone: the host renews it for the next one.
    fn outlived(&self, job: &Job) -> bool {
        let Some(c) = &job.spec.container else { return false };
        let handed = Folder::of(&self.opts.home, &c.name).ok().and_then(|f| Handed::read(&f.login(), Cli::Vibe));
        let Some(handed) = handed.filter(|h| h.mork.job == job.id.as_str()) else { return false };
        Login::of(&self.opts.home.logins(), &Pool::Vibe).is_some_and(|present| {
            let ended = present.ends_ms.is_some_and(|at| at <= clock::now_ms() + FRESH_MS);
            ended || !present.is_in(&handed)
        })
    }
}
