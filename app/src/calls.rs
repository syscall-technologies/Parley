//! Calls tab: call history from `48:calllogs`, like Teams' Calls → History.
//! Read-only: no calls can be placed yet (M9), and the history is never written.

use crate::theme::{SPACE_HALF, SPACE_1, SPACE_2, SPACE_3, SPACE_4};
use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Local, NaiveDateTime};
use gpui::{AnyElement, Context, EventEmitter, FontWeight, ScrollHandle, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme, Disableable as _, Icon, Sizable as _};
use teams_core::calls::{self, CallKind, CallLog, Direction, Outcome, Party};

use crate::backend::Backend;
use crate::calendar::OpenConversation;
use crate::conversation::OpenChatWith;

/// Logs kept from the cache (Teams keeps a few months).
const HISTORY: u32 = 200;

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Missed,
    Incoming,
    Outgoing,
}

pub struct CallsView {
    backend: Arc<Backend>,
    me: String,
    /// Newest first.
    logs: Vec<CallLog>,
    filter: Filter,
    /// Names of people the logs only give by MRI.
    names: HashMap<String, String>,
    /// Newest log id seen, here or in Teams (missed calls after it make the rail badge).
    seen: i64,
    hovered: Option<usize>,
    scroll: ScrollHandle,
}

impl EventEmitter<OpenConversation> for CallsView {}
impl EventEmitter<OpenChatWith> for CallsView {}

