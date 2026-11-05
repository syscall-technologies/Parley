//! Teams look: brand purple accent and chat surfaces, light and dark.

use gpui::{App, Hsla, Window, WindowAppearance, rgb};
use gpui_component::{Theme, ThemeMode};

use crate::settings::ThemePref;

pub const BRAND: u32 = 0x5b5fc7;
const BRAND_HOVER: u32 = 0x4f52b2;
const BRAND_DARK: u32 = 0x7f85f5;

/// Chat surfaces that gpui-component's theme has no slot for.
pub struct Palette {
    /// Conversation background; messages sit on it as bubbles.
    pub chat_bg: Hsla,
    /// Chat/Activity list pane, between the rail and the conversation (lighter than the rail in light).
    pub list_pane: Hsla,
    pub own_bubble: Hsla,
    pub other_bubble: Hsla,
    /// Channel thread cards (a post and its replies) and their border and dividers.
    pub card: Hsla,
    pub card_border: Hsla,
    /// Adaptive Card text colours `good`, `warning` and `attention` (Teams' host config).
    pub good: Hsla,
    pub warning: Hsla,
    pub attention: Hsla,
    /// Search-term `<mark>` background (a CSS colour for message HTML). The HTML
    /// view can't recolour marked text, so dark uses a muted amber under the light text.
    pub mark: &'static str,
}

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

pub fn palette(cx: &App) -> Palette {
    if Theme::global(cx).is_dark() {
        Palette {
            chat_bg: color(0x1f1f1f),
            list_pane: color(0x141414),
            own_bubble: color(0x2f2f4a),
            other_bubble: color(0x2d2d2d),
            card: color(0x292929),
            card_border: color(0x3d3d3d),
            good: color(0x54b054),
            warning: color(0xf2c661),
            attention: color(0xf1707b),
            mark: "#8a6400",
        }
    } else {
        Palette {
            chat_bg: color(0xfafafa),
            list_pane: color(0xf5f5f5),
            own_bubble: color(0xe8ebfa),
            other_bubble: color(0xffffff),
            card: color(0xffffff),
            card_border: color(0xe0e0e0),
            good: color(0x107c10),
            warning: color(0x835c00),
            attention: color(0xc4314b),
            mark: "#fef08a",
        }
    }
}

/// Applies the user's theme choice (`System` follows the window's appearance).
/// `PARLEY_DEBUG_THEME=light|dark` overrides it (screenshots, without touching saved settings).
pub fn apply(pref: ThemePref, window: Option<&mut Window>, cx: &mut App) {
    let pref = match std::env::var("PARLEY_DEBUG_THEME").as_deref() {
        Ok("light") => ThemePref::Light,
        Ok("dark") => ThemePref::Dark,
        _ => pref,
    };
    let dark = match pref {
        ThemePref::Light => false,
        ThemePref::Dark => true,
        ThemePref::System => matches!(
            window.map(|w| w.appearance()).unwrap_or(cx.window_appearance()),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    };
    Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    Theme::update(cx, |theme| {
        let (brand, hover) = if dark { (BRAND_DARK, BRAND) } else { (BRAND, BRAND_HOVER) };
        theme.primary = color(brand);
        theme.primary_hover = color(hover);
        theme.link = color(brand);
        theme.link_hover = color(hover);
        theme.ring = color(brand);
        if dark {
            theme.sidebar = color(0x141414);
            theme.list_active = color(0x2d2d2d);
            theme.list_hover = color(0x262626);
        } else {
            theme.sidebar = color(0xebebeb);
            // The default divider (#e5e5e5) vanishes against the rail and list pane.
            theme.border = color(0xe0e0e0);
            theme.list_active = color(0xffffff);
            theme.list_hover = color(0xfafafa);
        }
    });
}
