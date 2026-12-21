//! Usage limits (1.4.8, Claude 10; Codex 7): the latest read of each window.

use serde::{Deserialize, Serialize};

/// A window's display name: the 5h, week, month and Fable pools, or the vendor's other window name.
pub fn short_name(window: &str) -> String {
    match window {
        "five_hour" => "5h".into(),
        "seven_day" => "week".into(),
        "seven_day_overage_included" => "fable".into(),
        "month" => "month".into(),
        w => w.strip_prefix("seven_day_").map_or_else(|| w.to_owned(), |m| format!("week {m}")),
    }
}

/// A fixed window's length, from its name, when it says one (5.10.3, M4.23); `"month"` uses [`window_length_ms`].
pub fn length_ms(window: &str) -> Option<i64> {
    let short = short_name(window);
    let n = |t: &str| t.parse::<i64>().ok();
    match short.as_str() {
        w if w == "week" || w == "fable" || w.starts_with("week ") => Some(7 * 86_400_000),
        w if w.ends_with('h') => n(&w[..w.len() - 1]).map(|h| h * 3_600_000),
        w if w.ends_with('m') => n(&w[..w.len() - 1]).map(|m| m * 60_000),
        _ => None,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let within = year.rem_euclid(400);
    let doy = (153 * (month + if month <= 2 { 9 } else { -3 }) + 2) / 5 + day - 1;
    era * 146_097 + within * 365 + within / 4 - within / 100 + doy - 719_468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, u32::try_from(m).unwrap_or(0), u32::try_from(d).unwrap_or(0))
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 0,
    }
}

/// One UTC calendar month before `ms`, clamping end-of-month days (for example Mar 31 to Feb 28 or 29).
pub fn prev_month_ms(ms: i64) -> Option<i64> {
    let day_ms = 86_400_000_i64;
    let days = ms.div_euclid(day_ms);
    let tod_ms = ms.rem_euclid(day_ms);
    let (year, month, day) = civil_from_days(days);
    let (py, pm) = if month == 1 { (year.checked_sub(1)?, 12) } else { (year, month - 1) };
    let max_day = days_in_month(py, pm);
    if max_day == 0 {
        return None;
    }
    let pd = day.min(max_day);
    let start_days = days_from_civil(py, i64::from(pm), i64::from(pd));
    start_days.checked_mul(day_ms)?.checked_add(tod_ms)
}

/// A window's length in ms: fixed windows use [`length_ms`], and `"month"` uses the UTC calendar month before `reset_ms`.
pub fn window_length_ms(window: &str, reset_ms: Option<i64>) -> Option<i64> {
    if short_name(window) == "month" {
        let reset = reset_ms?;
        let start = prev_month_ms(reset)?;
        return reset.checked_sub(start).filter(|&len| len > 0);
    }
    length_ms(window)
}

/// The Claude account and organization whose plan owns a reading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub plan: String,
}

/// Authentication health of a configured Claude subscription pool (fac-856).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClaudeAuth {
    /// Login files exist and hold a unique Anthropic account.
    #[default]
    Ready,
    /// Login directory is missing `.credentials.json` or `.claude.json`.
    Missing,
    /// The credentials file's current stamp failed authentication and needs `mork login claude <name>`.
    Expired,
    /// Another configured Claude pool holds the same Anthropic organization and account UUID.
    Duplicate,
}

/// Live readiness and credential fingerprint of one configured Claude subscription pool (fac-856).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClaudeAccountStatus {
    pub auth: ClaudeAuth,
    /// Fingerprint of the account's `.credentials.json` file; changes when refreshed on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<String>,
}

impl ClaudeAccountStatus {
    /// A ready Claude pool carrying the current credential file fingerprint.
    pub fn ready_with(stamp: impl Into<String>) -> Self {
        Self { auth: ClaudeAuth::Ready, stamp: Some(stamp.into()) }
    }
}

/// Account, organization, and workspace identity bound to Vibe billing reads and launches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VibeIdentity {
    pub account_id: String,
    pub organization_id: String,
    pub workspace_id: String,
}

