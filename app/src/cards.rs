//! Cards in messages (Adaptive Cards, hero/thumbnail, connector cards), drawn natively from
//! `teams_core::cards`. Only Action.OpenUrl works; actions that talk to the bot are disabled.

use crate::theme::{SPACE_1, SPACE_2, SPACE_3};
use std::cell::Cell;
use std::sync::Arc;

use gpui::{AnyElement, App, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, Rems, SharedString, StatefulInteractiveElement, Styled, div, img, prelude::FluentBuilder, px, relative, rems};
use gpui_component::ActiveTheme;
use gpui_component::text::{TextView, TextViewStyle};
use gpui_component::tooltip::Tooltip;
use teams_core::cards::{self, Action, Align, Card, Color, Column, Element, Image, ImageSize, Item, Size, Spacing, Style, Text, Width};
use teams_core::richtext;

use crate::backend::ImageCache;
use crate::theme;

/// Cards are narrower than the message column, like Teams.
const MAX_WIDTH: f32 = 560.;
const PADDING: f32 = 12.;
/// Card images are downscaled to this many px (the card's width on a 2× screen).
const IMAGE_MAX_PX: u32 = 1120;

/// The message's cards stacked under its body, or `None` when it has none.
pub fn render(msg: &str, cards: &[Card], images: &Arc<ImageCache>, cx: &App) -> Option<AnyElement> {
    if cards.is_empty() {
        return None;
    }
    let palette = theme::palette(cx);
    let r = Renderer { msg, images, n: Cell::new(0), cx };
    Some(
        div()
            .pt(SPACE_1)
            .flex()
            .flex_col()
            .gap(SPACE_2)
            .children(cards.iter().map(|card| {
                div()
                    .w_full()
                    .max_w(px(MAX_WIDTH))
                    .p(px(PADDING))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(palette.card_border)
                    .bg(palette.card)
                    .child(r.items(&card.body))
                    .when(!card.actions.is_empty(), |d| d.child(div().pt(px(PADDING)).child(r.actions(&card.actions))))
            }))
            .into_any_element(),
    )
}

struct Renderer<'a> {
    msg: &'a str,
    images: &'a Arc<ImageCache>,
    /// Numbers the elements that need an id, in drawing order (stable across frames).
    n: Cell<usize>,
    cx: &'a App,
}

