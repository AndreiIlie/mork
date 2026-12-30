// What an agent's next turn is, while it is owed.

use serde::{Deserialize, Serialize};

use crate::JobId;

/// What tells the account of an agy login, in digests alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginAccount {
    /// Of the first refresh token of its line: Mork's own renewals carry it on, and a sign-in begins another.
    pub line: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

/// Whether a login is still of the account that a turn began on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SameAccount {
    Yes,
    No,
    Unconfirmed,
}

impl LoginAccount {
    /// Two emails decide it. Without both, only an unbroken line shows the same account.
    pub fn same(&self, other: &Self) -> SameAccount {
        match (&self.email, &other.email) {
            (Some(a), Some(b)) if a == b => SameAccount::Yes,
            (Some(_), Some(_)) => SameAccount::No,
            _ if self.line == other.line => SameAccount::Yes,
            _ => SameAccount::Unconfirmed,
        }
    }
}

/// The turn an agent owes, durable until it launches (2.2.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "kebab-case")]
pub enum Owed {
    /// News woke it.
    Wake,
    /// A cut turn's one retry: the cut note, then the cut prompt (1.4.6.4).
    Retry {
        prompt: String,
        resume: bool,
        /// The job it retries corrects this one: still the same correction (1.4.9.3).
        corrects: Option<JobId>,
        /// The head the retried turn was asked about, kept: a retry never reviews a newer one (M4.2).
        #[serde(skip_serializing_if = "Option::is_none")]
        head: Option<crate::Sha>,
        /// The seq the retried turn's news reached, kept: the retry is given what it was (fac-51).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<u64>,
        /// The job whose prompt carries the request it runs again (fac-626): a session holding that prompt word
        /// for word is asked to continue it instead.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<JobId>,
        /// The cut job it runs again: the same logical turn to the door. None for any other retry.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retries: Option<JobId>,
        /// Whether this turn's single automatic retry on agy's exact entity-404 error is already spent.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        entity_not_found_retried: bool,
    },
    /// The access of its agy turn `of` ended before the turn did (fac-1046): the same session goes on from there.
    Continue {
        of: JobId,
        /// The account it may go on under; none once `resume` let it go on under any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<LoginAccount>,
        /// What that turn corrected: still the same correction.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        corrects: Option<JobId>,
    },
    /// A correction of a refused reply (1.4.9).
    Correction { of: JobId, reason: String },
    /// The sampled survey's turn, before the closing turn replaced it (fac-287): asked as `Lesson` is.
    Survey,
    /// Its seat ends: its closing turn, in its own session first (fac-176, fac-287).
    Lesson,
}
