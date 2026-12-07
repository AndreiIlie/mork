use std::time::Duration;

use semver::Version;
use serde::Deserialize;

const BODY_LIMIT: u64 = 8 * 1024;

#[derive(Debug)]
pub(super) struct Release {
    pub version: Version,
    pub url: String,
}

#[derive(Deserialize)]
struct Answer {
    latest: String,
    url: String,
}

pub(super) fn request_url(url: &str) -> bool {
    crate::config_checks::web_url(url) && url.parse::<ureq::http::Uri>().is_ok()
}

pub(super) fn read(url: &str, tag: Option<&str>) -> Result<Option<Release>, String> {
    let installed = tag.map(parse_version).transpose().map_err(|e| format!("invalid installed version: {e}"))?;
    let version = installed.as_ref().map_or_else(|| "0.0.0-source".into(), Version::to_string);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into();
    let mut response =
        agent.get(url).header("User-Agent", format!("mork/{version}")).call().map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(format!("the update endpoint answered HTTP {status}"));
    }
    let body = response.body_mut().with_config().limit(BODY_LIMIT).read_to_string().map_err(|e| e.to_string())?;
    parse_response(&body, installed.as_ref())
}

fn parse_version(tag: &str) -> Result<Version, semver::Error> {
    Version::parse(tag.strip_prefix('v').unwrap_or(tag))
}

fn parse_response(body: &str, installed: Option<&Version>) -> Result<Option<Release>, String> {
    let Answer { latest, url } = serde_json::from_str(body).map_err(|e| format!("invalid update response: {e}"))?;
    let version = parse_version(&latest).map_err(|e| format!("invalid latest version: {e}"))?;
    // Main inserts the link into a Markdown destination delimited by angle brackets.
    if !crate::config_checks::web_url(&url) || url.contains(['<', '>', '\\']) {
        return Err("the update response has an invalid release URL".into());
    }
    Ok(installed.filter(|installed| version.cmp_precedence(installed).is_gt()).map(|_| Release { version, url }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_response_requires_json_with_a_version_and_browser_link() {
        for body in [
            "{",
            r#"{"latest":"v1.0.0"}"#,
            r#"{"latest":2,"url":"https://mork.sh/releases"}"#,
            r#"{"latest":"v01.0.0","url":"https://mork.sh/releases"}"#,
            r#"{"latest":"v1.0.0","url":"javascript:alert(1)"}"#,
            r#"{"latest":"v1.0.0","url":"https:///releases"}"#,
            r#"{"latest":"v1.0.0","url":"https://mork.sh/releases>"}"#,
        ] {
            assert!(parse_response(body, None).is_err(), "{body}");
        }
    }

    #[test]
    fn update_response_only_announces_newer_tagged_releases_by_semver_precedence() {
        let body = r#"{"latest":"v1.10.0+build.2","url":"https://mork.sh/releases"}"#;
        let expected = parse_version("1.10.0+build.2").unwrap();
        for installed in ["v1.9.9", "1.10.0-rc.2"] {
            let release = parse_response(body, Some(&parse_version(installed).unwrap())).unwrap().unwrap();
            assert_eq!(release.version, expected);
            assert_eq!(release.url, "https://mork.sh/releases");
        }
        for installed in ["v1.10.0", "1.10.0+build.1", "1.11.0"] {
            assert!(parse_response(body, Some(&parse_version(installed).unwrap())).unwrap().is_none());
        }
        assert!(parse_response(body, None).unwrap().is_none());
    }
}
