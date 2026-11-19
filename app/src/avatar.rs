//! Avatars: profile picture when available, initials otherwise.

use gpui::{ImageSource, SharedString, Styled, rems};
use gpui_component::avatar::Avatar;
use gpui_component::{Sizable, Size};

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

/// `avatar` at `size` rems (`theme::AVATAR_*`, so it follows the zoom). The nearest named size
/// picks the initials' text size; a custom `Size::Size` would clip them to one letter.
pub fn sized(avatar: Avatar, size: f32) -> Avatar {
    let initials = if size <= 1.5 { Size::XSmall } else if size <= 2. { Size::Small } else { Size::Medium };
    avatar.with_size(initials).size(rems(size))
}
