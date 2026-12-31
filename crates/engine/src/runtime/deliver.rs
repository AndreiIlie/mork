// Delivering (fac-389): a message handed to a running turn goes into its folder, for its container's Mini-Mork to speak
// into the turn's stdin.

use mork_types::JobId;

use super::Engine;
use crate::cli::live::{Delivery, message_uuid};
use crate::jobs::folder;

impl Engine {
    /// Writes message `seq` into running job `job`'s input.
    pub(super) fn deliver(&mut self, job: &JobId, seq: u64, text: String) {
        let delivery = Delivery { uuid: message_uuid(job.as_str(), seq), text, images: Vec::new() };
        if let Err(e) = folder::deliver(&self.job_dir(job), seq, &delivery) {
            self.log(&format!("{job}: message {seq} couldn't be delivered: {e}"));
        }
    }
}
