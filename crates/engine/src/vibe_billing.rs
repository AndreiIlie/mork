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

// Keep only well-formed three-letter ASCII currency codes so malformed text never surfaces in UI or logs.
fn parse_currency(value: Option<&Value>) -> Option<String> {
    let trimmed = value.and_then(Value::as_str).map(str::trim)?;
    (trimmed.len() == 3 && trimmed.bytes().all(|b| b.is_ascii_alphabetic())).then(|| trimmed.to_ascii_uppercase())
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
    let currency = parse_currency(detail.get("currency"));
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

#[cfg(test)]
mod tests {
    // why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
    #![allow(clippy::unwrap_used)]

    use std::io::{Read, Write};
    use std::net::TcpListener;

    use serde_json::json;

    use super::*;
    use crate::vibe_login::StoredTenant;

    const NOW: i64 = 1_800_000_000_000;
    const RESET_ISO: &str = "2027-02-01T00:00:00Z";

    fn sample_bundle() -> OidcBundle {
        OidcBundle {
            issuer: ISSUER.into(),
            client_id: "cid".into(),
            audience: API_BASE.into(),
            subject: "user-1".into(),
            id_token: "SENTINEL-vibe-id-token-99".into(),
            tenant: Some(StoredTenant {
                organization_id: "org-1".into(),
                workspace_id: "ws-1".into(),
                selection: String::new(),
            }),
        }
    }

    fn sample_account() -> AccountRead {
        AccountRead {
            organization_id: "org-1".into(),
            workspace_id: "ws-1".into(),
            plan_name: "INDIVIDUAL".into(),
            budget_payg_enabled: Some(false),
        }
    }

    fn sample_identity() -> VibeIdentity {
        VibeIdentity { account_id: "user-1".into(), organization_id: "org-1".into(), workspace_id: "ws-1".into() }
    }

    #[test]
    fn parse_account_read_and_check_identity_enforce_pro_oidc_and_tenant_binding() {
        let ok = json!({
            "account": {
                "status": "ready",
                "plan": {"kind": "chat", "name": "INDIVIDUAL", "title": "Pro"},
                "organizationId": "org-1",
                "workspaceId": "ws-1",
                "budget": {"usagePercentage": 12.0, "resetAt": RESET_ISO, "paygEnabled": false}
            }
        });
        let parsed = parse_account_read(&ok).unwrap();
        assert_eq!(parsed, sample_account());
        assert_eq!(check_identity(&sample_bundle(), &parsed).unwrap(), sample_identity());

        let unauth = json!({"account": {"status": "unauthorized"}});
        assert_eq!(parse_account_read(&unauth).unwrap_err().0, VibeAuth::Expired);
        let missing = json!({"account": {"status": "missing_key"}});
        assert_eq!(parse_account_read(&missing).unwrap_err().0, VibeAuth::Missing);
        let api_key = json!({
            "account": {
                "status": "ready", "apiKey": {"preview": "xxxx", "scope": "vibe"},
                "plan": {"kind": "chat", "name": "INDIVIDUAL"}, "organizationId": "org-1", "workspaceId": "ws-1"
            }
        });
        assert_eq!(parse_account_read(&api_key).unwrap_err().0, VibeAuth::Unavailable);
        let free = json!({
            "account": {
                "status": "ready", "plan": {"kind": "chat", "name": "FREE"},
                "organizationId": "org-1", "workspaceId": "ws-1"
            }
        });
        assert_eq!(parse_account_read(&free).unwrap_err().0, VibeAuth::NotPro);
        let api_plan = json!({
            "account": {
                "status": "ready", "plan": {"kind": "api", "name": "PAYG"},
                "organizationId": "org-1", "workspaceId": "ws-1"
            }
        });
        assert_eq!(parse_account_read(&api_plan).unwrap_err().0, VibeAuth::NotPro);

        let mut bad_origin = sample_bundle();
        bad_origin.audience = "https://evil.invalid".into();
        assert_eq!(check_identity(&bad_origin, &parsed).unwrap_err().0, VibeAuth::Unavailable);

        let mut mismatch = sample_bundle();
        mismatch.tenant = Some(StoredTenant {
            organization_id: "org-other".into(),
            workspace_id: "ws-1".into(),
            selection: String::new(),
        });
        assert_eq!(check_identity(&mismatch, &parsed).unwrap_err().0, VibeAuth::IdentityChanged);

        let mut no_tenant = sample_bundle();
        no_tenant.tenant = None;
        assert_eq!(check_identity(&no_tenant, &parsed).unwrap_err().0, VibeAuth::Unavailable);

        let mut empty_ws = sample_bundle();
        empty_ws.tenant = Some(StoredTenant {
            organization_id: "org-1".into(),
            workspace_id: String::new(),
            selection: String::new(),
        });
        assert_eq!(check_identity(&empty_ws, &parsed).unwrap_err().0, VibeAuth::Unavailable);
    }

    #[test]
    fn evaluate_checks_pro_payg_budget_and_exhaustion() {
        let acc = sample_account();
        let id = sample_identity();
        let reset_secs = mork_core::state::names::rfc3339_ms(RESET_ISO).unwrap().div_euclid(1000);
        // Either explicit false with the other null passes; both false passes.
        for (sub_p, bud_p) in [(json!(false), json!(null)), (json!(null), json!(false)), (json!(false), json!(false))] {
            let sub = json!({"plan_name": "INDIVIDUAL", "vibe_payg_enabled": sub_p}).to_string();
            let bud = json!({
                "vibe_budget": {
                    "usage_percentage": 34.6, "initial_budget": 100.0, "currency": "USD", "reset_at": RESET_ISO, "payg_enabled": bud_p
                }
            })
            .to_string();
            let BillingOutcome::Ready { identity, window, budget } = evaluate(&acc, &id, 200, &sub, 200, &bud, NOW)
            else {
                panic!("expected Ready for {sub_p}/{bud_p}");
            };
            assert_eq!(identity, id);
            assert_eq!(window.percent, Some(35));
            assert_eq!(window.resets_at, Some(reset_secs));
            assert!(!window.reached);
            assert_eq!(window.account.as_ref().map(|a| a.id.as_str()), Some(id.key().as_str()));
            assert_eq!(budget.amount, 100.0);
            assert_eq!(budget.currency.as_deref(), Some("USD"));
            assert_eq!(budget.reset_ms, mork_core::state::names::rfc3339_ms(RESET_ISO).unwrap());
            assert_eq!(budget.seen_ms, NOW);
        }

        // Plain decimal strings work for both initial_budget and usage_percentage; valid 3-letter currencies normalize.
        let sub_ok = json!({"plan_name": "INDIVIDUAL", "vibe_payg_enabled": false}).to_string();
        for (raw_cur, expected_cur) in [
            (json!("USD"), Some("USD")),
            (json!(" eur "), Some("EUR")),
            (json!("jpy"), Some("JPY")),
            (json!(null), None),
            (json!(""), None),
            (json!("US"), None),
            (json!("USDD"), None),
            (json!("US1"), None),
            (json!("BAD-SECRET"), None),
            (json!(123), None),
        ] {
            let bud_str = json!({
                "vibe_budget": {
                    "usage_percentage": "25.4", "initial_budget": "255.00", "currency": raw_cur, "reset_at": RESET_ISO, "payg_enabled": false
                }
            })
            .to_string();
            let BillingOutcome::Ready { window, budget, .. } = evaluate(&acc, &id, 200, &sub_ok, 200, &bud_str, NOW)
            else {
                panic!("expected Ready for currency {raw_cur}");
            };
            assert_eq!(window.percent, Some(25));
            assert_eq!(budget.amount, 255.0);
            assert_eq!(budget.currency.as_deref(), expected_cur);
        }

        // Malformed decimal strings, signs, exponents, NaN, inf, subnormal, and rate-overflow budgets fail closed.
        for bad_amt in [
            json!("+100"),
            json!("-10"),
            json!(" 100"),
            json!("1e2"),
            json!("NaN"),
            json!("inf"),
            json!("Infinity"),
            json!(".5"),
            json!("5."),
            json!("0"),
            json!(0.0),
            json!(-1.0),
            json!(1e-307),
            json!(1e-310),
        ] {
            let bud_bad = json!({
                "vibe_budget": {
                    "usage_percentage": 10.0, "initial_budget": bad_amt, "currency": "USD", "reset_at": RESET_ISO, "payg_enabled": false
                }
            })
            .to_string();
            assert!(
                matches!(
                    evaluate(&acc, &id, 200, &sub_ok, 200, &bud_bad, NOW),
                    BillingOutcome::Failed { auth: VibeAuth::Unavailable, .. }
                ),
                "expected Unavailable for initial_budget {bad_amt}"
            );
        }
        for bad_pct in [json!("+10"), json!("-1"), json!(" 10"), json!("1e1"), json!("NaN"), json!("inf")] {
            let bud_bad = json!({
                "vibe_budget": {
                    "usage_percentage": bad_pct, "initial_budget": 100.0, "currency": "USD", "reset_at": RESET_ISO, "payg_enabled": false
                }
            })
            .to_string();
            assert!(
                matches!(
                    evaluate(&acc, &id, 200, &sub_ok, 200, &bud_bad, NOW),
                    BillingOutcome::Failed { auth: VibeAuth::Unavailable, .. }
                ),
                "expected Unavailable for usage_percentage {bad_pct}"
            );
        }

        // Sub-100% fractional usage must never round up to 100% or report exhaustion prematurely.
        for near_full in [99.5, 99.9] {
            let bud_near = json!({
                "vibe_budget": {
                    "usage_percentage": near_full, "initial_budget": 100.0, "currency": "USD", "reset_at": RESET_ISO, "payg_enabled": false
                }
            })
            .to_string();
            let BillingOutcome::Ready { window, .. } = evaluate(&acc, &id, 200, &sub_ok, 200, &bud_near, NOW) else {
                panic!("expected Ready for {near_full}");
            };
            assert_eq!(window.percent, Some(99));
            assert!(!window.reached, "{near_full}% must not be marked reached");
        }

        // Exhausted (>= 100%) still returns Ready with reached = true so core closes quota cleanly.
        let bud_full = json!({
            "vibe_budget": {"usage_percentage": 100.0, "initial_budget": 100.0, "currency": "USD", "reset_at": RESET_ISO, "payg_enabled": false}
        })
        .to_string();
        let BillingOutcome::Ready { window, .. } = evaluate(&acc, &id, 200, &sub_ok, 200, &bud_full, NOW) else {
            panic!("expected Ready exhausted");
        };
        assert!(window.reached && window.percent == Some(100));

        // Any true PAYG field (or conflict with false) -> PaygBlocked.
        for (sub_p, bud_p) in [(json!(true), json!(false)), (json!(false), json!(true)), (json!(true), json!(null))] {
            let sub = json!({"plan_name": "INDIVIDUAL", "vibe_payg_enabled": sub_p}).to_string();
            let bud = json!({
                "vibe_budget": {"usage_percentage": 10.0, "initial_budget": 100.0, "currency": "USD", "reset_at": RESET_ISO, "payg_enabled": bud_p}
            })
            .to_string();
            assert!(matches!(
                evaluate(&acc, &id, 200, &sub, 200, &bud, NOW),
                BillingOutcome::Failed { auth: VibeAuth::PaygBlocked, .. }
            ));
        }

        // Missing both PAYG fields, malformed PAYG, non-positive initial_budget, negative usage, expired reset -> Unavailable.
        let cases = [
            (
                json!({"plan_name": "INDIVIDUAL"}).to_string(),
                json!({"vibe_budget": {"usage_percentage": 10.0, "initial_budget": 100.0, "currency": "USD", "reset_at": RESET_ISO}})
                    .to_string(),
                VibeAuth::Unavailable,
            ),
            (
                json!({"plan_name": "INDIVIDUAL", "vibe_payg_enabled": "false"}).to_string(),
                json!({"vibe_budget": {"usage_percentage": 10.0, "initial_budget": 100.0, "currency": "USD", "reset_at": RESET_ISO, "payg_enabled": false}}).to_string(),
                VibeAuth::Unavailable,
            ),
            (
                sub_ok.clone(),
                json!({"vibe_budget": {"usage_percentage": 10.0, "initial_budget": 0.0, "currency": "USD", "reset_at": RESET_ISO, "payg_enabled": false}}).to_string(),
                VibeAuth::Unavailable,
            ),
            (
                sub_ok.clone(),
                json!({"vibe_budget": {"usage_percentage": -1.0, "initial_budget": 100.0, "currency": "USD", "reset_at": RESET_ISO, "payg_enabled": false}}).to_string(),
                VibeAuth::Unavailable,
            ),
            (
                sub_ok.clone(),
                json!({"vibe_budget": {"usage_percentage": 10.0, "initial_budget": 100.0, "currency": "USD", "reset_at": "2020-01-01T00:00:00Z", "payg_enabled": false}}).to_string(),
                VibeAuth::Unavailable,
            ),
            (
                json!({"plan_name": "FREE", "vibe_payg_enabled": false}).to_string(),
                json!({"vibe_budget": {"usage_percentage": 10.0, "initial_budget": 100.0, "currency": "USD", "reset_at": RESET_ISO, "payg_enabled": false}}).to_string(),
                VibeAuth::NotPro,
            ),
            (
                json!({"plan_name": "TEAM", "vibe_payg_enabled": false}).to_string(),
                json!({"vibe_budget": {"usage_percentage": 10.0, "initial_budget": 100.0, "currency": "USD", "reset_at": RESET_ISO, "payg_enabled": false}}).to_string(),
                VibeAuth::NotPro,
            ),
        ];
        for (sub, bud, expected) in cases {
            let out = evaluate(&acc, &id, 200, &sub, 200, &bud, NOW);
            assert!(matches!(out, BillingOutcome::Failed { auth, .. } if auth == expected), "{out:?}");
        }
    }

    fn serve_once(responses: Vec<(u16, &'static str, String)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut reqs = Vec::new();
            for (status, extra_hdr, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap();
                reqs.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra_hdr}Connection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
            reqs
        });
        (addr, handle)
    }

    #[test]
    fn fetch_from_sends_fixed_headers_refuses_redirects_and_leaks_no_secret() {
        let bundle = sample_bundle();
        let acc = sample_account();
        let id = sample_identity();
        let sub = json!({"plan_name": "INDIVIDUAL", "vibe_payg_enabled": false}).to_string();
        let bud = json!({
            "vibe_budget": {"usage_percentage": 20.0, "initial_budget": 100.0, "reset_at": RESET_ISO, "payg_enabled": false}
        })
        .to_string();
        let (base, handle) = serve_once(vec![(200, "", sub), (200, "", bud)]);
        let out = fetch_from(&base, &bundle, &acc, &id, NOW);
        let reqs = handle.join().unwrap();
        assert!(matches!(out, BillingOutcome::Ready { .. }), "{out:?}");
        assert_eq!(reqs.len(), 2);
        assert!(reqs[0].starts_with("GET /v1/billing/subscription HTTP/1.1"));
        assert!(reqs[1].starts_with("GET /v1/billing/budget HTTP/1.1"));
        for r in &reqs {
            let lower = r.to_ascii_lowercase();
            assert!(r.contains("Bearer SENTINEL-vibe-id-token-99"), "{r}");
            assert!(lower.contains("x-external-organization-id: org-1"), "{r}");
            assert!(lower.contains("x-external-workspace-id: ws-1"), "{r}");
        }

        // Redirects are disabled: 302 must fail closed without following.
        let (base, handle) = serve_once(vec![(302, "Location: http://127.0.0.1:1/steal\r\n", String::new())]);
        let redir = fetch_from(&base, &bundle, &acc, &id, NOW);
        handle.join().unwrap();
        let BillingOutcome::Failed { auth, detail } = redir else { panic!("expected failure") };
        assert_eq!(auth, VibeAuth::Unavailable);
        assert!(detail.contains("redirect") && !detail.contains("SENTINEL"), "{detail}");

        // 401 maps to Expired; 403 maps to Unavailable; no token or payload in detail.
        let (base, handle) = serve_once(vec![(401, "", "secret-body-xyz".into())]);
        let unauth = fetch_from(&base, &bundle, &acc, &id, NOW);
        handle.join().unwrap();
        let BillingOutcome::Failed { auth, detail } = unauth else { panic!("expected failure") };
        assert_eq!(auth, VibeAuth::Expired);
        assert!(!detail.contains("secret-body-xyz") && !detail.contains("SENTINEL"), "{detail}");

        let (base, handle) =
            serve_once(vec![(200, "", json!({"plan_name": "INDIVIDUAL"}).to_string()), (403, "", "denied".into())]);
        let denied = fetch_from(&base, &bundle, &acc, &id, NOW);
        handle.join().unwrap();
        let BillingOutcome::Failed { auth, detail } = denied else { panic!("expected failure") };
        assert_eq!(auth, VibeAuth::Unavailable);
        assert!(detail.contains("403") && !detail.contains("denied"), "{detail}");
    }
}
