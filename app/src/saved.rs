//! Teams' "Saved" page (avatar menu → Saved): the messages we saved, newest first; a click
//! opens the message in its chat, the bookmark unsaves it.

use crate::theme::{SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_5, SPACE_6, SPACE_8};
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{Context, EventEmitter, FontWeight, SharedString, Window, div, prelude::*, px, rems};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Icon, Sizable};
use gpui_kit_assets::IconName as Lucide;
use teams_core::chat::{Message, Starred};
use teams_core::richtext;

use crate::backend::Backend;
use crate::conversation::format_time;

/// Open message `id` in conversation `conv` (titled `title`).
pub struct OpenSaved {
    pub conv: String,
    pub title: SharedString,
    pub id: String,
}

pub struct SavedView {
    backend: Arc<Backend>,
    /// Chat and channel titles by conversation id.
    titles: HashMap<String, SharedString>,
    /// Senders' names by MRI (a copy's `imdisplayname` is whoever saved it, not the sender).
    names: HashMap<String, String>,
    /// `None` while loading.
    items: Option<Result<Vec<(Message, Starred)>, String>>,
}

impl EventEmitter<OpenSaved> for SavedView {}

impl SavedView {
    pub fn new(backend: Arc<Backend>, titles: HashMap<String, SharedString>, cx: &mut Context<Self>) -> Self {
        let mut view = Self { backend, titles, names: HashMap::new(), items: None };
        view.load(cx);
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (task, backend) = (self.backend.saved(), self.backend.clone());
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let items: Result<Vec<_>, _> = result.map(|list| list.into_iter().filter_map(|m| Starred::of(&m).map(|s| (m, s))).collect());
            let mris = items.iter().flatten().map(|(_, s)| s.mri.clone()).collect();
            let names = backend.names(mris).await.ok().and_then(Result::ok).unwrap_or_default();
            this.update(cx, |view, cx| {
                view.items = Some(items);
                view.names = names;
                cx.notify();
            })
        })
        .detach();
    }

    fn unsave(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(Ok(items)) = &mut self.items else { return };
        if ix >= items.len() {
            return;
        }
        let (_, s) = items.remove(ix);
        let task = self.backend.unsave(s.thread_id, s.message_id);
        cx.spawn(async move |this, cx| {
            if let Ok(Err(e)) = task.await {
                log::warn!("unsave: {e}");
                let _ = this.update(cx, |view, cx| view.load(cx));
            }
        })
        .detach();
        cx.notify();
    }
}

impl Render for SavedView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mut col = div()
            .id("saved-page")
            .size_full()
            .overflow_y_scroll()
            .px(SPACE_8)
            .py(SPACE_6)
            .flex()
            .flex_col()
            .items_center()
            .child(div().w_full().max_w(rems(56.25)).text_xl().font_weight(FontWeight::BOLD).pb(SPACE_3).child("Saved"));
        let note = |t: String| div().w_full().max_w(rems(56.25)).py(SPACE_2).text_sm().text_color(theme.muted_foreground).child(t);
        let items = match &self.items {
            None => return col.child(note("Loading…".into())),
            Some(Err(e)) => return col.child(note(format!("Couldn't load your saved messages: {e}"))),
            Some(Ok(items)) if items.is_empty() => return col.child(note("Save messages to see them here.".into())),
            Some(Ok(items)) => items,
        };
        for (ix, (m, s)) in items.iter().enumerate() {
            let name = self.names.get(&s.mri).cloned().unwrap_or_else(|| "Unknown user".into());
            let title = self.titles.get(&s.thread_id).cloned().unwrap_or_default();
            let when = s
                .original_compose_time
                .as_deref()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|t| format_time(t.timestamp_millis()))
                .unwrap_or_default();
            let text = richtext::html_to_plain(&m.content).split_whitespace().collect::<Vec<_>>().join(" ");
            let (conv, id, t) = (s.thread_id.clone(), s.message_id.clone(), title.clone());
            col = col.child(
                div()
                    .id(("saved", ix))
                    .w_full()
                    .max_w(rems(56.25))
                    .flex_none()
                    .px(SPACE_5)
                    .py(SPACE_4)
                    .mb(SPACE_3)
                    .rounded(px(8.))
                    .bg(theme.secondary)
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.list_hover))
                    .flex()
                    .gap(SPACE_3)
                    .child(crate::avatar::sized(crate::avatar::person(&self.backend, Some(&s.mri).filter(|m| !m.is_empty()).map(String::as_str), &name), crate::theme::AVATAR_MD))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(SPACE_1)
                            .child(
                                div()
                                    .flex()
                                    .gap(SPACE_2)
                                    .text_sm()
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                                    .child(div().text_color(theme.muted_foreground).child(when)),
                            )
                            .child(div().w_full().text_sm().line_clamp(3).child(text))
                            .when(!title.is_empty(), |d| d.child(div().text_xs().text_color(theme.muted_foreground).truncate().child(title))),
                    )
                    .child(
                        Button::new(("unsave", ix))
                            .ghost()
                            .small()
                            .icon(Icon::new(Lucide::BookmarkCheck))
                            .tooltip("Unsave this message")
                            .on_click(cx.listener(move |view, _, _, cx| {
                                cx.stop_propagation();
                                view.unsave(ix, cx);
                            })),
                    )
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSaved { conv: conv.clone(), title: t.clone(), id: id.clone() }))),
            );
        }
        col
    }
}
