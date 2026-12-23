//! Read-only Mistral Vibe Pro subscription and monthly budget checks over two fixed HTTPS GET endpoints.

use std::time::Duration;

use mork_types::config::VIBE_CURRENCY_UNITS_PER_USD;
use mork_types::usage::{Account, VibeAuth, VibeBudget, VibeIdentity};
use serde_json::Value;

use crate::cli::limits::{ACCOUNT, Window};
use crate::vibe_login::OidcBundle;

const API_BASE: &str = "https://api.mistral.ai";
const ISSUER: &str = "https://auth.mistral.ai";
const SUBSCRIPTION_PATH: &str = "/v1/billing/subscription";
const BUDGET_PATH: &str = "/v1/billing/budget";
const BODY_LIMIT: u64 = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

/// Validated non-secret fields from `vibe-app-server`'s `account/read` answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRead {
    pub organization_id: String,
    pub workspace_id: String,
    pub plan_name: String,
    pub budget_payg_enabled: Option<bool>,
}

/// Outcome of one fail-closed Vibe billing verification pass.
#[derive(Debug, Clone, PartialEq)]
pub enum BillingOutcome {
    Ready { identity: VibeIdentity, window: Box<Window>, budget: VibeBudget },
    Failed { auth: VibeAuth, detail: String },
}

impl BillingOutcome {
    fn failed(auth: VibeAuth, detail: impl Into<String>) -> Self {
        Self::Failed { auth, detail: detail.into() }
    }
}

fn non_empty<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn opt_bool(obj: &serde_json::Map<String, Value>, key: &str) -> Result<Option<bool>, ()> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(()),
    }
}

fn is_plain_decimal(s: &str) -> bool {
    let (int, frac) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s, None),
    };
    !int.is_empty()
        && int.bytes().all(|b| b.is_ascii_digit())
        && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
}

fn parse_decimal(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite()),
        // Reject signs, whitespace, exponents, NaN, and infinity before f64 parsing.
        Value::String(s) if is_plain_decimal(s) => s.parse::<f64>().ok().filter(|v| v.is_finite()),
        _ => None,
    }
}

fn parse_initial_budget(value: Option<&Value>) -> Option<f64> {
    let amount = value.and_then(parse_decimal)?;
    VIBE_CURRENCY_UNITS_PER_USD
        .iter()
        .all(|(_, ratio)| mork_core::agents::vibe_quota::usable_rate(amount, *ratio).is_some())
        .then_some(amount)
}

fn is_pro_plan_name(name: &str) -> bool {
    matches!(name.trim().to_ascii_uppercase().as_str(), "INDIVIDUAL" | "PRO")
}

/// Validates `account/read`'s `result` object without retaining or logging raw payloads.
pub fn parse_account_read(result: &Value) -> Result<AccountRead, (VibeAuth, String)> {
    let account = result
        .get("account")
        .and_then(Value::as_object)
        .ok_or_else(|| (VibeAuth::Unavailable, "vibe-app-server account/read omitted account".into()))?;
    match non_empty(account, "status") {
        Some("ready") => {}
        Some("unauthorized") => {
            return Err((VibeAuth::Expired, "Mistral Vibe sign-in expired; run `mork login vibe`".into()));
        }
        Some("missing_key") => {
            return Err((VibeAuth::Missing, "no Mistral Vibe sign-in; run `mork login vibe`".into()));
        }
        _ => return Err((VibeAuth::Unavailable, "Mistral Vibe account status is unavailable".into())),
    }
    if account.get("apiKey").is_some_and(|v| !v.is_null()) {
        return Err((VibeAuth::Unavailable, "API key auth is not permitted for Vibe Pro".into()));
    }
    let plan = account
        .get("plan")
        .and_then(Value::as_object)
        .ok_or_else(|| (VibeAuth::Unavailable, "vibe-app-server account/read omitted plan".into()))?;
    if non_empty(plan, "kind") != Some("chat") {
        return Err((VibeAuth::NotPro, "Mistral Vibe account is not on a chat Pro subscription".into()));
    }
    let plan_name = non_empty(plan, "name").unwrap_or_default().to_owned();
    if !plan_name.is_empty() && !is_pro_plan_name(&plan_name) {
        return Err((VibeAuth::NotPro, "Mistral Vibe subscription is not Pro".into()));
    }
    let organization_id = non_empty(account, "organizationId")
        .ok_or_else(|| (VibeAuth::Unavailable, "vibe-app-server account/read omitted organizationId".into()))?
        .to_owned();
    let workspace_id = non_empty(account, "workspaceId")
        .ok_or_else(|| (VibeAuth::Unavailable, "vibe-app-server account/read omitted workspaceId".into()))?
        .to_owned();
    let budget_payg_enabled = match account.get("budget") {
        None | Some(Value::Null) => None,
        Some(Value::Object(b)) => opt_bool(b, "paygEnabled")
            .map_err(|()| (VibeAuth::Unavailable, "malformed paygEnabled in account/read".into()))?,
        Some(_) => return Err((VibeAuth::Unavailable, "malformed budget in account/read".into())),
    };
    Ok(AccountRead { organization_id, workspace_id, plan_name, budget_payg_enabled })
}

