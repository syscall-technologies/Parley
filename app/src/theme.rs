//! Mac look (applelook): semantic surfaces and text in light and dark, the accent colour (macOS's,
//! Parley indigo on "Multicolor", or one picked in Settings) with its readable variants, an optional
//! accent backdrop for the chrome, and a type scale on the macOS text styles.

use gpui::{App, Background, Global, Hsla, Rems, Rgba, Window, WindowAppearance, linear_color_stop, linear_gradient, px, rgb};
use gpui_component::{Theme, ThemeMode};

use crate::settings::{Accent, Backdrop, ThemePref};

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
    /// The sidebar over the window's blur: a translucent wash (opaque when transparency is reduced),
    /// tinted or a gradient with the accent backdrops.
    pub sidebar: Background,
    /// The toolbar row over the list and conversation.
    pub toolbar: Background,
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

/// The sidebar's colour: `c` itself when opaque, a 55 % wash of it over the window's blur.
fn sidebar_wash(c: Hsla) -> Hsla {
    if vibrant() { c.opacity(0.55) } else { c }
}

/// Label colours text on an accent fill picks from.
const LABEL_LIGHT: u32 = 0xffffff;
const LABEL_DARK: u32 = 0x1d1d1f;
const SURFACE_LIGHT: u32 = 0xffffff;
const SURFACE_DARK: u32 = 0x1e1e1e;
const SIDEBAR_LIGHT: u32 = 0xececec;
const SIDEBAR_DARK: u32 = 0x2b2b2d;
/// WCAG AA for text up to 17 pt.
const MIN_CONTRAST: f32 = 4.5;

/// The accent in its uses, worked out by [`accent_colors`] for one appearance.
#[derive(Debug, Clone, Copy)]
pub struct AccentColors {
    /// The accent as picked: the backdrop washes and gradients.
    pub base: Hsla,
    /// As text, links, icons, dots, rings and button fills: ≥ 4.5:1 on the window and own bubbles.
    pub text: Hsla,
    /// Labels on `text` used as a fill (primary buttons): white or near-black, ≥ 4.5:1.
    pub on_text: Hsla,
    /// Selected rows: the accent itself, darkened only when no label reaches 4.5:1 on it.
    pub fill: Hsla,
    pub on_fill: Hsla,
    pub own_bubble: Hsla,
}

impl Global for AccentColors {}