impl Renderer<'_> {
    fn id(&self, what: &str) -> SharedString {
        let n = self.n.get();
        self.n.set(n + 1);
        format!("card-{what}-{}-{n}", self.msg).into()
    }

    fn items(&self, items: &[Item]) -> AnyElement {
        let border = theme::palette(self.cx).card_border;
        div()
            .flex()
            .flex_col()
            .min_w(px(0.))
            .children(items.iter().enumerate().map(|(i, item)| {
                let gap = if i == 0 { px(0.) } else { spacing(item.spacing) };
                div()
                    .when(item.separator && i > 0, |d| d.mt(gap).pt(gap).border_t_1().border_color(border))
                    .when(!item.separator, |d| d.pt(gap))
                    .child(self.element(&item.element))
            }))
            .into_any_element()
    }

    fn element(&self, element: &Element) -> AnyElement {
        match element {
            Element::Text(t) => self.text(t),
            Element::RichText { runs, align } => {
                let first = runs.first().cloned().unwrap_or_default();
                let t = Text { text: cards::runs_markdown(runs), size: first.size, color: first.color, subtle: first.subtle, wrap: true, align: *align, ..Default::default() };
                self.text_view(&t, t.text.clone())
            }
            Element::Image(image) => self.image(image, None),
            Element::ImageSet { images, size } => div()
                .flex()
                .flex_wrap()
                .gap(SPACE_2)
                .children(images.iter().map(|i| self.image(i, Some(*size))))
                .into_any_element(),
            Element::Container { items, style, url } => {
                let bg = self.style_bg(*style);
                let d = div()
                    .id(self.id("box"))
                    .when_some(bg, |d, bg| d.p(SPACE_2).rounded(px(4.)).bg(bg))
                    .child(self.items(items));
                self.link(d, url.clone())
            }
            Element::Columns(columns) => {
                let border = theme::palette(self.cx).card_border;
                div()
                    .flex()
                    .w_full()
                    .children(columns.iter().enumerate().map(|(i, c)| {
                        let gap = if i == 0 { px(0.) } else { spacing(c.spacing) };
                        let d = div()
                            .id(self.id("col"))
                            .flex()
                            .flex_col()
                            .when(c.center, |d| d.justify_center())
                            .when(c.bottom, |d| d.justify_end())
                            .when(c.separator && i > 0, |d| d.ml(gap).pl(gap).border_l_1().border_color(border))
                            .when(!c.separator, |d| d.ml(gap))
                            .map(|d| column_width(d, c))
                            .child(self.items(&c.items));
                        self.link(d, c.url.clone())
                    }))
                    .into_any_element()
            }
            Element::Facts(facts) => {
                // One title column for the set: about as wide as its longest title, within bounds.
                let longest = facts.iter().map(|(t, _)| t.chars().count()).max().unwrap_or(0);
                let title_w = px((longest as f32 * 8.5 + 16.).clamp(60., 220.));
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_1)
                    .text_size(rems(0.875))
                    .children(facts.iter().map(|(title, value)| {
                        div()
                            .flex()
                            .gap(SPACE_3)
                            .child(div().w(title_w).flex_none().font_weight(FontWeight::SEMIBOLD).child(title.clone()))
                            .child(div().flex_1().min_w(px(0.)).child(self.text_view(&Text { wrap: true, ..Default::default() }, cards::markdown(value))))
                    }))
                    .into_any_element()
            }
            Element::Actions(actions) => self.actions(actions),
        }
    }

    fn text(&self, t: &Text) -> AnyElement {
        self.text_view(t, cards::markdown(&t.text))
    }

    fn text_view(&self, t: &Text, markdown: String) -> AnyElement {
        let theme = self.cx.theme();
        // Subtle: the muted text colour, or a faded named colour.
        let color = match (t.subtle, t.color) {
            (true, Color::Default) => theme.muted_foreground,
            (true, c) => self.color(c).opacity(0.75),
            (false, c) => self.color(c),
        };
        let lines = t.max_lines.or((!t.wrap).then_some(1));
        TextView::markdown(gpui::ElementId::Name(self.id("text")), markdown)
            .text_size(font_size(t.size))
            .text_color(color)
            .when(t.bold, |v| v.font_weight(FontWeight::SEMIBOLD))
            .when(t.align == Align::Center, |v| v.text_center())
            .when(t.align == Align::Right, |v| v.text_right())
            .when_some(lines, |v, n| v.max_lines(n))
            .style(TextViewStyle { paragraph_gap: gpui::rems(0.25), ..Default::default() })
            .selectable(true)
            .on_link_click(|url, _, _, cx| {
                if richtext::is_safe_link(url) {
                    cx.open_url(url);
                }
            })
            .into_any_element()
    }

    /// `set` is the ImageSet's size, which its images use.
    fn image(&self, image: &Image, set: Option<ImageSize>) -> AnyElement {
        let size = match set {
            Some(ImageSize::Auto) => ImageSize::Medium,
            Some(s) => s,
            None => image.size,
        };
        let pic = img(self.images.resolve_max(&image.url, IMAGE_MAX_PX))
            .map(|i| match (image.width, image.height, size) {
                (Some(w), Some(h), _) => i.w(px(w)).h(px(h)),
                (Some(w), None, _) => i.w(px(w)),
                (None, Some(h), _) => i.h(px(h)),
                (None, None, ImageSize::Small) => i.w(rems(2.)),
                (None, None, ImageSize::Medium) => i.w(rems(3.25)),
                (None, None, ImageSize::Large) => i.w(rems(6.25)),
                (None, None, ImageSize::Stretch) => i.w_full(),
                (None, None, ImageSize::Auto) => i.max_w_full(),
            })
            .when(image.person, |i| i.rounded_full())
            .when(!image.person, |i| i.rounded(px(2.)));
        let d = div()
            .id(self.id("img"))
            .flex()
            .when(image.align == Align::Center, |d| d.justify_center())
            .when(image.align == Align::Right, |d| d.justify_end())
            .when(!image.alt.is_empty(), |d| {
                let alt: SharedString = image.alt.clone().into();
                d.tooltip(move |window, cx| Tooltip::new(alt.clone()).build(window, cx))
            })
            .child(pic);
        self.link(d, image.url_action.clone())
    }

    fn actions(&self, actions: &[Action]) -> AnyElement {
        let theme = self.cx.theme();
        div()
            .flex()
            .flex_wrap()
            .gap(SPACE_2)
            .children(actions.iter().map(|a| {
                let button = div()
                    .id(self.id("action"))
                    .px(SPACE_3)
                    .py(SPACE_1)
                    .rounded(px(4.))
                    .border_1()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .map(|d| {
                        if a.primary {
                            d.border_color(theme.primary).bg(theme.primary).text_color(theme.primary_foreground)
                        } else {
                            d.border_color(theme.border).bg(theme.background)
                        }
                    })
                    .child(a.title.clone());
                match &a.url {
                    Some(url) => {
                        let url = url.clone();
                        button
                            .cursor_pointer()
                            .hover(|d| d.opacity(0.85))
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .into_any_element()
                    }
                    None => button
                        .opacity(0.5)
                        .tooltip(|window, cx| Tooltip::new("Open in Teams to use this").build(window, cx))
                        .into_any_element(),
                }
            }))
            .into_any_element()
    }

    /// Makes a card element open `url` on click (selectAction).
    fn link(&self, d: gpui::Stateful<gpui::Div>, url: Option<String>) -> AnyElement {
        match url {
            Some(url) => d.cursor_pointer().on_click(move |_, _, cx| cx.open_url(&url)).into_any_element(),
            None => d.into_any_element(),
        }
    }

    /// Host config text colours: the theme's text, muted and brand colours, and Teams' good,
    /// warning and attention.
    fn color(&self, color: Color) -> Hsla {
        let (theme, palette) = (self.cx.theme(), theme::palette(self.cx));
        match color {
            Color::Default | Color::Dark => theme.foreground,
            Color::Light => theme.muted_foreground,
            Color::Accent => theme.primary,
            Color::Good => palette.good,
            Color::Warning => palette.warning,
            Color::Attention => palette.attention,
        }
    }

    fn style_bg(&self, style: Style) -> Option<Hsla> {
        let palette = theme::palette(self.cx);
        match style {
            Style::Default => None,
            Style::Emphasis => Some(palette.chat_bg),
            Style::Accent => Some(self.cx.theme().primary.opacity(0.12)),
            Style::Good => Some(palette.good.opacity(0.12)),
            Style::Warning => Some(palette.warning.opacity(0.12)),
            Style::Attention => Some(palette.attention.opacity(0.12)),
        }
    }
}

fn column_width(d: gpui::Stateful<gpui::Div>, c: &Column) -> gpui::Stateful<gpui::Div> {
    match c.width {
        Width::Auto => d.flex_none(),
        Width::Px(w) => d.flex_none().w(px(w)),
        Width::Stretch => d.flex_1().min_w(px(0.)),
        Width::Weight(w) => {
            let mut d = d.flex_basis(relative(0.)).min_w(px(0.));
            d.style().flex_grow = Some(w);
            d
        }
    }
}

/// Teams' host config font sizes.
fn font_size(size: Size) -> Rems {
    rems(match size {
        Size::Small => 0.75,
        Size::Default => 0.875,
        Size::Medium => 1.,
        Size::Large => 1.125,
        Size::ExtraLarge => 1.5,
    })
}

/// Teams' host config spacing.
fn spacing(spacing: Spacing) -> Pixels {
    px(match spacing {
        Spacing::None => 0.,
        Spacing::Small => 4.,
        Spacing::Default => 8.,
        Spacing::Medium => 16.,
        Spacing::Large => 20.,
        Spacing::ExtraLarge => 24.,
    })
}
