//! Mac look (applelook): semantic surfaces and text in light and dark, the system accent colour
//! (Parley indigo when the Mac is on "Multicolor"), and a type scale on the macOS text styles.

use gpui::{App, Global, Hsla, Rems, Window, WindowAppearance, px, rgb};
use gpui_component::{Theme, ThemeMode};

use crate::settings::ThemePref;

pub const BRAND: u32 = 0x5b5fc7;
const BRAND_DARK: u32 = 0x8f94ff;
/// Selected list rows (white text on it: 5.4:1 light, 6.6:1 dark).
const SELECTION_DARK: u32 = 0x4f52b2;

// The app's size scale, in rems (px at 100 % / 15) so ⌘= / ⌘- scales it. A 15 px rem puts gpui's text
// steps on the macOS text styles: `text_xs` 11.25 (Subheadline: captions, times), `text_sm` 13.1 (Body:
// rows, UI), `TEXT_BODY` 14 (message text, one step up because it is read all day), `text_base` 15
// (Title 3: pane titles), `text_lg` 16.9 (Title 2: page titles); spacing on the `SPACE_*` grid below
// (not gpui's `gap_2`/`px_3`…, which are quarter rems: 3.75 px steps off a 15 px rem); icons `size_4`
// (inline), `ICON_TOOLBAR` (toolbars, composer).
/// Root rem in px at 100 %.
const REM: f32 = 15.;

// Spacing: a 4 pt grid with 8 pt as the main step (HIG layout, the common 8-point grid), in rems so
// Zoom scales it. Paddings, margins and gaps use these; `SPACE_HALF` only for hairline nudges.
pub const SPACE_HALF: Rems = Rems(2. / REM);
pub const SPACE_1: Rems = Rems(4. / REM);
pub const SPACE_2: Rems = Rems(8. / REM);
pub const SPACE_3: Rems = Rems(12. / REM);
pub const SPACE_4: Rems = Rems(16. / REM);
pub const SPACE_5: Rems = Rems(20. / REM);
pub const SPACE_6: Rems = Rems(24. / REM);
pub const SPACE_8: Rems = Rems(32. / REM);

// Keylines. Every pane has one leading and one trailing edge that its title, chips, rows' content and
// trailing icons share; selection pills sit `PILL_INSET` in from both pane edges.
/// Selection pills' inset from the pane edges (both sides).
pub const PILL_INSET: Rems = SPACE_2;
/// Sidebar keyline: the traffic lights' column (`SIDEBAR_KEYLINE_PX` from the window edge).
pub const SIDEBAR_KEYLINE_PX: f32 = 20.;
/// List and conversation panes' keyline, from the pane's leading and trailing edges.
pub const PANE_KEYLINE: Rems = SPACE_6;
/// Message text: 14 px at 100 %.
pub const TEXT_BODY: f32 = 14. / REM;
/// Avatars: thread replies and reactions (24), chat list and messages (32), profile cards (40).
pub const AVATAR_SM: f32 = 1.5;
pub const AVATAR_MD: f32 = 2.;
pub const AVATAR_LG: f32 = 2.5;
/// Toolbar and composer icons (18 px).
pub const ICON_TOOLBAR: f32 = 18. / REM;

/// An icon-only button whose icon is `ICON_TOOLBAR` (gpui-component draws the icon at ¾ of the button).
pub fn toolbar_button(cx: &App) -> gpui_component::Size {
    gpui_component::Size::Size(Theme::global(cx).font_size * (ICON_TOOLBAR / 0.75))
}