/// WCAG relative luminance.
fn luminance(c: Hsla) -> f32 {
    let c = Rgba::from(c);
    let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

pub fn contrast(a: Hsla, b: Hsla) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The label (white or near-black) that reads best on `fill`.
fn label_on(fill: Hsla) -> Hsla {
    let (light, dark) = (color(LABEL_LIGHT), color(LABEL_DARK));
    if contrast(light, fill) >= contrast(dark, fill) { light } else { dark }
}

/// macOS's accent colours (NSColor.system*: light, dark appearance).
fn accent_hex(accent: Accent) -> Option<(u32, u32)> {
    Some(match accent {
        Accent::System | Accent::Indigo => return None,
        Accent::Blue => (0x007aff, 0x0a84ff),
        Accent::Purple => (0xaf52de, 0xbf5af2),
        Accent::Pink => (0xff2d55, 0xff375f),
        Accent::Red => (0xff3b30, 0xff453a),
        Accent::Orange => (0xff9500, 0xff9f0a),
        Accent::Yellow => (0xffcc00, 0xffd60a),
        Accent::Green => (0x28cd41, 0x32d74b),
        Accent::Graphite => (0x8e8e93, 0x98989d),
    })
}

/// The accent's readable variants for `base` in one appearance (`indigo`: Parley's tuned values).
pub fn accent_colors(base: Hsla, dark: bool, indigo: bool) -> AccentColors {
    let surface = color(if dark { SURFACE_DARK } else { SURFACE_LIGHT });
    // Parley's indigo keeps its tuned bubble and selection; the text pass below still checks it.
    let own_bubble = if indigo { color(if dark { 0x34365e } else { 0xe8e9fb }) } else { surface.blend(base.opacity(if dark { 0.24 } else { 0.12 })) };
    let start = if indigo && dark { color(BRAND_DARK) } else { base };
    // As text: toward black (light) or white (dark) until it reads on the window and our bubbles,
    // and a label reads on it as a button fill.
    let toward = if dark { gpui::white() } else { gpui::black() };
    let base_text = start;
    let mut text = start;
    let mut t = 0.;
    while t < 1. && (contrast(text, surface).min(contrast(text, own_bubble)) < MIN_CONTRAST || contrast(label_on(text), text) < MIN_CONTRAST) {
        t += 0.02;
        text = base_text.blend(toward.opacity(t));
    }
    if indigo {
        let fill = color(if dark { SELECTION_DARK } else { BRAND });
        return AccentColors { base, text, on_text: label_on(text), fill, on_fill: label_on(fill), own_bubble };
    }
    // As a selection fill: bright accents (yellow, orange, green) keep their colour under a dark
    // label; the others darken until white reads on them.
    let mut fill = base;
    let on_fill = if luminance(base) > 0.35 && contrast(color(LABEL_DARK), base) >= MIN_CONTRAST {
        color(LABEL_DARK)
    } else {
        let mut t = 0.;
        while t < 1. && contrast(color(LABEL_LIGHT), fill) < MIN_CONTRAST {
            t += 0.02;
            fill = base.blend(gpui::black().opacity(t));
        }
        color(LABEL_LIGHT)
    };
    AccentColors { base, text, on_text: label_on(text), fill, on_fill, own_bubble }
}

/// A Settings swatch for `accent`: its colour in this appearance (indigo for System on
/// "Multicolor"; System is drawn as a two-tone dot, like macOS's multicolour one).
pub fn swatch(accent: Accent, dark: bool) -> Background {
    match (accent, accent_hex(accent)) {
        (_, Some((light, dark_hex))) => color(if dark { dark_hex } else { light }).into(),
        (Accent::System, None) => linear_gradient(135., linear_color_stop(color(0xff9500), 0.), linear_color_stop(color(0xaf52de), 1.)),
        _ => color(if dark { BRAND_DARK } else { BRAND }).into(),
    }
}

fn accent(cx: &App) -> AccentColors {
    cx.try_global::<AccentColors>().copied().unwrap_or_else(|| accent_colors(color(BRAND), false, true))
}

/// The chrome surfaces for a backdrop: (sidebar, toolbar, list pane).
fn chrome(backdrop: Backdrop, a: &AccentColors, dark: bool) -> (Background, Background, Hsla) {
    let sidebar = color(if dark { SIDEBAR_DARK } else { SIDEBAR_LIGHT });
    let surface = color(if dark { SURFACE_DARK } else { SURFACE_LIGHT });
    // Faint, Apple-style: a few percent of the accent, a little more in dark (it reads weaker there).
    let wash = |c: Hsla, amount: f32| c.blend(a.base.opacity(if dark { amount * 1.8 } else { amount }));
    match backdrop {
        Backdrop::Plain => (sidebar_wash(sidebar).into(), surface.into(), surface),
        Backdrop::Tinted => (sidebar_wash(wash(sidebar, 0.08)).into(), wash(surface, 0.04).into(), wash(surface, 0.04)),
        Backdrop::Gradient => (
            linear_gradient(180., linear_color_stop(sidebar_wash(wash(sidebar, 0.24)), 0.), linear_color_stop(sidebar_wash(sidebar), 1.)),
            linear_gradient(90., linear_color_stop(wash(surface, 0.1), 0.), linear_color_stop(surface, 1.)),
            surface,
        ),
    }
}

pub fn palette(cx: &App) -> Palette {
    let a = accent(cx);
    let dark = Theme::global(cx).is_dark();
    let (sidebar, toolbar, list_pane) = chrome(cx.try_global::<Backdrop>().copied().unwrap_or_default(), &a, dark);
    if dark {
        Palette {
            chat_bg: color(SURFACE_DARK),
            list_pane,
            sidebar,
            toolbar,
            selection: a.fill,
            on_selection: a.on_fill,
            own_bubble: a.own_bubble,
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
            chat_bg: color(SURFACE_LIGHT),
            list_pane,
            sidebar,
            toolbar,
            selection: a.fill,
            on_selection: a.on_fill,
            own_bubble: a.own_bubble,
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
    // `PARLEY_DEBUG_ACCENT=<Blue|Orange|…>` overrides the saved accent (screenshots).
    let picked = std::env::var("PARLEY_DEBUG_ACCENT").ok().and_then(|n| Accent::ALL.into_iter().find(|a| format!("{a:?}").eq_ignore_ascii_case(&n)));
    let picked = picked.unwrap_or_else(|| cx.try_global::<Accent>().copied().unwrap_or_default());
    let a = match (picked, accent_hex(picked)) {
        (_, Some((light, dark_hex))) => accent_colors(color(if dark { dark_hex } else { light }), dark, false),
        // "Multicolor" (no system accent) leaves the accent to the app: Parley's indigo.
        (Accent::System, None) => match crate::platform::system_accent() {
            Some(c) => accent_colors(color(c), dark, false),
            None => accent_colors(color(BRAND), dark, true),
        },
        _ => accent_colors(color(BRAND), dark, true),
    };
    cx.set_global(a);
    let accent = a.text;
    #[cfg(target_os = "linux")]
    let fonts = linux_fonts(cx);
    Theme::update(cx, |theme| {
        #[cfg(target_os = "linux")]
        if let Some((ui, mono)) = &fonts {
            (theme.font_family, theme.mono_font_family) = (ui.clone(), mono.clone());
        }
        theme.primary = accent;
        theme.primary_foreground = a.on_text;
        theme.primary_hover = accent.opacity(0.85);
        theme.primary_active = accent.opacity(0.75);
        // Primary buttons (Join, Send…) in the accent too, not gpui-component's black/white.
        theme.button_primary = accent;
        theme.button_primary_foreground = a.on_text;
        theme.button_primary_hover = accent.opacity(0.85);
        theme.button_primary_active = accent.opacity(0.75);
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

/// Linux has no `.SystemUIFont` to map: the desktop's usual families, Ubuntu's first. `None`
/// when gpui lists no fonts (nothing to pick from).
#[cfg(target_os = "linux")]
fn linux_fonts(cx: &App) -> Option<(gpui::SharedString, gpui::SharedString)> {
    let names = cx.text_system().all_font_names();
    let pick = |wanted: &[&'static str]| wanted.iter().find(|w| names.iter().any(|n| n == *w)).map(|w| gpui::SharedString::from(*w));
    Some((pick(&["Ubuntu", "Noto Sans", "Cantarell", "DejaVu Sans", "Liberation Sans"])?, pick(&["Ubuntu Mono", "Noto Sans Mono", "DejaVu Sans Mono", "Liberation Mono"])?))
}

/// The Mac scale (15 px rem, 13 px code), scaled by `zoom`.
fn set_font_sizes(theme: &mut Theme, zoom: Zoom) {
    let f = zoom.0 as f32 / 100.;
    theme.font_size = px(REM * f);
    theme.mono_font_size = px(13. * f);
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// Every accent, light and dark: text on the window and our bubbles, labels on buttons and
    /// selected rows all reach 4.5:1 (secondary text on a selected row is the full label).
    #[test]
    fn accents_stay_readable() {
        let mut bases: Vec<(String, u32, u32, bool)> = Accent::ALL
            .into_iter()
            .filter_map(|a| accent_hex(a).map(|(l, d)| (format!("{a:?}"), l, d, false)))
            .collect();
        bases.push(("Indigo".into(), BRAND, BRAND_DARK, true));
        for (name, light, dark_hex) in bases.iter().map(|(n, l, d, _)| (n, *l, *d)).collect::<Vec<_>>() {
            for dark in [false, true] {
                let indigo = name == "Indigo";
                let a = accent_colors(color(if dark { dark_hex } else { light }), dark, indigo);
                let surface = color(if dark { SURFACE_DARK } else { SURFACE_LIGHT });
                let label = color(if dark { 0xf5f5f7 } else { 0x1d1d1f });
                let checks = [
                    ("text on window", contrast(a.text, surface)),
                    ("text on own bubble", contrast(a.text, a.own_bubble)),
                    ("label on own bubble", contrast(label, a.own_bubble)),
                    ("button label", contrast(a.on_text, a.text)),
                    ("selected row label", contrast(a.on_fill, a.fill)),
                ];
                // `cargo test accents_stay_readable -- --nocapture` prints the table.
                let hex = |c: Hsla| {
                    let c = Rgba::from(c);
                    format!("#{:02x}{:02x}{:02x}", (c.r * 255.).round() as u8, (c.g * 255.).round() as u8, (c.b * 255.).round() as u8)
                };
                println!(
                    "{name:9} {:5} text {} fill {} on {}  {}",
                    if dark { "dark" } else { "light" },
                    hex(a.text),
                    hex(a.fill),
                    hex(a.on_fill),
                    checks.iter().map(|(w, c)| format!("{w} {c:.1}")).collect::<Vec<_>>().join(", ")
                );
                for (what, c) in checks {
                    assert!(c >= MIN_CONTRAST, "{name} {} {what}: {c:.2}", if dark { "dark" } else { "light" });
                }
            }
        }
    }

    /// Bright accents keep their colour on selected rows, under a dark label.
    #[test]
    fn bright_accents_get_dark_labels() {
        for (accent, dark) in [(Accent::Yellow, false), (Accent::Orange, false), (Accent::Green, false), (Accent::Yellow, true)] {
            let (l, d) = accent_hex(accent).unwrap();
            let a = accent_colors(color(if dark { d } else { l }), dark, false);
            assert_eq!(a.on_fill, color(LABEL_DARK), "{accent:?}");
            assert_eq!(a.fill, a.base, "{accent:?}");
        }
    }

    /// Tinted chrome keeps secondary text at 4.5:1 on the list pane.
    #[test]
    fn tinted_list_pane_keeps_contrast() {
        for accent in Accent::ALL {
            let Some((l, d)) = accent_hex(accent) else { continue };
            for (dark, muted) in [(false, 0x636366), (true, 0xa1a1a6)] {
                let a = accent_colors(color(if dark { d } else { l }), dark, false);
                let (_, _, list) = chrome(Backdrop::Tinted, &a, dark);
                assert!(contrast(color(muted), list) >= MIN_CONTRAST, "{accent:?} dark={dark}");
            }
        }
    }
}
