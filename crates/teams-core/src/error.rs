#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),
    /// Error returned by Entra ID (AAD), e.g. `invalid_grant` / AADSTS53003.
    #[error("{error}: {description}")]
    Aad { error: String, description: String },
    #[error("{0} returned HTTP {1}: {2}")]
    Status(&'static str, u16, String),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("keychain: {0}")]
    Keyring(#[from] keyring::Error),
    #[error("not logged in")]
    NotLoggedIn,
    #[error("{0}")]
    Other(String),
}

impl Error {
    /// The refresh token was revoked or needs a new interactive sign-in
    /// (password change, admin revoke, sign-in frequency policy): retrying won't help.
    pub fn needs_sign_in(&self) -> bool {
        match self {
            Error::Aad { error, .. } => error == "invalid_grant" || error == "interaction_required",
            Error::NotLoggedIn => true,
            _ => false,
        }
    }

    /// Worth retrying quietly: the network failed (DNS, TLS, reset, timeout, e.g. after sleep
    /// or a network change) or the service is busy (5xx, 429).
    pub fn is_transient(&self) -> bool {
        let busy = |code: u16| code == 429 || (500..600).contains(&code);
        match self {
            Error::Http(e) => e.is_connect() || e.is_timeout() || e.is_request() || e.status().is_some_and(|s| busy(s.as_u16())),
            Error::Status(_, code, _) => busy(*code),
            _ => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_errors() {
        let status = |code| Error::Status("csa sidebar", code, String::new());
        assert!(status(503).is_transient());
        assert!(status(429).is_transient());
        assert!(!status(401).is_transient());
        assert!(!status(403).is_transient());
        assert!(!Error::Other("x".into()).is_transient());
        assert!(!Error::Json(serde_json::from_str::<u8>("x").unwrap_err()).is_transient());
    }

    #[test]
    fn revoked_grant_needs_sign_in() {
        let aad = |e: &str| Error::Aad { error: e.into(), description: String::new() };
        assert!(aad("invalid_grant").needs_sign_in());
        assert!(aad("interaction_required").needs_sign_in());
        assert!(!aad("temporarily_unavailable").needs_sign_in());
        assert!(!Error::Status("token", 503, String::new()).needs_sign_in());
    }
}
