//! Protocol client for Microsoft Teams' internal APIs (auth, chat, realtime, presence).

pub mod activity;
pub mod ams;
pub mod auth;
pub mod authz;
pub mod calendar;
pub mod calling;
pub mod calls;
pub mod cards;
pub mod chat;
pub mod csa;
mod de;
pub mod emoji;
pub mod error;
pub mod funstuff;
pub mod migrate;
pub mod mt;
pub mod notifications;
pub mod presence;
pub mod search;
pub mod teams;
pub mod richtext;
mod secret;
pub mod session;
pub mod trouter;
pub mod video;

pub use error::{Error, Result};
pub use session::Session;

/// The app's folder name under ~/Library/Application Support and ~/Library/Caches.
pub const APP_DIR: &str = "Parley";

/// ~/Library/Application Support/Parley: the cache (with the settings) and the dev meeting file.
pub fn data_dir() -> std::path::PathBuf {
    dirs::data_dir().unwrap_or_else(std::env::temp_dir).join(APP_DIR)
}
