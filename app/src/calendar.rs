//! Calendar tab: day / work week / week grid, like the Teams calendar.

use crate::theme::{SPACE_HALF, SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_6};
use std::sync::Arc;

use chrono::{DateTime, Datelike, Duration as Days, Local, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Timelike};
use gpui::{
    AnyElement, Context, EventEmitter, FontWeight, Hsla, ScrollHandle, SharedString, Window, div, point, prelude::*,
    px, rems,
};
use gpui_component::ActiveTheme;
use teams_core::calendar::Event;

use crate::backend::Backend;
use crate::theme;

const HOUR_HEIGHT: f32 = 48.;
const GUTTER: f32 = 56.;
/// Scroll to this hour when a week is shown.
const FIRST_VISIBLE_HOUR: f32 = 7.;

/// Asks the shell to join a meeting in the app (the pre-join screen first).
pub struct JoinMeeting {
    pub meeting: teams_core::calling::MeetingRef,
    pub title: SharedString,
    /// What pressed Join (logged with every join).
    pub source: String,
}

/// Asks the shell to open a conversation (the meeting chat).
pub struct OpenConversation {
    pub id: String,
    pub title: SharedString,
}

#[derive(Clone, Copy, PartialEq)]
enum Span {
    Day,
    WorkWeek,
    Week,
}

impl Span {
    fn days(self) -> i64 {
        match self {
            Span::Day => 1,
            Span::WorkWeek => 5,
            Span::Week => 7,
        }
    }
}

pub struct CalendarView {
    backend: Arc<Backend>,
    span: Span,
    /// First day shown (Monday for week views).
    start: NaiveDate,
    events: Vec<Event>,
    selected: Option<usize>,
    loading: bool,
    error: Option<SharedString>,
    scroll: ScrollHandle,
    /// The pointer is over the in-app Join, and was when it went down (see `ConversationView::join_armed`).
    join_hovered: bool,
    join_armed: bool,
}

impl EventEmitter<OpenConversation> for CalendarView {}
impl EventEmitter<JoinMeeting> for CalendarView {}

