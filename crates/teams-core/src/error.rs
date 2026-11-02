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
}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoked_grant_needs_sign_in() {
        let aad = |e: &str| Error::Aad { error: e.into(), description: String::new() };
        assert!(aad("invalid_grant").needs_sign_in());
        assert!(aad("interaction_required").needs_sign_in());
        assert!(!aad("temporarily_unavailable").needs_sign_in());
        assert!(!Error::Status("token", 503, String::new()).needs_sign_in());
    }
}