/// Verifies official Mistral OIDC origins and binds token subject/tenant to `account/read`.
pub fn check_identity(bundle: &OidcBundle, account: &AccountRead) -> Result<VibeIdentity, (VibeAuth, String)> {
    if bundle.issuer.trim_end_matches('/') != ISSUER || bundle.audience.trim_end_matches('/') != API_BASE {
        return Err((VibeAuth::Unavailable, "Vibe OIDC issuer or audience is not official Mistral".into()));
    }
    let identity = VibeIdentity {
        account_id: bundle.subject.clone(),
        organization_id: account.organization_id.clone(),
        workspace_id: account.workspace_id.clone(),
    };
    if !identity.is_valid() {
        return Err((VibeAuth::Unavailable, "Vibe identity is incomplete".into()));
    }
    let Some(tenant) = &bundle.tenant else {
        return Err((VibeAuth::Unavailable, "Vibe OIDC token store omitted persisted tenant".into()));
    };
    if tenant.workspace_id.is_empty() {
        return Err((VibeAuth::Unavailable, "Vibe OIDC token store omitted persisted workspace".into()));
    }
    if tenant.organization_id != identity.organization_id || tenant.workspace_id != identity.workspace_id {
        return Err((VibeAuth::IdentityChanged, "Vibe OIDC token tenant conflicts with account/read identity".into()));
    }
    Ok(identity)
}

/// Fetches `/v1/billing/subscription` and `/v1/billing/budget` from the official Mistral API base.
pub fn fetch(bundle: &OidcBundle, account: &AccountRead, identity: &VibeIdentity, now_ms: i64) -> BillingOutcome {
    let base = crate::faults::test_env("MORK_TEST_VIBE_BILLING_BASE").unwrap_or_else(|| API_BASE.to_owned());
    fetch_from(base.trim_end_matches('/'), bundle, account, identity, now_ms)
}

fn fetch_from(
    base: &str,
    bundle: &OidcBundle,
    account: &AccountRead,
    identity: &VibeIdentity,
    now_ms: i64,
) -> BillingOutcome {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(TIMEOUT))
        .build()
        .into();
    let sub = match get_fixed(&agent, &format!("{base}{SUBSCRIPTION_PATH}"), bundle, identity) {
        Ok(resp) => resp,
        Err((auth, detail)) => return BillingOutcome::failed(auth, detail),
    };
    let bud = match get_fixed(&agent, &format!("{base}{BUDGET_PATH}"), bundle, identity) {
        Ok(resp) => resp,
        Err((auth, detail)) => return BillingOutcome::failed(auth, detail),
    };
    evaluate(account, identity, sub.0, &sub.1, bud.0, &bud.1, now_ms)
}

fn get_fixed(
    agent: &ureq::Agent,
    url: &str,
    bundle: &OidcBundle,
    identity: &VibeIdentity,
) -> Result<(u16, String), (VibeAuth, String)> {
    let mut resp = agent
        .get(url)
        .header("Accept", "application/json")
        .header("Authorization", &format!("Bearer {}", bundle.id_token))
        .header("x-external-organization-id", &identity.organization_id)
        .header("x-external-workspace-id", &identity.workspace_id)
        .call()
        .map_err(|_| (VibeAuth::Unavailable, "Mistral billing request failed".into()))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(status_failure(status));
    }
    let body = resp
        .body_mut()
        .with_config()
        .limit(BODY_LIMIT)
        .read_to_string()
        .map_err(|_| (VibeAuth::Unavailable, "Mistral billing response could not be read".into()))?;
    Ok((status, body))
}

fn status_failure(status: u16) -> (VibeAuth, String) {
    match status {
        401 => (VibeAuth::Expired, "Mistral sign-in expired (HTTP 401); run `mork login vibe`".into()),
        403 => (VibeAuth::Unavailable, "Mistral billing endpoint refused access (HTTP 403)".into()),
        300..=399 => (VibeAuth::Unavailable, "Mistral billing endpoint returned a redirect".into()),
        _ => (VibeAuth::Unavailable, format!("Mistral billing endpoint answered HTTP {status}")),
    }
}

