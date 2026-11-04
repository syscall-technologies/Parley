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
    pub message_layout: MessageLayout,
    /// Call devices by cpal id; `None` = the system default.
    pub mic_device: Option<String>,
    pub speaker_device: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { show_hidden_chats: false, theme: ThemePref::default(), show_resource_bar: true, notifications: true, notify_mentions_only: false, message_layout: MessageLayout::default(), mic_device: None, speaker_device: None }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

/// How chat messages are laid out (channel threads are always cards).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum MessageLayout {
    /// Like Teams: everyone left-aligned, no bubbles, ours marked by an accent bar.
    #[default]
    Teams,
    /// Ours right-aligned, everyone in bubbles.
    Bubbles,
}

impl gpui::Global for MessageLayout {}

impl MessageLayout {
    /// Makes `layout` the one conversations use. `MSTEAMS_DEBUG_LAYOUT=teams|bubbles`
    /// overrides it (screenshots, without touching saved settings).
    pub fn apply(self, cx: &mut gpui::App) {
        let layout = match std::env::var("MSTEAMS_DEBUG_LAYOUT").as_deref() {
            Ok("teams") => Self::Teams,
            Ok("bubbles") => Self::Bubbles,
            _ => self,
        };
        cx.set_global(layout);
    }

    pub fn current(cx: &gpui::App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
}
