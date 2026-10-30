//! Avatars: profile picture when available, initials otherwise.

use gpui::{ImageSource, SharedString};
use gpui_component::avatar::Avatar;

use crate::backend::Backend;

/// Initials source: drops words without letters or digits ("DevOps - Sync" → "DevOps Sync").
pub fn initials_name(name: &str) -> SharedString {
    name.split_whitespace()
        .filter(|w| w.chars().next().is_some_and(char::is_alphanumeric))
        .collect::<Vec<_>>()
        .join(" ")
        .into()
}

/// A person's avatar. The picture downloads in the background on first use;
/// the window re-renders when it arrives.
pub fn person(backend: &Backend, mri: Option<&str>, name: &str) -> Avatar {
    let avatar = Avatar::new().name(initials_name(name));
    match mri.and_then(|m| backend.avatar(m, name)) {
        Some(image) => avatar.src(ImageSource::Image(image)),
        None => avatar,
    }
}
