//! Protocol client for Microsoft Teams' internal APIs (auth, chat, realtime, presence).

pub mod activity;
pub mod ams;
pub mod auth;
pub mod authz;
pub mod calendar;
pub mod calling;
pub mod calls;
pub mod chat;
pub mod csa;
mod de;
pub mod emoji;
pub mod error;
pub mod mt;
pub mod notifications;
pub mod presence;
pub mod search;
pub mod richtext;
mod secret;
pub mod session;
pub mod trouter;
pub mod video;

pub use error::{Error, Result};
pub use session::Session;
