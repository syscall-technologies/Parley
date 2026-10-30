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
}

impl Default for Settings {
    fn default() -> Self {
        Self { show_hidden_chats: false, theme: ThemePref::default(), show_resource_bar: true }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}