impl VibeIdentity {
    /// Injective length-prefixed key binding account, organization, and workspace.
    pub fn key(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}:{}",
            self.account_id.len(),
            self.account_id,
            self.organization_id.len(),
            self.organization_id,
            self.workspace_id.len(),
            self.workspace_id
        )
    }

    /// Whether all three identity components are non-empty after trimming.
    pub fn is_valid(&self) -> bool {
        !self.account_id.trim().is_empty()
            && !self.organization_id.trim().is_empty()
            && !self.workspace_id.trim().is_empty()
    }
}

/// Sign-in and Pro/PAYG eligibility state of the Vibe pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VibeAuth {
    /// Fresh identity-bound Pro plan, PAYG explicitly off, and valid monthly budget were verified.
    Ready,
    /// No isolated Vibe sign-in is present.
    #[default]
    Missing,
    /// Vibe sign-in failed or expired and needs `mork login vibe`.
    Expired,
    /// Billing telemetry is missing, malformed, permission-denied, or stale.
    Unavailable,
    /// The current subscription is not confirmed Pro.
    NotPro,
    /// Pay-as-you-go is enabled, absent from both endpoints, or conflicting.
    PaygBlocked,
    /// Account, organization, or workspace changed since the last valid read.
    IdentityChanged,
}

/// Live readiness, identity binding, and credential stamp for the Vibe pool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VibePoolStatus {
    pub auth: VibeAuth,
    /// Current account, organization, and workspace bound to verified reads and launches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<VibeIdentity>,
    /// Fingerprint of the Vibe credential file; changes when refreshed on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<String>,
    /// Short non-secret reason when `auth != Ready`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl VibePoolStatus {
    /// A ready Vibe pool bound to `identity` and credential fingerprint `stamp`.
    pub fn ready_with(identity: VibeIdentity, stamp: impl Into<String>) -> Self {
        Self { auth: VibeAuth::Ready, identity: Some(identity), stamp: Some(stamp.into()), detail: None }
    }
}

/// The window an agy turn's own quota stop is kept under, reached until the reset it reported (fac-835).
pub const LIMIT_WINDOW: &str = "limit";

/// The label shared by quota readings and selections that use the same pool.
pub fn pool_name(cli: crate::config::Cli, bucket: &str) -> String {
    match (cli, bucket) {
        (crate::config::Cli::Agy, "account") => "agy gemini".to_owned(),
        (crate::config::Cli::Agy, b) => format!("agy {b}"),
        (cli, _) => cli.as_str().to_owned(),
    }
}

/// The key a pool's stance is held under: its name, and for Claude the account's id, so a switch never inherits one.
pub fn pool_key(cli: crate::config::Cli, bucket: &str, account: Option<&str>) -> String {
    match (cli, account) {
        (crate::config::Cli::Claude, Some(id)) => format!("claude {id}"),
        _ => pool_name(cli, bucket),
    }
}

/// A prediction belongs to its source, so editing one source preserves the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResetSource {
    Manual,
    /// An announced global reset the engine reads from the configured feed (fac-843).
    Feed,
}

/// A pending prediction: its deadline in epoch ms, and the feed's own words and link for it, when it gave them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetEntry {
    pub at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// A prediction set on one pool and source, or cleared when `at_ms` is none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolReset {
    pub pool: String,
    pub source: ResetSource,
    pub at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// The operator’s setting for a quota pool (fac-794).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stance {
    /// Count the pool's spare as full, and a pool with no weekly reading as open.
    Burn,
    /// Count the pool's spare as none.
    Save,
    /// Close the pool.
    Skip,
}

/// A stance held on one pool, by [`pool_key`]. Absence is the normal stance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub pool: String,
    pub stance: Stance,
    /// The weekly reset it was set until, after which the pool is normal again; none holds until changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<i64>,
}

impl Held {
    /// Whether the stance still counts at `now_ms`.
    pub fn in_force(&self, now_ms: i64) -> bool {
        self.until_ms.is_none_or(|until| until > now_ms)
    }
}

/// One usage-limit window of a CLI's account (1.4.8, Claude 10; Codex 7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limit {
    /// `claude`, `codex`, `agy` or `vibe`.
    pub cli: crate::config::Cli,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<Account>,
    /// The bucket: the account's own, or a model's (`seven_day_opus`, `gpt-6-astra`).
    pub bucket: String,
    /// The window: `5h`, `week`, a CLI's own name, or `<n>m`.
    pub window: String,
    pub percent: Option<u32>,
    pub resets_at: Option<i64>,
    pub reached: bool,
    pub seen_ms: i64,
}