/// Chat surfaces that gpui-component's theme has no slot for.
pub struct Palette {
    /// Conversation background; messages sit on it as bubbles.
    pub chat_bg: Hsla,
    /// Chat/Activity list pane, between the sidebar and the conversation.
    pub list_pane: Hsla,
    /// The sidebar over the window's blur: a translucent wash (opaque when transparency is reduced).
    pub sidebar: Hsla,
    /// A selected row in Parley's own lists (chats, channels, sidebar): an accent fill.
    pub selection: Hsla,
    /// Text on `selection`.
    pub on_selection: Hsla,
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

/// Whether the window shows the desktop through its sidebar (off with Reduce Transparency).
pub fn vibrant() -> bool {
    !crate::platform::reduce_transparency()
}

/// The sidebar's colour: `hex` itself when opaque, a 55 % wash of it over the window's blur.
fn sidebar_wash(hex: u32, _cx: &App) -> Hsla {
    if vibrant() { color(hex).opacity(0.55) } else { color(hex) }
}

/// The accent fill of selected rows, set by [`apply`].
struct Selection(Hsla);

impl Global for Selection {}

fn selection(cx: &App) -> Hsla {
    cx.try_global::<Selection>().map_or(color(BRAND), |s| s.0)
}

pub fn palette(cx: &App) -> Palette {
    if Theme::global(cx).is_dark() {
        Palette {
            chat_bg: color(0x1e1e1e),
            list_pane: color(0x1e1e1e),
            sidebar: sidebar_wash(0x2b2b2d, cx),
            selection: selection(cx),
            on_selection: gpui::white(),
            own_bubble: color(0x34365e),
            other_bubble: color(0x2f2f31),
            card: color(0x292929),
            card_border: color(0x3d3d3d),
            good: color(0x54b054),
            warning: color(0xf2c661),
            attention: color(0xf1707b),
            mark: "#8a6400",
        }
    } else {
        Palette {
            chat_bg: color(0xffffff),
            list_pane: color(0xffffff),
            sidebar: sidebar_wash(0xececec, cx),
            selection: selection(cx),
            on_selection: gpui::white(),
            own_bubble: color(0xe8e9fb),
            other_bubble: color(0xececee),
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
    // "Multicolor" (no system accent) leaves the accent to the app: Parley's indigo.
    let system = crate::platform::system_accent();
    let accent = match (system, dark) {
        (Some(c), false) => color(c),
        (Some(c), true) => color(c).blend(gpui::white().opacity(0.2)),
        (None, false) => color(BRAND),
        (None, true) => color(BRAND_DARK),
    };
    let selection = match (system, dark) {
        (Some(c), _) => color(c),
        (None, false) => color(BRAND),
        (None, true) => color(SELECTION_DARK),
    };
    cx.set_global(Selection(selection));
    Theme::update(cx, |theme| {
        theme.primary = accent;
        theme.primary_hover = accent.opacity(0.85);
        theme.primary_active = accent.opacity(0.75);
        theme.link = accent;
        theme.link_hover = accent.opacity(0.85);
        theme.ring = accent;
        theme.caret = accent;
        theme.switch = color(if dark { 0x48484a } else { 0xd1d1d6 });
        set_font_sizes(theme, zoom);
        theme.radius = px(6.);
        theme.radius_lg = px(10.);
        // Semantic labels: every text/surface pair is 4.5:1 or better (plan.md has the figures).
        if dark {
            theme.background = color(0x1e1e1e);
            theme.foreground = color(0xf5f5f7);
            theme.muted_foreground = color(0xa1a1a6);
            theme.border = color(0x38383a);
            theme.input = color(0x48484a);
            theme.sidebar = color(0x2b2b2d);
            theme.popover = color(0x2c2c2e);
            // gpui-component's lists and menus: a neutral selection (their text stays `foreground`).
            theme.list_active = color(0x3a3a3c);
            theme.list_hover = gpui::white().opacity(0.07);
            theme.secondary = color(0x3a3a3c);
            theme.secondary_hover = color(0x48484a);
        } else {
            theme.background = color(0xffffff);
            theme.foreground = color(0x1d1d1f);
            theme.muted_foreground = color(0x636366);
            theme.border = color(0xe5e5e7);
            theme.input = color(0xd1d1d6);
            theme.sidebar = color(0xececec);
            theme.popover = color(0xffffff);
            theme.list_active = color(0xe3e3e8);
            theme.list_hover = gpui::black().opacity(0.05);
            theme.secondary = color(0xf2f2f7);
            theme.secondary_hover = color(0xe5e5ea);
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

/// The Mac scale (15 px rem, 13 px code), scaled by `zoom`.
fn set_font_sizes(theme: &mut Theme, zoom: Zoom) {
    let f = zoom.0 as f32 / 100.;
    theme.font_size = px(REM * f);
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
