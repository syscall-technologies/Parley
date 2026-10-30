//! Protocol client for Microsoft Teams' internal APIs (auth, chat, realtime, presence).

pub mod auth;
pub mod authz;
pub mod error;
pub mod session;

pub use error::{Error, Result};
pub use session::Session;
