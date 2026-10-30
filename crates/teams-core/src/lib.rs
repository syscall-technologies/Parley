//! Protocol client for Microsoft Teams' internal APIs (auth, chat, realtime, presence).

pub mod auth;
pub mod authz;
pub mod chat;
pub mod csa;
mod de;
pub mod error;
pub mod mt;
mod secret;
pub mod session;

pub use error::{Error, Result};
pub use session::Session;
