//! Entra ID (AAD) OAuth for the Teams first-party native client.
//!
//! One refresh token (FOCI) is redeemed for an access token per audience
//! (`api.spaces.skype.com`, `chatsvcagg.teams.microsoft.com`, ...).

use std::time::{Duration, Instant, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{Error, Result};

/// Microsoft Teams desktop client (public, first-party, FOCI family).
pub const CLIENT_ID: &str = "1fec8e78-bce4-4aaf-ab1b-5451cc387264";
pub const REDIRECT_URI: &str = "https://login.microsoftonline.com/common/oauth2/nativeclient";
const LOGIN: &str = "https://login.microsoftonline.com";

pub mod scope {
    pub const SKYPE: &str = "https://api.spaces.skype.com/.default";
    pub const CHATSVCAGG: &str = "https://chatsvcagg.teams.microsoft.com/.default";
    pub const PRESENCE: &str = "https://presence.teams.microsoft.com/.default";
    pub const IC3: &str = "https://ic3.teams.office.com/.default";
    pub const GRAPH: &str = "https://graph.microsoft.com/.default";
}

fn with_oidc(scope: &str) -> String {
    format!("{scope} openid profile offline_access")
}

pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    pub fn new() -> Self {
        let verifier = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Self { verifier, challenge }
    }
}

/// URL to load in the login webview. The flow ends with a navigation to
/// `REDIRECT_URI?code=...` (or `?error=...`), which the webview intercepts.
pub fn authorize_url(pkce: &Pkce) -> String {
    let mut url = url::Url::parse(&format!("{LOGIN}/organizations/oauth2/v2.0/authorize")).unwrap();
    url.query_pairs_mut()
        .append_pair("client_id", CLIENT_ID)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", REDIRECT_URI)
        .append_pair("response_mode", "query")
        .append_pair("scope", &with_oidc(scope::SKYPE))
        .append_pair("code_challenge", &pkce.challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("prompt", "select_account");
    url.into()
}

/// Outcome of a navigation inside the login webview.
pub enum Redirect {
    Code(String),
    Error(Error),
}

/// Returns `Some` once the webview navigates to the native-client redirect.
pub fn parse_redirect(url: &str) -> Option<Redirect> {
    if !url.starts_with(REDIRECT_URI) {
        return None;
    }
    let url = url::Url::parse(url).ok()?;
    let get = |k: &str| url.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    Some(match get("code") {
        Some(code) => Redirect::Code(code),
        None => Redirect::Error(Error::Aad {
            error: get("error").unwrap_or_else(|| "unknown".into()),
            description: get("error_description").unwrap_or_default(),
        }),
    })
}

#[derive(Debug, Clone)]
pub struct AccessToken {
    pub token: String,
    /// Wall-clock time: `Instant` stops while the Mac sleeps, so a token would
    /// still look fresh after waking up from a night's sleep.
    pub expires_at: SystemTime,
}

impl AccessToken {
    /// Considered expired 5 minutes early so in-flight requests don't race expiry.
    pub fn is_fresh(&self) -> bool {
        SystemTime::now() + Duration::from_secs(300) < self.expires_at
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
    id_token: Option<String>,
}

#[derive(Deserialize)]
struct AadError {
    error: String,
    #[serde(default)]
    error_description: String,
}

pub struct Grant {
    pub access: AccessToken,
    pub refresh_token: Option<String>,
    pub claims: Option<IdClaims>,
}

/// Unverified ID-token claims; only used for display and tenant routing.
#[derive(Debug, Clone, Deserialize)]
pub struct IdClaims {
    pub tid: String,
    pub oid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub preferred_username: String,
}

fn decode_claims(id_token: &str) -> Option<IdClaims> {
    let payload = id_token.split('.').nth(1)?;
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?).ok()
}

async fn token_request(http: &reqwest::Client, tenant: &str, form: &[(&str, &str)]) -> Result<Grant> {
    let resp = http
        .post(format!("{LOGIN}/{tenant}/oauth2/v2.0/token"))
        .form(form)
        .send()
        .await?;
    let status = resp.status();
    let body = resp.bytes().await?;
    if !status.is_success() {
        return Err(match serde_json::from_slice::<AadError>(&body) {
            Ok(e) => Error::Aad { error: e.error, description: e.error_description },
            Err(_) => Error::Status("token", status.as_u16(), String::from_utf8_lossy(&body).into()),
        });
    }
    let t: TokenResponse = serde_json::from_slice(&body)?;
    Ok(Grant {
        access: AccessToken {
            token: t.access_token,
            expires_at: SystemTime::now() + Duration::from_secs(t.expires_in),
        },
        refresh_token: t.refresh_token,
        claims: t.id_token.as_deref().and_then(decode_claims),
    })
}

pub async fn exchange_code(http: &reqwest::Client, code: &str, pkce: &Pkce) -> Result<Grant> {
    token_request(
        http,
        "organizations",
        &[
            ("client_id", CLIENT_ID),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", REDIRECT_URI),
            ("code_verifier", &pkce.verifier),
            ("scope", &with_oidc(scope::SKYPE)),
        ],
    )
    .await
}

/// Redeems the refresh token for `scope`. The response may rotate the refresh token.
pub async fn refresh(http: &reqwest::Client, tenant: &str, refresh_token: &str, scope: &str) -> Result<Grant> {
    token_request(
        http,
        tenant,
        &[
            ("client_id", CLIENT_ID),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", &with_oidc(scope)),
        ],
    )
    .await
}

#[derive(Debug, Deserialize)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
    pub message: String,
}