impl CallsView {
    pub fn new(backend: Arc<Backend>, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            me: format!("8:orgid:{}", backend.me),
            seen: backend.cached_calls_seen(),
            backend,
            logs: Vec::new(),
            filter: Filter::All,
            names: HashMap::new(),
            hovered: None,
            scroll: ScrollHandle::new(),
        };
        view.load(cx);
        view
    }

    /// Cache first, then the server.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
        let task = self.backend.sync_messages(calls::CALL_LOGS.to_string(), HISTORY);
        let seen = self.backend.calls_seen();
        cx.spawn(async move |this, cx| {
            if let Ok(id) = seen.await {
                let _ = this.update(cx, |view, cx| {
                    view.seen = view.seen.max(id);
                    cx.notify();
                });
            }
            if let Ok(Ok(messages)) = task.await {
                let _ = this.update(cx, |view, cx| view.set_logs(&messages, cx));
            }
        })
        .detach();
    }

    /// From the cache (after a push).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let messages = self.backend.cached_window(calls::CALL_LOGS, HISTORY);
        self.set_logs(&messages, cx);
    }

    fn set_logs(&mut self, messages: &[teams_core::chat::Message], cx: &mut Context<Self>) {
        let mut logs: Vec<CallLog> = messages.iter().filter_map(|m| CallLog::from_message(m, &self.me)).collect();
        logs.sort_by(|a, b| b.start_ms.cmp(&a.start_ms));
        self.logs = logs;
        let mut unknown: Vec<String> = self
            .logs
            .iter()
            .flat_map(|l| &l.others)
            .filter(|p| p.name.is_none() && p.mri.starts_with("8:") && !self.names.contains_key(&p.mri))
            .map(|p| p.mri.clone())
            .collect();
        unknown.sort();
        unknown.dedup();
        if !unknown.is_empty() {
            let task = self.backend.names(unknown);
            cx.spawn(async move |this, cx| {
                if let Ok(Ok(names)) = task.await {
                    let _ = this.update(cx, |view, cx| {
                        view.names.extend(names);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }

    /// Missed calls since the history was last seen (the rail badge).
    pub fn unseen_missed(&self) -> usize {
        calls::unseen_missed(&self.logs, self.seen)
    }

    /// The Calls tab was opened: clears the badge (locally; Teams' horizon is left alone).
    pub fn mark_seen(&mut self, cx: &mut Context<Self>) {
        let newest = self.logs.iter().filter_map(|l| l.id.parse::<i64>().ok()).max().unwrap_or(0);
        if newest > self.seen {
            self.seen = newest;
            self.backend.mark_calls_seen(newest);
            cx.notify();
        }
    }

    fn name(&self, p: &Party) -> String {
        self.names
            .get(&p.mri)
            .cloned()
            .or_else(|| p.name.clone())
            .unwrap_or_else(|| p.mri.strip_prefix("4:").map_or_else(|| "Unknown".to_string(), str::to_string))
    }

    /// "Ann", "Ann and Bob", "Ann, Bob and 2 others".
    fn title(&self, log: &CallLog) -> String {
        let names: Vec<String> = log.others.iter().map(|p| self.name(p)).collect();
        match names.as_slice() {
            [] => "Unknown".to_string(),
            [one] => one.clone(),
            [a, b] => format!("{a} and {b}"),
            [a, b, rest @ ..] => format!("{a}, {b} and {} others", rest.len()),
        }
    }

    fn visible(&self) -> impl Iterator<Item = (usize, &CallLog)> {
        self.logs.iter().enumerate().filter(|(_, l)| match self.filter {
            Filter::All => true,
            Filter::Missed => l.is_missed(),
            Filter::Incoming => l.direction == Direction::Incoming,
            Filter::Outgoing => l.direction == Direction::Outgoing,
        })
    }

    fn open_chat(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(log) = self.logs.get(ix) else { return };
        match (&log.thread_id, log.kind) {
            (Some(id), CallKind::Group | CallKind::Meeting) => {
                let title = self.title(log).into();
                cx.emit(OpenConversation { id: id.clone(), title })
            }
            _ => {
                if let Some(p) = log.others.iter().find(|p| p.mri.starts_with("8:")) {
                    cx.emit(OpenChatWith(p.mri.clone()));
                }
            }
        }
    }

    fn render_row(&self, ix: usize, log: &CallLog, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let missed = log.is_missed();
        let first = log.others.first();
        let title = self.title(log);
        let avatar = crate::avatar::person(&self.backend, first.map(|p| p.mri.as_str()), &first.map(|p| self.name(p)).unwrap_or_default());
        let (icon, what) = match (log.direction, log.outcome) {
            (Direction::Incoming, Outcome::Answered) => ("icons/phone-incoming.svg", "Incoming"),
            (Direction::Incoming, Outcome::Missed) => ("icons/phone-missed.svg", "Missed"),
            (Direction::Incoming, Outcome::Declined) => ("icons/phone-missed.svg", "Declined"),
            (Direction::Outgoing, Outcome::Answered) => ("icons/phone-outgoing.svg", "Outgoing"),
            (Direction::Outgoing, _) => ("icons/phone-outgoing.svg", "Outgoing, not answered"),
        };
        let kind = match log.kind {
            CallKind::OneOnOne => None,
            CallKind::Group => Some("Group call"),
            CallKind::Meeting => Some("Meeting"),
            CallKind::Phone => Some("Phone"),
        };
        let detail = kind.map_or_else(|| what.to_string(), |k| format!("{what} · {k}"));
        let muted = theme.muted_foreground;
        let can_chat = log.others.iter().any(|p| p.mri.starts_with("8:")) || log.thread_id.is_some();
        let hovered = self.hovered == Some(ix);
        let actions = div()
            .flex()
            .gap(SPACE_1)
            .when(!hovered, |d| d.invisible())
            .when(can_chat, |d| {
                d.child(
                    Button::new(("call-chat", ix))
                        .ghost()
                        .small()
                        .icon(Icon::empty().path("icons/message-circle.svg"))
                        .tooltip("Chat")
                        .on_click(cx.listener(move |view, _, _, cx| view.open_chat(ix, cx))),
                )
            })
            .child(
                Button::new(("call-call", ix))
                    .ghost()
                    .small()
                    .icon(Icon::empty().path("icons/phone.svg"))
                    .disabled(true)
                    .tooltip("Calling arrives with M9"),
            );
        div()
            .id(("call", ix))
            .mx(SPACE_2)
            .px(SPACE_3)
            .py(SPACE_2)
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(SPACE_3)
            .hover(|d| d.bg(theme.list_hover))
            .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                if *hovered {
                    view.hovered = Some(ix);
                } else if view.hovered == Some(ix) {
                    view.hovered = None;
                }
                cx.notify();
            }))
            .child(div().flex_none().child(avatar))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(SPACE_HALF)
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(missed, |d| d.text_color(theme.danger))
                            .child(title),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACE_1)
                            .text_xs()
                            .text_color(if missed { theme.danger } else { muted })
                            .child(Icon::empty().path(icon).size_3())
                            .child(detail),
                    ),
            )
            .child(actions)
            .child(div().w(px(72.)).flex_none().text_xs().text_color(muted).text_right().child(log.duration_secs.map(calls::format_duration).unwrap_or_default()))
            .child(div().w(px(110.)).flex_none().text_xs().text_color(muted).text_right().child(when_ms(log.start_ms)))
            .into_any_element()
    }
}

