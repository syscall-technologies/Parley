//! User preferences, stored in the local cache database.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Also list group chats Teams marks hidden (1:1 chats are always listed).
    pub show_hidden_chats: bool,
}