/// Fallback login: user enters a code at https://microsoft.com/devicelogin.
pub async fn device_code_start(http: &reqwest::Client) -> Result<DeviceCode> {
    let resp = http
        .post(format!("{LOGIN}/organizations/oauth2/v2.0/devicecode"))
        .form(&[("client_id", CLIENT_ID), ("scope", &with_oidc(scope::SKYPE))])
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("devicecode", status.as_u16(), resp.text().await?));
    }
    Ok(resp.json().await?)
}

pub async fn device_code_poll(http: &reqwest::Client, dc: &DeviceCode) -> Result<Grant> {
    let deadline = Instant::now() + Duration::from_secs(dc.expires_in);
    let mut interval = Duration::from_secs(dc.interval.max(1));
    loop {
        tokio::time::sleep(interval).await;
        let res = token_request(
            http,
            "organizations",
            &[
                ("client_id", CLIENT_ID),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", &dc.device_code),
            ],
        )
        .await;
        match res {
            Err(Error::Aad { error, .. }) if error == "authorization_pending" && Instant::now() < deadline => {}
            Err(Error::Aad { error, .. }) if error == "slow_down" => interval += Duration::from_secs(5),
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_freshness_uses_wall_clock() {
        let token = |expires_at| AccessToken { token: String::new(), expires_at };
        let now = SystemTime::now();
        assert!(token(now + Duration::from_secs(3600)).is_fresh());
        assert!(!token(now + Duration::from_secs(60)).is_fresh());
        assert!(!token(now - Duration::from_secs(3600)).is_fresh());
    }

    #[test]
    fn redirect_with_code() {
        let r = parse_redirect(&format!("{REDIRECT_URI}?code=abc&session_state=x"));
        assert!(matches!(r, Some(Redirect::Code(c)) if c == "abc"));
    }

    #[test]
    fn redirect_with_error() {
        let r = parse_redirect(&format!("{REDIRECT_URI}?error=access_denied&error_description=AADSTS53003%3A+blocked"));
        assert!(matches!(r, Some(Redirect::Error(Error::Aad { error, description }))
            if error == "access_denied" && description.starts_with("AADSTS53003")));
    }

    #[test]
    fn other_urls_ignored() {
        assert!(parse_redirect("https://login.microsoftonline.com/common/login").is_none());
    }

    #[test]
    fn pkce_challenge_is_s256_of_verifier() {
        let p = Pkce::new();
        assert_eq!(p.challenge, URL_SAFE_NO_PAD.encode(Sha256::digest(p.verifier.as_bytes())));
        assert_eq!(p.verifier.len(), 43);
    }

    #[test]
    fn claims_decode() {
        let payload = URL_SAFE_NO_PAD.encode(r#"{"tid":"t","oid":"o","name":"N","preferred_username":"u@x"}"#);
        let c = decode_claims(&format!("h.{payload}.s")).unwrap();
        assert_eq!((c.tid.as_str(), c.oid.as_str(), c.name.as_str()), ("t", "o", "N"));
    }
}