/// Today "14:05", then "Yesterday 14:05", the weekday for the last week, the date before.
fn when(t: NaiveDateTime, now: NaiveDateTime) -> String {
    match (now.date() - t.date()).num_days() {
        0 => t.format("%H:%M").to_string(),
        1 => t.format("Yesterday %H:%M").to_string(),
        2..=6 => t.format("%a %H:%M").to_string(),
        _ => t.format("%d/%m/%Y").to_string(),
    }
}

fn when_ms(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms).map_or_else(String::new, |t| when(t.with_timezone(&Local).naive_local(), Local::now().naive_local()))
}

impl Render for CallsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chips = div().px(SPACE_4).pb(SPACE_2).flex().gap(SPACE_1).children(
            [(Filter::All, "All"), (Filter::Missed, "Missed"), (Filter::Incoming, "Incoming"), (Filter::Outgoing, "Outgoing")].into_iter().map(
                |(f, label)| {
                    let theme = cx.theme();
                    let active = self.filter == f;
                    div()
                        .id(label)
                        .px(SPACE_2)
                        .py(SPACE_HALF)
                        .rounded_full()
                        .border_1()
                        .border_color(if active { theme.primary } else { theme.border })
                        .when(active, |d| d.bg(theme.primary.opacity(0.15)).text_color(theme.primary))
                        .text_xs()
                        .cursor_pointer()
                        .child(label)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.filter = f;
                            view.hovered = None;
                            cx.notify();
                        }))
                },
            ),
        );
        let rows: Vec<AnyElement> = self.visible().map(|(ix, log)| self.render_row(ix, log, cx)).collect();
        let theme = cx.theme();
        let empty = rows.is_empty().then(|| div().px(SPACE_4).py(SPACE_3).text_sm().text_color(theme.muted_foreground).child("No calls."));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(56.))
                    .flex_none()
                    .px(SPACE_4)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_lg().font_weight(FontWeight::BOLD).child("History"))
                    .child(
                        Button::new("make-call")
                            .small()
                            .icon(Icon::empty().path("icons/phone.svg"))
                            .label("Call")
                            .disabled(true)
                            .tooltip("Calling arrives with M9"),
                    ),
            )
            .child(chips)
            .children(empty)
            .child(div().id("call-history").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).pb(SPACE_2).children(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_is_relative_to_now() {
        let at = |s: &str| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap();
        let now = at("2026-11-03 10:00");
        assert_eq!(when(at("2026-11-03 08:05"), now), "08:05");
        assert_eq!(when(at("2026-11-02 23:59"), now), "Yesterday 23:59");
        assert_eq!(when(at("2026-10-30 15:24"), now), "Fri 15:24");
        assert_eq!(when(at("2026-10-27 09:41"), now), "27/10/2026");
    }
}