pub(crate) fn evaluate(
    account: &AccountRead,
    identity: &VibeIdentity,
    sub_status: u16,
    sub_body: &str,
    bud_status: u16,
    bud_body: &str,
    now_ms: i64,
) -> BillingOutcome {
    if sub_status != 200 {
        let (auth, detail) = status_failure(sub_status);
        return BillingOutcome::failed(auth, detail);
    }
    if bud_status != 200 {
        let (auth, detail) = status_failure(bud_status);
        return BillingOutcome::failed(auth, detail);
    }
    let parsed = match parse_billing(account, identity, sub_body, bud_body, now_ms) {
        Ok(parsed) => parsed,
        Err((auth, detail)) => return BillingOutcome::failed(auth, detail),
    };
    if parsed.sub_payg == Some(true) || parsed.bud_payg == Some(true) || account.budget_payg_enabled == Some(true) {
        return BillingOutcome::failed(
            VibeAuth::PaygBlocked,
            "Mistral Vibe PAYG is enabled; disable PAYG to use Pro quota",
        );
    }
    if parsed.sub_payg.is_none() && parsed.bud_payg.is_none() {
        return BillingOutcome::failed(VibeAuth::Unavailable, "Mistral billing responses omitted PAYG status");
    }
    BillingOutcome::Ready { identity: identity.clone(), window: Box::new(parsed.window), budget: parsed.budget }
}

struct ParsedBilling {
    sub_payg: Option<bool>,
    bud_payg: Option<bool>,
    window: Window,
    budget: VibeBudget,
}

fn parse_billing(
    account: &AccountRead,
    identity: &VibeIdentity,
    sub_body: &str,
    bud_body: &str,
    now_ms: i64,
) -> Result<ParsedBilling, (VibeAuth, String)> {
    let sub = serde_json::from_str::<Value>(sub_body)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .ok_or_else(|| (VibeAuth::Unavailable, "Mistral subscription response is invalid JSON".into()))?;
    let sub_plan = non_empty(&sub, "plan_name")
        .ok_or_else(|| (VibeAuth::Unavailable, "Mistral subscription omitted plan_name".into()))?;
    if !is_pro_plan_name(sub_plan) || (!account.plan_name.is_empty() && !is_pro_plan_name(&account.plan_name)) {
        return Err((VibeAuth::NotPro, "Mistral Vibe subscription is not Pro".into()));
    }
    let sub_payg = opt_bool(&sub, "vibe_payg_enabled")
        .map_err(|()| (VibeAuth::Unavailable, "malformed vibe_payg_enabled".into()))?;

    let bud = serde_json::from_str::<Value>(bud_body)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .ok_or_else(|| (VibeAuth::Unavailable, "Mistral budget response is invalid JSON".into()))?;
    let detail = bud
        .get("vibe_budget")
        .and_then(Value::as_object)
        .ok_or_else(|| (VibeAuth::Unavailable, "Mistral budget omitted vibe_budget".into()))?;
    let initial = parse_initial_budget(detail.get("initial_budget"))
        .ok_or_else(|| (VibeAuth::Unavailable, "invalid Vibe initial_budget".into()))?;
    let currency =
        detail.get("currency").and_then(Value::as_str).and_then(mork_core::agents::vibe_quota::currency_code);
    let used = detail
        .get("usage_percentage")
        .and_then(parse_decimal)
        .filter(|v| *v >= 0.0 && *v < f64::from(u32::MAX))
        .ok_or_else(|| (VibeAuth::Unavailable, "invalid Vibe usage_percentage".into()))?;
    let reset_ms = non_empty(detail, "reset_at")
        .and_then(mork_core::state::names::rfc3339_ms)
        .filter(|ms| *ms > now_ms)
        .ok_or_else(|| (VibeAuth::Unavailable, "missing or expired Vibe budget reset_at".into()))?;
    let bud_payg = opt_bool(detail, "payg_enabled")
        .map_err(|()| (VibeAuth::Unavailable, "malformed vibe_budget.payg_enabled".into()))?;
    let reached = used >= 100.0;
    // why: `used` was checked finite, >= 0.0, and below u32::MAX above; never round sub-100% usage up to 100.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let pct = if reached { (used.round() as u32).max(100) } else { (used.round() as u32).min(99) };
    let window = Window {
        account: Some(Account { id: identity.key(), plan: "pro".into() }),
        seen_ms: Some(now_ms),
        bucket: ACCOUNT.into(),
        window: "month".into(),
        percent: Some(pct),
        resets_at: Some(reset_ms.div_euclid(1000)),
        reached,
    };
    let budget = VibeBudget { amount: initial, currency, reset_ms, seen_ms: now_ms };
    Ok(ParsedBilling { sub_payg, bud_payg, window, budget })
}