impl CalendarView {
    pub fn new(backend: Arc<Backend>, cx: &mut Context<Self>) -> Self {
        let scroll = ScrollHandle::new();
        scroll.set_offset(point(px(0.), px(-FIRST_VISIBLE_HOUR * HOUR_HEIGHT)));
        let mut view = Self {
            backend,
            span: Span::WorkWeek,
            start: monday(Local::now().date_naive()),
            events: Vec::new(),
            selected: None,
            loading: false,
            error: None,
            scroll,
            join_hovered: false,
            join_armed: false,
        };
        view.load(cx);
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let to_utc = |d: NaiveDate| day_start(d).map(|t| t.to_utc());
        let (Some(from), Some(to)) = (to_utc(self.start), to_utc(self.start + Days::days(self.span.days()))) else { return };
        let shown = (self.start, self.span);
        let fmt = |t: DateTime<chrono::Utc>| t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
        self.loading = true;
        self.selected = None;
        let task = self.backend.calendar(fmt(from), fmt(to));
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |view, cx| {
                // Clicking "›" twice quickly: only the answer for the week now shown counts.
                if (view.start, view.span) != shown {
                    return;
                }
                view.loading = false;
                match result {
                    Ok(events) => {
                        view.events = events.into_iter().filter(|e| !e.is_cancelled || e.my_response_type == "Organizer").collect();
                        view.error = None;
                    }
                    Err(e) => view.error = Some(e.into()),
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn set_span(&mut self, span: Span, cx: &mut Context<Self>) {
        self.span = span;
        self.start = if span == Span::Day { Local::now().date_naive() } else { monday(self.start) };
        self.load(cx);
    }

    fn shift(&mut self, dir: i64, cx: &mut Context<Self>) {
        let step = if self.span == Span::Day { 1 } else { 7 };
        self.start += Days::days(step * dir);
        self.load(cx);
    }

    fn today(&mut self, cx: &mut Context<Self>) {
        let today = Local::now().date_naive();
        self.start = if self.span == Span::Day { today } else { monday(today) };
        self.load(cx);
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let end = self.start + Days::days(self.span.days() - 1);
        let label = if self.span == Span::Day {
            self.start.format("%A %e %B %Y").to_string()
        } else {
            format!("{} – {}", self.start.format("%e %b"), end.format("%e %b %Y"))
        };
        let button = |id: &'static str, text: &'static str, active: bool| {
            div()
                .id(id)
                .px(SPACE_3)
                .py(SPACE_1)
                .rounded(px(4.))
                .border_1()
                .border_color(if active { theme.primary } else { theme.border })
                .when(active, |d| d.text_color(theme.primary))
                .text_sm()
                .cursor_pointer()
                .child(text)
        };
        div()
            .h(rems(3.5))
            .flex_none()
            .px(SPACE_6)
            .flex()
            .items_center()
            .gap(SPACE_2)
            .border_b_1()
            .border_color(theme.border)
            .child(button("cal-today", "Today", false).on_click(cx.listener(|v, _, _, cx| v.today(cx))))
            .child(button("cal-prev", "‹", false).on_click(cx.listener(|v, _, _, cx| v.shift(-1, cx))))
            .child(button("cal-next", "›", false).on_click(cx.listener(|v, _, _, cx| v.shift(1, cx))))
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).ml(SPACE_2).child(label))
            .child(div().flex_1())
            .children(self.loading.then(|| div().text_xs().text_color(theme.muted_foreground).child("Loading…")))
            .child(button("cal-day", "Day", self.span == Span::Day).on_click(cx.listener(|v, _, _, cx| v.set_span(Span::Day, cx))))
            .child(
                button("cal-workweek", "Work week", self.span == Span::WorkWeek)
                    .on_click(cx.listener(|v, _, _, cx| v.set_span(Span::WorkWeek, cx))),
            )
            .child(button("cal-week", "Week", self.span == Span::Week).on_click(cx.listener(|v, _, _, cx| v.set_span(Span::Week, cx))))
    }

    fn render_grid(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (border, muted, primary) = (cx.theme().border, cx.theme().muted_foreground, cx.theme().primary);
        let today = Local::now().date_naive();
        let days: Vec<NaiveDate> = (0..self.span.days()).map(|i| self.start + Days::days(i)).collect();

        let header = div().flex().pl(px(GUTTER)).border_b_1().border_color(border).children(days.iter().map(|d| {
            let is_today = *d == today;
            div()
                .flex_1()
                .py(SPACE_2)
                .px(SPACE_2)
                .text_sm()
                .when(is_today, |x| x.text_color(primary).font_weight(FontWeight::BOLD))
                .child(d.format("%a %e").to_string())
        }));

        let gutter = div().w(px(GUTTER)).flex_none().children((0..24).map(|h| {
            div()
                .h(px(HOUR_HEIGHT))
                .pr(SPACE_2)
                .flex()
                .justify_end()
                .text_xs()
                .text_color(muted)
                .child(format!("{h:02}:00"))
        }));

        let mut columns = div().flex_1().flex();
        for day in &days {
            let mut col = div()
                .flex_1()
                .relative()
                .border_l_1()
                .border_color(border)
                .children((0..24).map(|_| div().h(px(HOUR_HEIGHT)).border_b_1().border_color(border.opacity(0.4))));
            for (ix, lane, lanes) in layout_day(&self.events, *day) {
                col = col.child(self.render_event(ix, lane, lanes, *day, cx));
            }
            if *day == today {
                let now = Local::now();
                let y = (now.hour() as f32 + now.minute() as f32 / 60.) * HOUR_HEIGHT;
                col = col.child(div().absolute().left_0().right_0().top(px(y)).h(px(2.)).bg(gpui::red()));
            }
            columns = columns.child(col);
        }

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("cal-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().flex().child(gutter).child(columns)),
            )
    }

    fn render_event(&self, ix: usize, lane: usize, lanes: usize, day: NaiveDate, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let e = &self.events[ix];
        let (Some(start), Some(end)) = (parse(&e.start_time), parse(&e.end_time)) else { return div().into_any_element() };
        // Clip multi-day events to this day.
        let (Some(day_start), Some(day_end)) = (day_start(day), day_start(day + Days::days(1))) else { return div().into_any_element() };
        let from = start.max(day_start);
        let to = end.min(day_end);
        let minutes = |t: DateTime<Local>| (t - day_start).num_minutes() as f32;
        let top = minutes(from) / 60. * HOUR_HEIGHT;
        let height = ((minutes(to) - minutes(from)) / 60. * HOUR_HEIGHT).max(18.);
        let width = 100. / lanes as f32;
        let (bg, border): (Hsla, Hsla) = match e.show_as.as_str() {
            "Oof" => (theme::color(0xb4009e).opacity(0.2), theme::color(0xb4009e)),
            "Free" => (theme.background, theme.border),
            "Tentative" => (theme.background, theme.primary),
            _ => (theme.primary.opacity(0.18), theme.primary),
        };
        let selected = self.selected == Some(ix);
        div()
            .id(("event", ix))
            .absolute()
            .top(px(top))
            .h(px(height))
            .left(gpui::relative(lane as f32 * width / 100.))
            .w(gpui::relative(width / 100.))
            .p(SPACE_HALF)
            .child(
                div()
                    .size_full()
                    .px(SPACE_1)
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(bg)
                    .border_l_4()
                    .border_color(border)
                    .when(selected, |d| d.border_1().border_l_4().border_color(theme.primary))
                    .text_xs()
                    .cursor_pointer()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(e.is_cancelled, |d| d.line_through())
                            .child(e.subject.clone()),
                    )
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(format!("{} – {}", start.format("%H:%M"), end.format("%H:%M"))),
                    ),
            )
            .on_click(cx.listener(move |view, _, _, cx| {
                view.selected = Some(ix);
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_details(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let e = self.events.get(self.selected?)?;
        let theme = cx.theme();
        let (start, end) = (parse(&e.start_time)?, parse(&e.end_time)?);
        let line = |label: &'static str, value: Option<String>| {
            value.filter(|v| !v.is_empty()).map(|v| {
                div()
                    .flex()
                    .gap(SPACE_2)
                    .text_sm()
                    .child(div().w(rems(5.)).flex_none().text_color(theme.muted_foreground).child(label))
                    .child(div().min_w_0().child(v))
            })
        };
        let response = match e.my_response_type.as_str() {
            "Organizer" => "You're the organizer",
            "Accepted" => "Accepted",
            "TentativelyAccepted" | "Tentative" => "Tentative",
            "Declined" => "Declined",
            _ => "Not responded",
        };
        let chat = e.meeting_chat().map(|c| (c.to_string(), SharedString::from(e.subject.clone())));
        let join = e.skype_teams_meeting_url.clone().filter(|u| teams_core::richtext::is_safe_link(u));
        // In-app join: the dev meeting, or any meeting whose join link gives a `MeetingRef`.
        let join_here = crate::call::dev_meeting(&self.backend)
            .filter(|m| e.meeting_chat() == Some(m.thread_id.as_str()))
            .or_else(|| join.as_deref().and_then(|u| teams_core::calling::meeting_from_join_url(u, &self.backend.tenant)));
        let in_app = join_here.is_some();
        let button = |id: &'static str, text: &'static str, primary: bool| {
            div()
                .id(id)
                .px(SPACE_3)
                .py(SPACE_1)
                .rounded(px(4.))
                .text_sm()
                .cursor_pointer()
                .when(primary, |d| d.bg(theme.primary).text_color(theme.primary_foreground))
                .when(!primary, |d| d.border_1().border_color(theme.border))
                .child(text)
        };
        Some(
            div()
                .w(rems(21.25))
                .flex_none()
                .h_full()
                .p(SPACE_4)
                .border_l_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap(SPACE_2)
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(e.subject.clone()))
                .child(div().text_sm().child(format!(
                    "{} {} – {}",
                    start.format("%A %e %B"),
                    start.format("%H:%M"),
                    end.format("%H:%M")
                )))
                .children(line("Organizer", e.organizer_name.clone()))
                .children(line("Location", e.location.clone()))
                .children(line("Response", Some(response.into())))
                .children(e.is_cancelled.then(|| div().text_sm().text_color(theme.danger).child("Cancelled")))
                .children(e.body_preview.clone().filter(|b| !b.trim().is_empty()).map(|b| {
                    div().pt(SPACE_2).text_sm().text_color(theme.muted_foreground).child(b.chars().take(400).collect::<String>())
                }))
                .child(
                    div()
                        .pt(SPACE_2)
                        .flex()
                        .gap(SPACE_2)
                        .children(join_here.map(|meeting| {
                            let title = SharedString::from(e.subject.clone());
                            let hover = cx.listener(|view, h: &bool, _, _| view.join_hovered = *h);
                            let arm = cx.listener(|view, _: &gpui::MouseDownEvent, _, _| view.join_armed = view.join_hovered);
                            button("cal-join-here", "Join", true).on_hover(hover).on_mouse_down(gpui::MouseButton::Left, arm).on_click(cx.listener(
                                move |view, event, _, cx| match crate::call::join_activation(event, view.join_armed) {
                                    Some(how) => cx.emit(JoinMeeting {
                                        meeting: meeting.clone(),
                                        title: title.clone(),
                                        source: format!("calendar Join, {how}"),
                                    }),
                                    None => log::warn!("call: calendar Join ignored: a click without the pointer over the button"),
                                },
                            ))
                        }))
                        .children(join.map(|url| {
                            button("cal-join", "Join in browser", !in_app).on_click(move |_, _, cx| {
                                if teams_core::richtext::is_safe_link(&url) {
                                    cx.open_url(&url);
                                }
                            })
                        }))
                        .children(chat.map(|(id, title)| {
                            button("cal-chat", "Open chat", false).on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(OpenConversation { id: id.clone(), title: title.clone() })
                            }))
                        })),
                )
                .into_any_element(),
        )
    }
}

