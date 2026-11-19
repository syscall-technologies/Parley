//! GIF and sticker picker for the composer, like Teams': a "Search Giphy" box over a grid of
//! GIFs (trending-ish results for "hello" until you type), and the built-in sticker packs.

use crate::theme::{SPACE_HALF, SPACE_1, SPACE_2, SPACE_3};
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, SharedString, Subscription, Task, Window, div, img, prelude::*, px};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, IconName};
use teams_core::funstuff::{self, Gif, Sticker};

use crate::backend::Backend;

const CELL: f32 = 112.;
const COLUMNS: usize = 3;
/// Search waits this long after the last key.
const DEBOUNCE: Duration = Duration::from_millis(350);
/// What the GIF tab shows before anything is typed.
const START_QUERY: &str = "hello";

/// The user picked a GIF or sticker: the message HTML to send.
pub struct Picked(pub String);

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Gifs,
    Stickers,
}

pub struct GifPicker {
    backend: Arc<Backend>,
    search: Entity<InputState>,
    tab: Tab,
    gifs: Vec<Gif>,
    loading: bool,
    error: Option<SharedString>,
    stickers: Vec<Sticker>,
    pack: &'static str,
    _search_task: Option<Task<()>>,
    _subscription: Subscription,
}

impl EventEmitter<Picked> for GifPicker {}

impl GifPicker {
    pub fn new(backend: Arc<Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let policy = backend.policy();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search Giphy"));
        let subscription = cx.subscribe_in(&search, window, |picker, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                picker.search_later(cx);
            }
        });
        let stickers = funstuff::stickers();
        let pack = stickers.first().map_or("", |s| s.category);
        let mut picker = Self {
            backend,
            search,
            tab: if policy.gifs { Tab::Gifs } else { Tab::Stickers },
            gifs: Vec::new(),
            loading: false,
            error: None,
            stickers,
            pack,
            _search_task: None,
            _subscription: subscription,
        };
        if policy.gifs {
            picker.run_search(START_QUERY.to_string(), Duration::ZERO, cx);
        }
        picker
    }

    pub fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.search.read(cx).focus_handle(cx)
    }

    fn search_later(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_string();
        let query = if query.is_empty() { START_QUERY.to_string() } else { query };
        self.run_search(query, DEBOUNCE, cx);
    }

    /// Replacing the task drops (cancels) the previous search.
    fn run_search(&mut self, query: String, delay: Duration, cx: &mut Context<Self>) {
        self.loading = true;
        let backend = self.backend.clone();
        self._search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let result = backend.search_gifs(query).await.map_err(|e| e.to_string()).and_then(|r| r);
            _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(gifs) => (this.gifs, this.error) = (gifs, None),
                    Err(e) => this.error = Some(format!("Couldn't load GIFs: {e}").into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn tab_button(&self, tab: Tab, label: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let active = self.tab == tab;
        div()
            .id(label)
            .px(SPACE_3)
            .py(SPACE_1)
            .text_sm()
            .cursor_pointer()
            .border_b_2()
            .border_color(if active { theme.primary } else { gpui::transparent_black() })
            .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
            .child(label)
            .on_click(cx.listener(move |picker, _, _, cx| {
                picker.tab = tab;
                cx.notify();
            }))
    }
}

impl Render for GifPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let policy = self.backend.policy();
        let images = self.backend.images();
        let theme = cx.theme().clone();
        let cell = |id: SharedString, src: String, tooltip: SharedString, html: String, cx: &mut Context<Self>| {
            div()
                .id(id)
                .size(px(CELL))
                .p(SPACE_1)
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover))
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                .child(img(images.resolve(&src)).size_full().object_fit(gpui::ObjectFit::Contain))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(Picked(html.clone()))))
        };
        let grid = match self.tab {
            Tab::Gifs => {
                let note = match (&self.error, self.loading, self.gifs.is_empty()) {
                    (Some(e), _, _) => Some(e.clone()),
                    (None, true, true) => Some("Loading…".into()),
                    (None, false, true) => Some("No GIFs found.".into()),
                    _ => None,
                };
                let gifs: Vec<_> = self.gifs.clone();
                div()
                    .children(note.map(|n| div().p(SPACE_2).text_sm().text_color(theme.muted_foreground).child(n)))
                    .children(gifs.into_iter().enumerate().map(|(i, g)| {
                        let html = funstuff::gif_html(&g);
                        cell(format!("gif-{i}").into(), g.preview, g.title.into(), html, cx)
                    }))
            }
            Tab::Stickers => {
                let shown: Vec<_> = self.stickers.iter().filter(|s| s.category == self.pack).cloned().collect();
                div().children(shown.into_iter().map(|s| cell(format!("sticker-{}", s.id).into(), s.url(), s.name().into(), s.html(), cx)))
            }
        };
        let mut packs: Vec<&'static str> = self.stickers.iter().map(|s| s.category).collect();
        packs.dedup();
        let pack_tabs = (self.tab == Tab::Stickers).then(|| {
            div().flex().flex_wrap().gap(SPACE_1).children(packs.into_iter().map(|pack| {
                let active = pack == self.pack;
                div()
                    .id(SharedString::from(format!("pack-{pack}")))
                    .px(SPACE_2)
                    .py(SPACE_HALF)
                    .rounded(px(10.))
                    .text_xs()
                    .cursor_pointer()
                    .border_1()
                    .border_color(if active { theme.primary } else { theme.border })
                    .when(active, |d| d.text_color(theme.primary))
                    .child(pack)
                    .on_click(cx.listener(move |picker, _, _, cx| {
                        picker.pack = pack;
                        cx.notify();
                    }))
            }))
        });

        div()
            .w(px(CELL * COLUMNS as f32 + 24.))
            .flex()
            .flex_col()
            .gap(SPACE_2)
            .child(
                div()
                    .flex()
                    .border_b_1()
                    .border_color(theme.border)
                    .when(policy.gifs, |d| d.child(self.tab_button(Tab::Gifs, "GIFs", cx)))
                    .when(policy.stickers, |d| d.child(self.tab_button(Tab::Stickers, "Stickers", cx))),
            )
            .when(self.tab == Tab::Gifs, |d| {
                d.child(Input::new(&self.search).suffix(Icon::new(IconName::Search).size_4().text_color(theme.muted_foreground)))
            })
            .children(pack_tabs)
            .child(div().id("gif-grid").h(px(CELL * 3.)).overflow_y_scroll().child(grid.flex().flex_wrap().content_start()))
            .when(self.tab == Tab::Gifs, |d| {
                d.child(div().text_xs().text_color(theme.muted_foreground).flex().justify_end().child("Powered by GIPHY"))
            })
    }
}
