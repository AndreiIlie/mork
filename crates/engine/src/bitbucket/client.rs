use std::time::Duration;

use serde_json::Value;
use ureq::http::{Uri, uri::Scheme};

/// One repository's API.
#[derive(Debug, Clone)]
pub struct Repo {
    pub workspace: String,
    pub slug: String,
    /// The `Authorization` header's value.
    pub header: String,
}

/// An answer: status, body (JSON, or a string), `Location`.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub body: Value,
    pub location: Option<String>,
}

impl Answer {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Bitbucket's own words for a refusal.
    pub fn words(&self) -> String {
        self.body
            .pointer("/error/message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| self.body.as_str().map(str::to_owned))
            .unwrap_or_else(|| self.body.to_string())
    }
}

/// A call that got no usable answer: Bitbucket unreachable, or an answer of refusal.
#[derive(Debug)]
pub enum BitbucketError {
    Unreachable(Box<ureq::Error>),
    /// A status outside 2xx, with Bitbucket's body.
    Answered(Answer),
    InvalidApiLink,
}

impl std::fmt::Display for BitbucketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(e) => write!(f, "Bitbucket couldn't be reached: {e}"),
            Self::Answered(a) => write!(f, "Bitbucket answered {}: {}", a.status, a.words()),
            Self::InvalidApiLink => {
                write!(f, "Bitbucket returned a link outside its HTTPS API origin or an invalid URL")
            }
        }
    }
}

impl std::error::Error for BitbucketError {}

const API_ORIGIN: &str = "https://api.bitbucket.org";

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into()
}

fn answer(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Answer, BitbucketError> {
    let mut resp = r.map_err(|e| BitbucketError::Unreachable(Box::new(e)))?;
    let status = resp.status().as_u16();
    let location = resp.headers().get("Location").and_then(|v| v.to_str().ok()).map(str::to_owned);
    let text = resp.body_mut().read_to_string().unwrap_or_default();
    let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
    Ok(Answer { status, body, location })
}

fn api_link(link: &str) -> Result<Uri, BitbucketError> {
    let uri: Uri = if link.starts_with('/') && !link.starts_with("//") {
        format!("{API_ORIGIN}{link}").parse()
    } else {
        link.parse()
    }
    .map_err(|_| BitbucketError::InvalidApiLink)?;
    let allowed = uri.scheme() == Some(&Scheme::HTTPS)
        && uri.authority().is_some_and(|authority| {
            let host = authority.host();
            host.eq_ignore_ascii_case("api.bitbucket.org")
                && !authority.as_str().contains('@')
                && (authority.as_str().len() == host.len() || authority.port_u16() == Some(443))
        });
    if allowed { Ok(uri) } else { Err(BitbucketError::InvalidApiLink) }
}

impl Repo {
    fn url(&self, path: &str) -> String {
        format!("{API_ORIGIN}/2.0/repositories/{}/{}{path}", self.workspace, self.slug)
    }

    /// A GET of a path under the repository.
    pub fn get(&self, path: &str) -> Result<Answer, BitbucketError> {
        answer(agent().get(&self.url(path)).header("Authorization", &self.header).call())
    }

    /// Follows an API response link only after checking where the token would go.
    pub fn get_link(&self, link: &str) -> Result<Answer, BitbucketError> {
        let uri = api_link(link)?;
        answer(agent().get(uri).header("Authorization", &self.header).call())
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Answer, BitbucketError> {
        answer(
            agent()
                .post(&self.url(path))
                .header("Authorization", &self.header)
                .header("Content-Type", "application/json")
                .send(body.to_string()),
        )
    }

    pub fn put(&self, path: &str, body: &Value) -> Result<Answer, BitbucketError> {
        answer(
            agent()
                .put(&self.url(path))
                .header("Authorization", &self.header)
                .header("Content-Type", "application/json")
                .send(body.to_string()),
        )
    }

    /// `GET /user`: the account the token acts as (F-B12).
    pub fn user(&self) -> Result<Answer, BitbucketError> {
        answer(agent().get(&format!("{API_ORIGIN}/2.0/user")).header("Authorization", &self.header).call())
    }

    /// Every page of a list, following `next` (at most 20 pages).
    pub fn all(&self, first: &str) -> Result<Vec<Value>, BitbucketError> {
        let mut out = Vec::new();
        let mut page = self.get(first)?;
        for n in 1..=20 {
            if !page.ok() {
                return Err(BitbucketError::Answered(page));
            }
            out.extend(page.body.get("values").and_then(Value::as_array).cloned().unwrap_or_default());
            let Some(next) = page.body.get("next").and_then(Value::as_str).filter(|_| n < 20) else { break };
            page = self.get_link(next)?;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_links_stay_on_the_https_api_origin() {
        for link in ["https://api.bitbucket.org/2.0/user", "https://API.BITBUCKET.ORG:443/2.0/user", "/2.0/user"] {
            assert!(api_link(link).is_ok(), "{link}");
        }
        for link in [
            "http://api.bitbucket.org/2.0/user",
            "https://api.bitbucket.org:444/2.0/user",
            "https://example.invalid/2.0/user",
            "https://someone@api.bitbucket.org/2.0/user",
            "//example.invalid/2.0/user",
            "https://api.bitbucket.org:/2.0/user",
        ] {
            assert!(matches!(api_link(link), Err(BitbucketError::InvalidApiLink)), "{link}");
        }
    }
}