fn monday(d: NaiveDate) -> NaiveDate {
    d - Days::days(d.weekday().num_days_from_monday() as i64)
}

/// First instant of `day` in local time. Where midnight doesn't exist (DST starting at 00:00,
/// e.g. America/Santiago), the day starts at the first hour that does.
fn day_start(day: NaiveDate) -> Option<DateTime<Local>> {
    first_valid_hour(day, |t| Local.from_local_datetime(&t))
}

fn first_valid_hour<T>(day: NaiveDate, local: impl Fn(NaiveDateTime) -> LocalResult<T>) -> Option<T> {
    (0..3).find_map(|h| local(day.and_hms_opt(h, 0, 0)?).earliest())
}

fn parse(s: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Local))
}

/// Events on `day` as (event index, lane, lanes in its overlap group), so
/// overlapping meetings sit side by side.
fn layout_day(events: &[Event], day: NaiveDate) -> Vec<(usize, usize, usize)> {
    let mut items: Vec<(usize, DateTime<Local>, DateTime<Local>)> = events
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.is_all_day_event)
        .filter_map(|(i, e)| Some((i, parse(&e.start_time)?, parse(&e.end_time)?)))
        .filter(|(_, s, e)| *e > *s)
        .collect();
    // Overlap with the day, so a meeting ending at midnight doesn't show on the next day.
    let (Some(day_start), Some(day_end)) = (day_start(day), day_start(day + Days::days(1))) else { return Vec::new() };
    items.retain(|(_, s, e)| *e > day_start && *s < day_end);
    items.sort_by_key(|(_, s, _)| *s);
    let mut out = Vec::new();
    let mut group: Vec<(usize, usize, DateTime<Local>)> = Vec::new(); // (event, lane, end)
    let mut group_end: Option<DateTime<Local>> = None;
    let flush = |group: &mut Vec<(usize, usize, DateTime<Local>)>, out: &mut Vec<(usize, usize, usize)>| {
        let lanes = group.iter().map(|(_, l, _)| l + 1).max().unwrap_or(1);
        out.extend(group.drain(..).map(|(i, l, _)| (i, l, lanes)));
    };
    for (i, s, e) in items {
        if group_end.is_some_and(|end| s >= end) {
            flush(&mut group, &mut out);
            group_end = None;
        }
        let lane = (0..).find(|l| !group.iter().any(|(_, gl, gend)| gl == l && *gend > s)).unwrap();
        group.push((i, lane, e));
        group_end = Some(group_end.map_or(e, |g| g.max(e)));
    }
    flush(&mut group, &mut out);
    out
}

