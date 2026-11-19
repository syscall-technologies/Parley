//! Teams look: brand purple accent and chat surfaces, light and dark.

use gpui::{App, Global, Hsla, Window, WindowAppearance, px, rgb};
use gpui_component::{Theme, ThemeMode};

use crate::settings::ThemePref;

pub const BRAND: u32 = 0x5b5fc7;
const BRAND_HOVER: u32 = 0x4f52b2;
const BRAND_DARK: u32 = 0x7f85f5;

// The app's size scale, in rems (px at 100 % / 16) so ⌘= / ⌘- scales it. Text uses gpui's steps:
// `text_xs` 12 (captions, times), `text_sm` 14 (secondary), `TEXT_BODY` 15 (messages), `text_base` 16
// (titles), `text_lg` 18 (headers), `text_xl` 20 (page titles); spacing `gap_1`/`_2`/`_3`/`_4`/`_6`
// (4/8/12/16/24); icons `size_4` 16 (inline), `ICON_TOOLBAR` 20 (toolbars, composer), `size_6` 24 (rail).
/// Message text, like Teams' (15 px at 100 %).
pub const TEXT_BODY: f32 = 15. / 16.;
/// Avatars: thread replies and reactions (24), chat list and messages (32), profile cards (40).
pub const AVATAR_SM: f32 = 1.5;
pub const AVATAR_MD: f32 = 2.;
pub const AVATAR_LG: f32 = 2.5;
/// Toolbar and composer icons (20 px).
pub const ICON_TOOLBAR: f32 = 1.25;

/// An icon-only button whose icon is `ICON_TOOLBAR` (gpui-component draws the icon at ¾ of the button).
pub fn toolbar_button(cx: &App) -> gpui_component::Size {
    gpui_component::Size::Size(Theme::global(cx).font_size * (ICON_TOOLBAR / 0.75))
}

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
    let zoom = Zoom::current(cx);
    Theme::update(cx, |theme| {
        let (brand, hover) = if dark { (BRAND_DARK, BRAND) } else { (BRAND, BRAND_HOVER) };
        theme.primary = color(brand);
        theme.primary_hover = color(hover);
        theme.link = color(brand);
        theme.link_hover = color(hover);
        theme.ring = color(brand);
        set_font_sizes(theme, zoom);
        // Teams' secondary text (times, system lines): 4.5:1 or better on every surface.
        theme.muted_foreground = color(if dark { 0xadadad } else { 0x616161 });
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

/// UI zoom in percent (⌘= / ⌘- / ⌘0), like a browser's. It sets the theme's font size, which
/// gpui-component's `Root` makes the window's rem size, so every rem-based length follows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zoom(pub u16);

impl Global for Zoom {}

impl Zoom {
    pub const DEFAULT: Self = Self(100);
    const MIN: u16 = 80;
    const MAX: u16 = 200;
    const STEP: u16 = 10;

    pub fn current(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or(Self::DEFAULT)
    }

    /// One step in or out, kept within 80–200 % (a saved value off the grid snaps back onto it).
    pub fn step(self, zoom_in: bool) -> Self {
        let level = self.0.clamp(Self::MIN, Self::MAX);
        Self(if zoom_in { (level + Self::STEP).min(Self::MAX) } else { level.saturating_sub(Self::STEP).max(Self::MIN) })
    }

    /// Makes `self` (clamped) the app's zoom and refreshes every window.
    pub fn apply(self, cx: &mut App) {
        let zoom = Self(self.0.clamp(Self::MIN, Self::MAX));
        cx.set_global(zoom);
        Theme::update(cx, |theme| set_font_sizes(theme, zoom));
    }
}

/// gpui-component's defaults (16 px text, 13 px code), scaled by `zoom`.
fn set_font_sizes(theme: &mut Theme, zoom: Zoom) {
    let f = zoom.0 as f32 / 100.;
    theme.font_size = px(16. * f);
    theme.mono_font_size = px(13. * f);
}

#[cfg(test)]
mod tests {
    use super::Zoom;

    #[test]
    fn zoom_steps_and_clamps() {
        assert_eq!(Zoom::DEFAULT.step(true), Zoom(110));
        assert_eq!(Zoom::DEFAULT.step(false), Zoom(90));
        assert_eq!(Zoom(80).step(false), Zoom(80));
        assert_eq!(Zoom(200).step(true), Zoom(200));
        // Out-of-range saved values come back in range first.
        assert_eq!(Zoom(500).step(false), Zoom(190));
        assert_eq!(Zoom(0).step(true), Zoom(90));
    }
}
