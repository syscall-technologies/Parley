//! Conversation pane: message history of one chat or channel.

use std::sync::Arc;

use chrono::{DateTime, Local};
use gpui::{
    AnyElement, Context, ElementId, FontWeight, ListAlignment, ListState, SharedString, Window, div, list,
    prelude::*, px,
};
use gpui_component::text::{TextView, TextViewStyle};
use gpui_component::{ActiveTheme, Sizable, avatar::Avatar};
use teams_core::chat::Message;
use teams_core::richtext::{self, Display};

use crate::backend::{Backend, VISIBLE_MESSAGES};
use crate::theme;

/// Consecutive messages from the same sender within this window share one header (like Teams).
const GROUP_WINDOW_MS: i64 = 5 * 60 * 1000;

struct Row {
    id: SharedString,
    sender: SharedString,
    mine: bool,
    time: SharedString,
    show_header: bool,
    display: Display,
    edited: bool,
}

pub struct ConversationView {
    backend: Arc<Backend>,
    conv: String,
    title: SharedString,
    rows: Vec<Row>,
    list: ListState,
    limit: u32,
    loading_older: bool,
    at_beginning: bool,
    /// "Name is typing…", cleared by ClearTyping or after a few seconds.
    typing: Option<(SharedString, std::time::Instant)>,
    error: Option<SharedString>,
}

/// Teams re-sends Control/Typing every few seconds while someone types.
const TYPING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

impl ConversationView {
    pub fn new(backend: Arc<Backend>, conv: String, title: SharedString, cx: &mut Context<Self>) -> Self {
        let list = ListState::new(0, ListAlignment::Bottom, px(800.));
        let weak = cx.entity().downgrade();
        list.set_scroll_handler(move |event, _window, cx| {
            let Some(view) = weak.upgrade() else { return };
            if event.visible_range.start == 0 && event.is_scrolled {
                view.update(cx, |view, cx| view.load_older(cx));
            }
        });
        let mut view = Self {
            backend: backend.clone(),
            conv: conv.clone(),
            title,
            rows: Vec::new(),
            list,
            limit: VISIBLE_MESSAGES,
            loading_older: false,
            at_beginning: false,
            typing: None,
            error: None,
        };
        view.set_messages(&backend.cached_messages(&conv));
        view.refresh(cx);
        view
    }

    pub fn conv(&self) -> &str {
        &self.conv
    }

    /// Pulls new messages from the server.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let task = self.backend.sync_messages(self.conv.clone(), self.limit);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |view, cx| {
                match result {
                    Ok(messages) => view.set_messages(&messages),
                    Err(e) => view.error = Some(e.into()),
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// Re-reads the visible window from the cache (after a pushed message was stored).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let messages = self.backend.cached_window(&self.conv, self.limit);
        self.typing = None;
        self.set_messages(&messages);
        cx.notify();
    }

