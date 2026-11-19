//! Emoji picker popover (reactions and the composer), like Teams: "Find something fun"
//! search, Recent, and category tabs along the bottom.

use crate::theme::{SPACE_1, SPACE_2};
use std::sync::Arc;

use gpui::{Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, SharedString, Subscription, Window, div, prelude::*, px, rems};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, IconName};
use teams_core::emoji::{self, Category, Emoji};

use crate::backend::Backend;

/// Recent keeps this many emoji, newest first.
const MAX_RECENT: usize = 30;
const CELL: f32 = 40.;
const COLUMNS: usize = 8;

/// The user picked an emoji (Recent is already updated).
pub struct Picked(pub &'static Emoji);

pub struct EmojiPicker {
    backend: Arc<Backend>,
    search: Entity<InputState>,
    /// `None` is Recent.
    tab: Option<Category>,
    recent: Vec<String>,
    _subscription: Subscription,
}

impl EventEmitter<Picked> for EmojiPicker {}

impl EmojiPicker {
    pub fn new(backend: Arc<Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find something fun"));
        // Enter picks the first result.
        let subscription = cx.subscribe_in(&search, window, |picker, input, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                if let Some(e) = emoji::search(&input.read(cx).value()).first() {
                    picker.pick(e, window, cx);
                }
            }
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        let recent = backend.recent_emoji();
        let tab = if recent.is_empty() { Some(Category::Smileys) } else { None };
        Self { backend, search, tab, recent, _subscription: subscription }
    }

    /// The search box, focused while the picker is open.
    pub fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.search.read(cx).focus_handle(cx)
    }

    /// Searches for `query` (screenshots).
    pub fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_value(query.to_string(), window, cx));
    }

    fn pick(&mut self, e: &'static Emoji, window: &mut Window, cx: &mut Context<Self>) {
        remember(&mut self.recent, e.emoji);
        self.backend.save_recent_emoji(&self.recent);
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        cx.emit(Picked(e));
        cx.notify();
    }
}

/// Puts `emoji` first in `recent` (once), keeping at most [`MAX_RECENT`].
fn remember(recent: &mut Vec<String>, emoji: &str) {
    recent.retain(|e| e != emoji);
    recent.insert(0, emoji.to_string());
    recent.truncate(MAX_RECENT);
}

fn tab_label(tab: Option<Category>) -> &'static str {
    match tab {
        None => "Recent",
        Some(Category::Smileys) => "Smilies",
        Some(Category::Gestures) => "Hand gestures",
        Some(Category::People) => "People",
        Some(Category::Animals) => "Animals",
        Some(Category::Food) => "Food",
        Some(Category::Travel) => "Travel and places",
        Some(Category::Objects) => "Objects",
        Some(Category::Activities) => "Activities",
        Some(Category::Symbols) => "Symbols",
    }
}

fn tab_icon(tab: Option<Category>) -> Icon {
    let path = match tab {
        None => "icons/clock.svg",
        Some(Category::Smileys) => "icons/face-slightly-smiling.svg",
        Some(Category::Gestures) => "icons/hand.svg",
        Some(Category::People) => "icons/users.svg",
        Some(Category::Animals) => "icons/cat.svg",
        Some(Category::Food) => "icons/pizza.svg",
        Some(Category::Travel) => "icons/building.svg",
        Some(Category::Objects) => "icons/lightbulb.svg",
        Some(Category::Activities) => "icons/volleyball.svg",
        Some(Category::Symbols) => "icons/hash.svg",
    };
    Icon::empty().path(path)
}

impl Render for EmojiPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().to_string();
        let (title, shown): (SharedString, Vec<&'static Emoji>) = if !query.trim().is_empty() {
            ("Results".into(), emoji::search(&query))
        } else if let Some(c) = self.tab {
            (tab_label(self.tab).into(), emoji::all().iter().filter(|e| e.category == c).collect())
        } else {
            ("Recent".into(), self.recent.iter().filter_map(|e| emoji::by_emoji(e)).collect())
        };
        let theme = cx.theme();
        let empty = shown.is_empty().then(|| {
            div().p(SPACE_2).text_sm().text_color(theme.muted_foreground).child(if query.trim().is_empty() {
                "Emoji you use show up here."
            } else {
                "No emoji found."
            })
        });
        let tabs = std::iter::once(None).chain(Category::ALL.into_iter().map(Some)).map(|tab| {
            let active = query.trim().is_empty() && tab == self.tab;
            div()
                .id(SharedString::from(format!("emoji-tab-{}", tab_label(tab))))
                .size(rems(2.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(if active { theme.primary } else { theme.muted_foreground })
                .when(active, |d| d.bg(theme.list_hover))
                .hover(|d| d.bg(theme.list_hover))
                .tooltip(move |window, cx| Tooltip::new(tab_label(tab)).build(window, cx))
                .child(tab_icon(tab).size_4())
                .on_click(cx.listener(move |picker, _, window, cx| {
                    picker.tab = tab;
                    picker.search.update(cx, |s, cx| s.set_value("", window, cx));
                    cx.notify();
                }))
        });

        div()
            .w(px(CELL * COLUMNS as f32 + 24.))
            .flex()
            .flex_col()
            .gap(SPACE_2)
            .child(Input::new(&self.search).suffix(Icon::new(IconName::Search).size_4().text_color(theme.muted_foreground)))
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                div()
                    .id("emoji-grid")
                    .h(px(CELL * 6.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_wrap()
                    .content_start()
                    .children(empty)
                    .children(shown.into_iter().map(|e| {
                        div()
                            .id(SharedString::from(format!("emoji-{}", e.key)))
                            .size(px(CELL))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .text_2xl()
                            .cursor_pointer()
                            .hover(|d| d.bg(theme.list_hover))
                            .tooltip(move |window, cx| Tooltip::new(e.name).build(window, cx))
                            .child(e.emoji)
                            .on_click(cx.listener(move |picker, _, window, cx| picker.pick(e, window, cx)))
                    })),
            )
            .child(div().pt(SPACE_1).border_t_1().border_color(theme.border).flex().justify_between().children(tabs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_is_newest_first_unique_and_capped() {
        let mut recent = Vec::new();
        remember(&mut recent, "👍");
        remember(&mut recent, "🚀");
        remember(&mut recent, "👍");
        assert_eq!(recent, ["👍", "🚀"]);
        for i in 0..40 {
            remember(&mut recent, &i.to_string());
        }
        assert_eq!(recent.len(), MAX_RECENT);
        assert_eq!(recent[0], "39");
        assert!(!recent.contains(&"👍".to_string()));
    }
}
