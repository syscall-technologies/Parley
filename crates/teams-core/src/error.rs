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

pub type Result<T> = std::result::Result<T, Error>;