    pub fn set_typing(&mut self, who: Option<String>, cx: &mut Context<Self>) {
        self.typing = who.map(|w| {
            let name = if w.is_empty() { "Someone".to_string() } else { w };
            (format!("{name} is typing…").into(), std::time::Instant::now())
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_TIMEOUT).await;
            let _ = this.update(cx, |view, cx| {
                if view.typing.as_ref().is_some_and(|(_, at)| at.elapsed() >= TYPING_TIMEOUT) {
                    view.typing = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        if self.loading_older || self.at_beginning {
            return;
        }
        self.loading_older = true;
        let task = self.backend.load_older(self.conv.clone(), self.limit);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |view, cx| {
                view.loading_older = false;
                match result {
                    Ok(Some(messages)) => {
                        let added = messages.len().saturating_sub(view.rows.len());
                        view.limit = messages.len() as u32;
                        view.rows = rows(&messages, &view.backend.me);
                        // Prepend without moving what the user is looking at.
                        view.list.splice(0..0, added);
                    }
                    Ok(None) => view.at_beginning = true,
                    Err(e) => view.error = Some(e.into()),
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// `reset` clears the scroll anchor; with bottom alignment the list then
    /// follows the newest message, re-measuring rows as they grow.
    fn set_messages(&mut self, messages: &[Message]) {
        self.rows = rows(messages, &self.backend.me);
        self.list.reset(self.rows.len());
    }

    /// Called when content changed height (e.g. an image finished loading).
    pub fn content_resized(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    fn render_row(&mut self, ix: usize, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix) else { return div().into_any_element() };
        let theme = cx.theme();
        let top = if row.show_header { px(14.) } else { px(2.) };

        let body = match &row.display {
            Display::Notice(text) => {
                return div()
                    .w_full()
                    .pt(px(10.))
                    .pb(px(4.))
                    .flex()
                    .justify_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("{text} · {}", row.time))
                    .into_any_element();
            }
            Display::Deleted => div()
                .italic()
                .text_color(theme.muted_foreground)
                .child("This message has been deleted.")
                .into_any_element(),
            Display::Html(html) => {
                let images = self.backend.images();
                TextView::html(ElementId::Name(row.id.clone()), html.clone())
                    .style(TextViewStyle { paragraph_gap: gpui::rems(0.25), ..Default::default() })
                    .selectable(true)
                    .image_source(move |uri| images.resolve(uri))
                    .on_link_click(|url, _, _, cx| {
                        if !url.starts_with("mention:") {
                            cx.open_url(url);
                        }
                    })
                    .into_any_element()
            }
        };

        let edited = row.edited.then(|| div().text_xs().text_color(theme.muted_foreground).child("Edited"));
        let bubble = div()
            .max_w(px(720.))
            .px_3()
            .py_2()
            .rounded(px(6.))
            .bg(theme::color(if row.mine { theme::OWN_BUBBLE } else { theme::OTHER_BUBBLE }))
            .child(body)
            .children(edited);

        if row.mine {
            return div()
                .w_full()
                .pt(top)
                .px_6()
                .flex()
                .flex_col()
                .items_end()
                .when(row.show_header, |d| d.child(div().text_xs().text_color(theme.muted_foreground).child(row.time.clone())))
                .child(bubble)
                .into_any_element();
        }

        let avatar_col = div().w(px(32.)).flex_none().when(row.show_header, |d| {
            d.child(Avatar::new().name(row.sender.clone()).with_size(gpui_component::Size::Small))
        });
        let header = row.show_header.then(|| {
            div()
                .flex()
                .gap_2()
                .text_xs()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(row.sender.clone()))
                .child(div().text_color(theme.muted_foreground).child(row.time.clone()))
        });
        div()
            .w_full()
            .pt(top)
            .px_6()
            .flex()
            .gap_2()
            .child(avatar_col)
            .child(div().flex().flex_col().gap_1().min_w_0().children(header).child(bubble))
            .into_any_element()
    }
}

fn rows(messages: &[Message], me: &str) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::with_capacity(messages.len());
    let mut prev: Option<(&str, i64, bool)> = None;
    for m in messages {
        let display = richtext::display(m);
        let is_notice = matches!(display, Display::Notice(_));
        let sender_mri = m.sender_mri();
        let at = m.arrival_ms();
        let show_header = match prev {
            Some((p, t, was_notice)) => was_notice || p != sender_mri || at - t > GROUP_WINDOW_MS,
            None => true,
        };
        prev = Some((sender_mri, at, is_notice));
        out.push(Row {
            id: m.id.clone().into(),
            sender: m.display_name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| "Unknown".into()).into(),
            mine: sender_mri.ends_with(me),
            time: format_time(at).into(),
            show_header,
            edited: m.is_edited() && !m.is_deleted(),
            display,
        });
    }
    out
}

/// "14:05" today, "Mon 14:05" this week, "29/10 14:05" otherwise (local time).
pub fn format_time(ms: i64) -> String {
    let Some(t) = DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(&Local)) else {
        return String::new();
    };
    let now = Local::now();
    let days = (now.date_naive() - t.date_naive()).num_days();
    match days {
        0 => t.format("%H:%M").to_string(),
        1..=6 => t.format("%a %H:%M").to_string(),
        _ => t.format("%d/%m/%Y %H:%M").to_string(),
    }
}

impl Render for ConversationView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let header = div()
            .h(px(56.))
            .flex_none()
            .px_6()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .gap_3()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(self.title.clone()))
            .children(self.typing.as_ref().map(|(t, _)| {
                div().text_xs().italic().text_color(theme.muted_foreground).child(t.clone())
            }));
        let error = self.error.clone().map(|e| {
            div().px_6().py_1().text_xs().text_color(theme.danger).child(e)
        });
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::color(theme::CHAT_BG))
            .child(header.bg(theme.background))
            .children(error)
            .child(
                list(self.list.clone(), cx.processor(Self::render_row))
                    .flex_1()
                    .pb_4(),
            )
    }
}