impl Render for CalendarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toolbar = self.render_toolbar(cx).into_any_element();
        let grid = self.render_grid(cx).into_any_element();
        let details = self.render_details(cx);
        let theme = cx.theme();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .child(toolbar)
            .children(self.error.clone().map(|e| div().px(SPACE_6).py(SPACE_1).text_xs().text_color(theme.danger).child(e)))
            .child(div().flex_1().min_h_0().flex().child(grid).children(details))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(start: &str, end: &str) -> Event {
        Event { start_time: start.into(), end_time: end.into(), ..Default::default() }
    }

    #[test]
    fn overlapping_events_get_lanes() {
        let day = NaiveDate::from_ymd_opt(2026, 10, 29).unwrap();
        let tz = Local.from_local_datetime(&day.and_hms_opt(9, 0, 0).unwrap()).unwrap().format("%:z").to_string();
        let t = |h: u32, m: u32| format!("2026-10-29T{h:02}:{m:02}:00{tz}");
        let events = vec![ev(&t(9, 0), &t(10, 0)), ev(&t(9, 30), &t(10, 30)), ev(&t(11, 0), &t(12, 0))];
        let mut laid = layout_day(&events, day);
        laid.sort();
        assert_eq!(laid, vec![(0, 0, 2), (1, 1, 2), (2, 0, 1)]);
    }

    #[test]
    fn meeting_ending_at_midnight_stays_on_its_day() {
        let day = NaiveDate::from_ymd_opt(2026, 10, 29).unwrap();
        let next = day + Days::days(1);
        let at = |d: NaiveDate, h: u32| Local.from_local_datetime(&d.and_hms_opt(h, 0, 0).unwrap()).unwrap().to_rfc3339();
        let events = vec![ev(&at(day, 23), &at(next, 0)), ev(&at(day, 23), &at(next, 1))];
        assert_eq!(layout_day(&events, day).len(), 2);
        assert_eq!(layout_day(&events, next).iter().map(|(i, _, _)| *i).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn day_without_midnight_starts_at_first_valid_hour() {
        let day = NaiveDate::from_ymd_opt(2026, 9, 6).unwrap();
        // Like America/Santiago on the day DST starts: 00:00-00:59 doesn't exist.
        let gap = |t: NaiveDateTime| if t.hour() == 0 { LocalResult::None } else { LocalResult::Single(t) };
        assert_eq!(first_valid_hour(day, gap), day.and_hms_opt(1, 0, 0));
    }

    #[test]
    fn week_starts_monday() {
        let thu = NaiveDate::from_ymd_opt(2026, 10, 29).unwrap();
        assert_eq!(monday(thu), NaiveDate::from_ymd_opt(2026, 10, 26).unwrap());
    }
}
