//! Teams look: brand purple accent and chat surfaces (light mode for now;
//! dark and high-contrast themes are on the parity list).

use gpui::{App, Hsla, rgb};
use gpui_component::Theme;

pub const BRAND: u32 = 0x5b5fc7;
const BRAND_HOVER: u32 = 0x4f52b2;
/// Conversation background; messages sit on it as bubbles.
pub const CHAT_BG: u32 = 0xf5f5f5;
pub const OWN_BUBBLE: u32 = 0xe8ebfa;
pub const OTHER_BUBBLE: u32 = 0xffffff;
const RAIL_BG: u32 = 0xebebeb;
const LIST_HOVER: u32 = 0xfafafa;

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

pub fn apply(cx: &mut App) {
    Theme::update(cx, |theme| {
        theme.primary = color(BRAND);
        theme.primary_hover = color(BRAND_HOVER);
        theme.link = color(BRAND);
        theme.link_hover = color(BRAND_HOVER);
        theme.ring = color(BRAND);
        theme.sidebar = color(RAIL_BG);
        theme.list_active = color(OTHER_BUBBLE);
        theme.list_hover = color(LIST_HOVER);
    });
}
