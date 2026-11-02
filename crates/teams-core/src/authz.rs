//! Skypetoken exchange: the Teams-wide service token plus per-user service hosts.

use std::time::{Duration, SystemTime};

use serde::Deserialize;

use crate::{Error, Result};

const AUTHZ_URL: &str = "https://teams.microsoft.com/api/authsvc/v1.0/authz";

#[derive(Debug, Clone)]
pub struct SkypeToken {
    pub token: String,
    /// Wall-clock time, see [`crate::auth::AccessToken::expires_at`].
    pub expires_at: SystemTime,
    pub region: String,
    /// Service host map (`chatService`, `amsV2`, `middleTier`, `calling_*`, ...).
    /// Kept as raw JSON: it has dozens of keys and changes over time.
    pub region_gtms: serde_json::Map<String, serde_json::Value>,
}

impl SkypeToken {
    pub fn gtms(&self, key: &str) -> Option<&str> {
        self.region_gtms.get(key)?.as_str()
    }

    pub fn is_fresh(&self) -> bool {
        SystemTime::now() + Duration::from_secs(300) < self.expires_at
    }
}

#[derive(Deserialize)]
struct AuthzResponse {
    tokens: Tokens,
    #[serde(default)]
    region: String,
    #[serde(rename = "regionGtms", default)]
    region_gtms: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tokens {
    skype_token: String,
    expires_in: u64,
}

/// `spaces_token` is an access token for `api.spaces.skype.com`.
pub async fn authz(http: &reqwest::Client, spaces_token: &str) -> Result<SkypeToken> {
    let resp = http
        .post(AUTHZ_URL)
        .bearer_auth(spaces_token)
        .header("ms-teams-authz-type", "ExplicitLogin")
        .header(reqwest::header::CONTENT_LENGTH, "0")
        .send()
        .await?;
    let status = resp.status();
    let body = resp.bytes().await?;
    if !status.is_success() {
        return Err(Error::Status("authz", status.as_u16(), String::from_utf8_lossy(&body).into()));
    }
    let r: AuthzResponse = serde_json::from_slice(&body)?;
    Ok(SkypeToken {
        token: r.tokens.skype_token,
        expires_at: SystemTime::now() + Duration::from_secs(r.tokens.expires_in),
        region: r.region,
        region_gtms: r.region_gtms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skype_token_freshness_uses_wall_clock() {
        let token = |expires_at| SkypeToken { token: String::new(), expires_at, region: String::new(), region_gtms: Default::default() };
        let now = SystemTime::now();
        assert!(token(now + Duration::from_secs(3600)).is_fresh());
        assert!(!token(now - Duration::from_secs(3600)).is_fresh());
    }
}