impl Limit {
    /// The reset in epoch milliseconds, whether the CLI reported seconds or milliseconds.
    pub fn reset_ms(&self) -> Option<i64> {
        self.resets_at.map(|r| if r < 100_000_000_000 { r.saturating_mul(1000) } else { r })
    }

    /// A reading expires at its reported reset.
    pub fn expired(&self, now_ms: i64) -> bool {
        self.reset_ms().is_some_and(|r| r <= now_ms)
    }

    /// The window's length in ms, deriving `"month"` from the UTC calendar month preceding `reset_ms`.
    pub fn length_ms(&self) -> Option<i64> {
        window_length_ms(&self.window, self.reset_ms())
    }

    /// Its key in the state: one latest value per CLI, account, bucket and window.
    pub fn key(&self) -> String {
        match &self.account {
            Some(a) => format!("{}/{}/{}/{}", self.cli.as_str(), a.id, self.bucket, self.window),
            None => format!("{}/{}/{}", self.cli.as_str(), self.bucket, self.window),
        }
    }

    /// The display name of this limit's pool: `agy gemini` or `agy 3p` for agy, else its CLI (fac-661).
    pub fn pool_name(&self) -> String {
        pool_name(self.cli, &self.bucket)
    }

    /// The key its pool's stance is held under (fac-794).
    pub fn pool_key(&self) -> String {
        pool_key(self.cli, &self.bucket, self.account.as_ref().map(|a| a.id.as_str()))
    }

    /// The same read, apart from when it was seen: a change worth a journal line (1.4.7.2).
    pub fn same_as(&self, other: &Self) -> bool {
        self.key() == other.key()
            && self.account == other.account
            && self.percent == other.percent
            && self.resets_at == other.resets_at
            && self.reached == other.reached
    }
}

/// One role's dollar share in the rolling burn period.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleBurn {
    pub role: String,
    pub cents: u64,
    pub unknown: bool,
}

/// Prompt cache use for a CLI and launch model observed during the burn period.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCache {
    pub cli: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_hit_percent: Option<u32>,
}

/// Tightest pool window's estimated cards remaining.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardsLeft {
    pub pool_id: String,
    pub pool: String,
    /// The window it counts: `week` or `5h`.
    pub window: String,
    pub cards: u64,
}

/// Rolling 7-day burn summary returned in `usage`'s answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentBurn {
    pub since_ms: i64,
    pub total_cents: u64,
    pub unknown: bool,
    pub roles: Vec<RoleBurn>,
    pub ended_cards: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub average_cents: Option<u64>,
    pub cache_by_model: Vec<ModelCache>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cards_left: Option<CardsLeft>,
    /// The last 14 local days, oldest first, for the Usage charts (fac-696).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub daily: Vec<DayBurn>,
}

/// One local day's spend and landed cards (fac-696).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayBurn {
    /// The day's local midnight, in epoch ms, at the screen's current offset.
    pub day_ms: i64,
    pub cents: u64,
    /// A turn of the day had no known price.
    pub unknown: bool,
    /// Cards that landed that day.
    pub landed: u64,
}

#[derive(Debug, Serialize)]
pub struct UsageAnswer {
    pub usage: UsageView,
}

#[derive(Debug, Serialize)]
pub struct UsageView {
    pub by_pool: Vec<String>,
    /// Every pool with its stance, those with no reading included (fac-794).
    pub pools: Vec<PoolView>,
    pub limits: Vec<LimitView>,
    pub contexts: Vec<ContextView>,
    pub recent_burn: RecentBurn,
}

