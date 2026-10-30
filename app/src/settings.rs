//! User preferences, stored in the local cache database.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Also list group chats Teams marks hidden (1:1 chats are always listed).
    pub show_hidden_chats: bool,
    pub theme: ThemePref,
    /// CPU/RAM usage bar at the bottom of the window.
    pub show_resource_bar: bool,
    /// Desktop banners for new messages.
    pub notifications: bool,
    /// Banners only for @mentions and 1:1 chats.
    pub notify_mentions_only: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { show_hidden_chats: false, theme: ThemePref::default(), show_resource_bar: true, notifications: true, notify_mentions_only: false }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}