#[derive(Debug, Serialize)]
pub struct ContextView {
    pub agent: crate::AgentKey,
    pub used: u64,
    pub window: Option<u64>,
    pub model: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LimitView {
    pub cli: crate::config::Cli,
    pub account: Option<Account>,
    pub bucket: String,
    pub window: String,
    pub name: String,
    pub percent: Option<u32>,
    pub resets_at: Option<i64>,
    pub reached: bool,
    pub seen_ms: i64,
    pub length_ms: Option<i64>,
    pub source: String,
    pub age_ms: i64,
    pub unknown: Option<String>,
}

/// One account pool's usage, pace and reset countdown, once it has a share or is reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub pool_id: String,
    pub cli: String,
    /// `5h`, `week` or `fable`.
    pub window: String,
    /// Its share, when known.
    pub percent: Option<u32>,
    /// The CLI said the limit is reached.
    pub reached: bool,
    /// Its reset time passed with nothing newer read.
    pub stale: bool,
    /// When it resets, in epoch ms, when known.
    #[serde(default)]
    pub reset_ms: Option<i64>,
    /// The earliest active prediction on this weekly window, manual or announced, separate from the provider's timer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub early_reset_ms: Option<i64>,
    #[serde(default)]
    pub ends_percent: Option<u64>,
    /// A Claude pool whose login can't run: missing, expired or another pool's account.
    #[serde(default)]
    pub signed_out: bool,
    /// The age of the signed-out account's latest reading, for example `2d`.
    #[serde(default)]
    pub read_ago: Option<String>,
}

/// One quota pool as Usage names it, with the stance held on it (fac-794).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolView {
    pub id: String,
    /// `claude max`, `codex`, `agy gemini`, `agy 3p`.
    pub name: String,
    /// The stance in force, when one is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stance: Option<Stance>,
    /// When the stance ends, in epoch ms, when it was set until the weekly reset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<i64>,
    /// The weekly reset ahead, in epoch ms, where a stance set until reset would end; none when the pool has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_ms: Option<i64>,
    /// The pending manual prediction, including when the regular weekly reset comes first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub early_reset_ms: Option<i64>,
    /// The pending announced reset the feed gave, kept apart from the manual prediction (fac-843).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feed_reset: Option<ResetEntry>,
    /// The pool takes an early reset: Claude's and Codex's do, agy's don't.
    #[serde(default)]
    pub can_reset: bool,
    /// No window of the pool has a reading.
    #[serde(default)]
    pub unread: bool,
    /// A configured Claude pool's login, as routing sees it; none for another CLI's pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<ClaudeAuth>,
    /// The Vibe pool's sign-in and Pro/PAYG eligibility; none for another CLI's pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vibe_auth: Option<VibeAuth>,
    /// True when the pool lacks a required configured calibration rate (`points_per_dollar`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uncalibrated: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc_ms(y: i64, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> i64 {
        let days = days_from_civil(y, i64::from(mo), i64::from(d));
        days * 86_400_000 + i64::from(h * 3600 + mi * 60 + s) * 1000
    }

    #[test]
    fn month_length_follows_utc_calendar_months_and_clamps_days() {
        let day = 86_400_000;
        assert_eq!(window_length_ms("month", Some(utc_ms(2027, 1, 1, 0, 0, 0))), Some(31 * day));
        assert_eq!(window_length_ms("month", Some(utc_ms(2026, 3, 1, 0, 0, 0))), Some(28 * day));
        assert_eq!(window_length_ms("month", Some(utc_ms(2028, 3, 1, 0, 0, 0))), Some(29 * day));
        assert_eq!(window_length_ms("month", Some(utc_ms(2026, 5, 1, 0, 0, 0))), Some(30 * day));
        assert_eq!(prev_month_ms(utc_ms(2026, 3, 31, 12, 34, 56)), Some(utc_ms(2026, 2, 28, 12, 34, 56)));
        assert_eq!(prev_month_ms(utc_ms(2028, 3, 31, 12, 0, 0)), Some(utc_ms(2028, 2, 29, 12, 0, 0)));
        assert_eq!(window_length_ms("month", None), None);
        assert_eq!(length_ms("month"), None);
    }

    #[test]
    fn vibe_identity_key_is_injective_and_rejects_blank_parts() {
        let a = VibeIdentity { account_id: "a/b".into(), organization_id: "c".into(), workspace_id: "d".into() };
        let b = VibeIdentity { account_id: "a".into(), organization_id: "b/c".into(), workspace_id: "d".into() };
        assert_ne!(a.key(), b.key());
        assert!(a.is_valid());
        let blank = VibeIdentity { account_id: " ".into(), organization_id: "c".into(), workspace_id: "d".into() };
        assert!(!blank.is_valid());
    }
}
