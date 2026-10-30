//! Main window: sign-in gate, left rail, list pane and conversation pane.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, Hsla, ListAlignment, ListState, SharedString, SystemNotification,
    Window, div, list, prelude::*, px, rgb,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme, Disableable, Icon, Sizable, avatar::Avatar};
use gpui_kit_assets::IconName;
use teams_core::Session;
use teams_core::activity::{self, Activity};
use teams_core::csa::Chat;
use teams_core::presence::{self, Availability};
use teams_core::search::{MessageHit, PersonHit};
use teams_core::session::http_client;
use tokio::sync::mpsc;

use crate::backend::{Backend, SidebarData, UiEvent};
use crate::calendar::{CalendarView, OpenConversation};
use crate::conversation::{ConversationView, OpenChatWith, format_time};
use crate::platform;
use crate::settings::{Settings, ThemePref};
use crate::theme;
use crate::stats::StatsView;

const CHAT_ROW_HEIGHT: f32 = 64.;
/// Like Teams: no input for this long reports you as Away.
const IDLE_AFTER_SECS: f64 = 5. * 60.;
const IDLE_CHECK_EVERY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Activity,
    Chat,
    Teams,
    Calendar,
}

enum State {
    SignedOut { busy: bool, error: Option<SharedString> },
    Ready(Arc<Backend>),
}

struct ChatRow {
    id: String,
    name: SharedString,
    preview: SharedString,
    time: SharedString,
    unread: bool,
    muted: bool,
    /// The other person in a 1:1 chat (for the presence dot).
    partner: Option<String>,
    /// Pinned in Teams' Favorites (keeps its place; doesn't jump to the top).
    favorite: bool,
    /// Title for the conversation pane (channels: "Team › Channel").
    title: SharedString,
    picture: RowPicture,
}

/// What the row's avatar shows.
#[derive(Clone)]
enum RowPicture {
    Initials,
    /// Group chat: up to 3 other members (mri, name).
    Group(Vec<(String, String)>),
    /// Channel or team: the team's group id.
    Team(String),
}

/// Chat list entries: section headers and rows (index into `Shell::chats`).
enum ListItem {
    Header(&'static str),
    Row(usize),
}

pub struct Shell {
    state: State,
    tab: Tab,
    data: Option<SidebarData>,
    /// Favorites first (user order), then other chats by recency.
    chats: Vec<ChatRow>,
    list_items: Vec<ListItem>,
    chat_list: ListState,
    expanded_teams: HashSet<String>,
    conversation: Option<Entity<ConversationView>>,
    syncing: bool,
    /// A resync was requested while one was running.
    resync_pending: bool,
    online: bool,
    status: Option<SharedString>,
    /// Only exists while the resource bar is shown (it samples every 2 s).
    stats: Option<Entity<StatsView>>,
    /// Other people's presence by MRI: (availability, activity).
    presence: HashMap<String, (Availability, String)>,
    my_presence: Option<(Availability, String)>,
    status_menu_open: bool,
    idle: bool,
    settings: Settings,
    show_settings: bool,
    /// Activity feed, newest first.
    activities: Vec<Activity>,
    calendar: Option<Entity<CalendarView>>,
    search_input: Option<Entity<InputState>>,
    /// Search results (`None` = show the normal list).
    search: Option<SearchResults>,
}

struct SearchResults {
    query: String,
    loading: bool,
    people: Vec<PersonHit>,
    messages: Vec<MessageHit>,
    error: Option<SharedString>,
}

const ACTIVITY_ROW_HEIGHT: f32 = 72.;

impl Shell {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut shell = Self {
            state: State::SignedOut { busy: false, error: None },
            tab: Tab::Chat,
            data: None,
            chats: Vec::new(),
            list_items: Vec::new(),
            chat_list: ListState::new(0, ListAlignment::Top, px(600.)),
            expanded_teams: HashSet::new(),
            conversation: None,
            syncing: false,
            resync_pending: false,
            online: false,
            status: None,
            stats: Some(cx.new(StatsView::new)),
            presence: HashMap::new(),
            my_presence: None,
            status_menu_open: false,
            idle: false,
            settings: Settings::default(),
            show_settings: false,
            activities: Vec::new(),
            calendar: None,
            search_input: None,
            search: None,
        };
        // Clicking a notification opens its chat (the tag is the conversation id).
        let weak = cx.entity().downgrade();
        cx.on_system_notification_response(move |response, cx| {
            cx.activate(true);
            if let Some(shell) = weak.upgrade() {
                shell.update(cx, |shell, cx| {
                    shell.tab = Tab::Chat;
                    let title = shell.chats.iter().find(|r| r.id == *response.tag).map(|r| r.name.clone()).unwrap_or_default();
                    shell.open(response.tag.to_string(), title, cx);
                });
            }
        });
        match Session::restore(http_client()) {
            Ok(session) => shell.start(session, cx),
            Err(teams_core::Error::NotLoggedIn) => {}
            Err(e) => shell.state = State::SignedOut { busy: false, error: Some(e.to_string().into()) },
        }
        shell
    }

    fn start(&mut self, session: Session, cx: &mut Context<Self>) {
        let (image_tx, mut image_rx) = mpsc::unbounded_channel();
        let backend = match Backend::new(session, image_tx) {
            Ok(b) => b,
            Err(e) => {
                self.state = State::SignedOut { busy: false, error: Some(e.into()) };
                return;
            }
        };
        // Re-render the open conversation whenever a downloaded image arrives.
        cx.spawn(async move |this, cx| {
            while image_rx.recv().await.is_some() {
                while image_rx.try_recv().is_ok() {}
                let alive = this.update(cx, |shell, cx| {
                    if let Some(c) = &shell.conversation {
                        c.update(cx, |view, cx| view.content_resized(cx));
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        self.settings = backend.settings();
        theme::apply(self.settings.theme, None, cx);
        if !self.settings.show_resource_bar {
            self.stats = None;
        }
        self.state = State::Ready(backend.clone());
        if let Some(data) = backend.cached_sidebar() {
            self.set_data(data, &backend.me);
        }
        let mut events = backend.start_realtime();
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                if this.update(cx, |shell, cx| shell.on_event(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        // Auto-away: report idle/active to the presence service when it changes.
        let idle_backend = backend.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(IDLE_CHECK_EVERY).await;
                let idle = platform::idle_seconds() >= IDLE_AFTER_SECS;
                let alive = this.update(cx, |shell, _| {
                    if shell.idle != idle {
                        shell.idle = idle;
                        idle_backend.report_idle(idle);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        // Dev aid: post one notification at startup to check bundle/permission plumbing.
        if std::env::var_os("MSTEAMS_DEBUG_NOTIFY").is_some() {
            cx.show_system_notification(SystemNotification {
                tag: "48:notes".into(),
                title: "msteams".into(),
                body: "Notifications are working.".into(),
                actions: Vec::new(),
            });
        }
        self.state = State::Ready(backend);
        // Dev aid for screenshots/tests: open the n-th chat, a conversation id, or `tab:<name>`.
        if let Ok(target) = std::env::var("MSTEAMS_DEBUG_OPEN") {
            let tab = match target.as_str() {
                "tab:activity" => Some(Tab::Activity),
                "tab:teams" => Some(Tab::Teams),
                "tab:calendar" => Some(Tab::Calendar),
                "tab:settings" => {
                    self.show_settings = true;
                    None
                }
                _ => None,
            };
            if let Some(tab) = tab {
                self.tab = tab;
            }
            if let Some(q) = target.strip_prefix("search:") {
                self.run_search(q.to_string(), cx);
            } else if target.starts_with("tab:") {
            } else { match target.parse::<usize>() {
                Ok(ix) => {
                    if let Some(row) = self.chats.get(ix) {
                        let (id, name) = (row.id.clone(), row.name.clone());
                        self.open(id, name, cx);
                    }
                }
                Err(_) => {
                    let title = self.chats.iter().find(|r| r.id == target).map(|r| r.title.clone()).unwrap_or(target.clone().into());
                    self.open(target, title, cx)
                }
            } }
        }
        self.sync(cx);
        self.load_activity(cx);
    }

    /// Activity feed: cache first, then the server.
    fn load_activity(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        self.set_activities(&backend.cached_window(activity::FEED, 100));
        let task = backend.sync_messages(activity::FEED.to_string(), 100);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(messages)) = task.await {
                let _ = this.update(cx, |shell, cx| {
                    shell.set_activities(&messages);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn set_activities(&mut self, messages: &[teams_core::chat::Message]) {
        let mut list: Vec<Activity> = messages.iter().filter_map(Activity::from_message).collect();
        list.sort_by(|a, b| b.at_ms.cmp(&a.at_ms));
        self.activities = list;
    }

    fn open_activity(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(a) = self.activities.get_mut(ix) else { return };
        a.is_read = true;
        let Some(thread) = a.thread_id.clone() else { return };
        let title = self
            .chats
            .iter()
            .find(|r| r.id == thread)
            .map(|r| r.title.clone())
            .or_else(|| {
                let data = self.data.as_ref()?;
                data.sidebar.channel(&thread).map(|(t, c)| SharedString::from(format!("{} › {}", t.display_name, c.display_name)))
            })
            .unwrap_or_else(|| a.location.clone().unwrap_or_else(|| a.actor.clone()).into());
        self.open(thread, title, cx);
    }

    fn render_activity(&self, cx: &mut Context<Self>) -> impl IntoElement {
        gpui::uniform_list(
            "activity",
            self.activities.len(),
            cx.processor(|shell, range: std::ops::Range<usize>, _window, cx| {
                range
                    .filter_map(|ix| {
                        let a = shell.activities.get(ix)?;
                        let theme = cx.theme();
                        let headline = format!("{} {}", a.actor, a.summary);
                        Some(
                            div()
                                .w_full()
                                .h(px(ACTIVITY_ROW_HEIGHT))
                                .px_2()
                                .child(
                                    div()
                                        .id(("activity", ix))
                                        .size_full()
                                        .px_2()
                                        .rounded(px(6.))
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .cursor_pointer()
                                        .hover(|d| d.bg(theme.list_hover))
                                        .child(shell.avatar_for(a.actor_mri.as_deref(), &a.actor))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_sm()
                                                                .when(!a.is_read, |d| d.font_weight(FontWeight::BOLD))
                                                                .child(headline),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_none()
                                                                .text_xs()
                                                                .text_color(theme.muted_foreground)
                                                                .child(format_time(a.at_ms)),
                                                        ),
                                                )
                                                .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(a.preview.clone()))
                                                .children(a.location.clone().map(|l| {
                                                    div().truncate().text_xs().text_color(theme.muted_foreground).child(l)
                                                })),
                                        )
                                        .on_click(cx.listener(move |shell, _, _, cx| shell.open_activity(ix, cx))),
                                )
                                .into_any_element(),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
    }

    fn ensure_search_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(i) = &self.search_input {
            return i.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search messages and people"));
        cx.subscribe_in(&input, window, |shell, input, event: &InputEvent, _window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                let q = input.read(cx).value().trim().to_string();
                shell.run_search(q, cx);
            }
        })
        .detach();
        self.search_input = Some(input.clone());
        input
    }

    fn run_search(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        if query.is_empty() {
            self.search = None;
            cx.notify();
            return;
        }
        self.tab = Tab::Chat;
        self.search = Some(SearchResults { query: query.clone(), loading: true, people: Vec::new(), messages: Vec::new(), error: None });
        let task = backend.search(query.clone());
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |shell, cx| {
                if let Some(s) = shell.search.as_mut().filter(|s| s.query == query) {
                    s.loading = false;
                    match result {
                        Ok((people, messages)) => {
                            s.people = people;
                            s.messages = messages;
                        }
                        Err(e) => s.error = Some(e.into()),
                    }
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        if let Some(i) = &self.search_input {
            i.update(cx, |i, cx| i.set_value("", window, cx));
        }
        cx.notify();
    }

    fn render_search_results(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let Some(s) = &self.search else { return div().id("search-results") };
        let header = |t: &'static str| div().px_4().pt_3().pb_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child(t);
        let mut col = div().id("search-results").size_full().overflow_y_scroll().pb_4().flex().flex_col();
        if s.loading {
            col = col.child(div().px_4().py_2().text_sm().text_color(theme.muted_foreground).child("Searching…"));
        }
        if let Some(e) = &s.error {
            col = col.child(div().px_4().py_2().text_xs().text_color(theme.danger).child(e.clone()));
        }
        if !s.people.is_empty() {
            col = col.child(header("People"));
            for (i, p) in s.people.iter().enumerate() {
                let mri = p.mri.clone();
                col = col.child(
                    div()
                        .id(("search-person", i))
                        .mx_2()
                        .px_2()
                        .py_1()
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .gap_3()
                        .cursor_pointer()
                        .hover(|d| d.bg(theme.list_hover))
                        .child(self.avatar_for(Some(&p.mri), &p.name))
                        .child(div().flex().flex_col().min_w_0().child(div().text_sm().truncate().child(p.name.clone())).child(
                            div().text_xs().truncate().text_color(theme.muted_foreground).child(p.email.clone()),
                        ))
                        .on_click(cx.listener(move |shell, _, _, cx| shell.open_chat_with(&mri, cx))),
                );
            }
        }
        if !s.loading && s.messages.is_empty() && s.people.is_empty() && s.error.is_none() {
            col = col.child(div().px_4().py_2().text_sm().text_color(theme.muted_foreground).child("No results."));
        }
        if !s.messages.is_empty() {
            col = col.child(header("Messages"));
            for (i, m) in s.messages.iter().enumerate() {
                let (conv, fallback) = (m.conversation_id.clone(), m.location.clone());
                let location = self.chats.iter().find(|r| r.id == m.conversation_id).map(|r| r.title.to_string()).unwrap_or(m.location.clone());
                let when = chrono::DateTime::parse_from_rfc3339(&m.sent).map(|t| format_time(t.timestamp_millis())).unwrap_or_default();
                col = col.child(
                    div()
                        .id(("search-msg", i))
                        .overflow_hidden()
                        .mx_2()
                        .px_2()
                        .py_2()
                        .rounded(px(6.))
                        .flex()
                        .flex_col()
                        .cursor_pointer()
                        .hover(|d| d.bg(theme.list_hover))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .text_xs()
                                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(m.sender.clone()))
                                .child(div().flex_none().text_color(theme.muted_foreground).child(when)),
                        )
                        .child(div().text_sm().line_clamp(2).child(m.preview.clone()))
                        .child(div().text_xs().truncate().text_color(theme.muted_foreground).child(location))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            let title = shell.chats.iter().find(|r| r.id == conv).map(|r| r.title.clone()).unwrap_or(fallback.clone().into());
                            shell.open(conv.clone(), title, cx);
                        })),
                );
            }
        }
        col
    }

    fn manage_chat(&mut self, conv: String, pin: Option<bool>, mute: Option<bool>, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        let folders = self.data.as_ref().and_then(|d| d.sidebar.conversation_folders.clone());
        let task = backend.manage_chat(conv, pin, mute, folders);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |shell, cx| {
                match result {
                    Ok(data) => {
                        if let Some(b) = shell.backend() {
                            shell.set_data(data, &b.me);
                        }
                    }
                    Err(e) => shell.status = Some(format!("Could not update chat: {e}").into()),
                }
                cx.notify();
            })
        })
        .detach();
    }

    fn set_unread(&mut self, conv: String, unread: bool, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        if let Some(row) = self.chats.iter_mut().find(|r| r.id == conv) {
            row.unread = unread;
        }
        self.update_badge();
        let task = backend.set_unread(conv, unread);
        cx.spawn(async move |this, cx| {
            if let Ok(Err(e)) = task.await {
                let _ = this.update(cx, |shell, cx| {
                    shell.status = Some(format!("Could not mark chat: {e}").into());
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn calendar_view(&mut self, cx: &mut Context<Self>) -> Option<Entity<CalendarView>> {
        if self.calendar.is_none() {
            let backend = self.backend()?;
            let view = cx.new(|cx| CalendarView::new(backend, cx));
            cx.subscribe(&view, |shell, _, e: &OpenConversation, cx| {
                shell.tab = Tab::Chat;
                shell.open(e.id.clone(), e.title.clone(), cx);
            })
            .detach();
            self.calendar = Some(view);
        }
        self.calendar.clone()
    }

    fn row_avatar(&self, row: &ChatRow) -> Avatar {
        let Some(backend) = self.backend() else { return Avatar::new().name(avatar_name(&row.name)) };
        let image = match &row.picture {
            _ if row.partner.is_some() => return self.avatar_for(row.partner.as_deref(), &row.name),
            RowPicture::Group(members) => backend.group_avatar(&row.id, members.clone()),
            RowPicture::Team(group) => backend.team_avatar(group, &row.name),
            RowPicture::Initials => None,
        };
        let avatar = Avatar::new().name(avatar_name(&row.name));
        match image {
            Some(img) => avatar.src(gpui::ImageSource::Image(img)),
            None => avatar,
        }
    }

    fn avatar_for(&self, mri: Option<&str>, name: &str) -> Avatar {
        match &self.state {
            State::Ready(backend) => crate::avatar::person(backend, mri, name),
            State::SignedOut { .. } => Avatar::new().name(avatar_name(name)),
        }
    }

    fn backend(&self) -> Option<Arc<Backend>> {
        match &self.state {
            State::Ready(b) => Some(b.clone()),
            State::SignedOut { .. } => None,
        }
    }

    fn on_event(&mut self, event: UiEvent, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        match event {
            UiEvent::Message { conv, .. } if conv == activity::FEED => {
                self.set_activities(&backend.cached_window(activity::FEED, 100));
            }
            UiEvent::Message { conv, message } => {
                let open = self.conversation.as_ref().filter(|c| c.read(cx).conv() == conv).cloned();
                if let Some(view) = &open {
                    view.update(cx, |view, cx| view.reload(cx));
                }
                let mine = message.sender_mri().ends_with(&backend.me);
                let is_new = message.properties.get("edittime").is_none();
                match self.chats.iter().position(|r| r.id == conv) {
                    Some(ix) => {
                        let mut row = self.chats.remove(ix);
                        let real = !message.is_deleted() && !message.message_type.starts_with("ThreadActivity");
                        if real {
                            row.preview = preview(&message.content).into();
                            row.time = format_time(message.arrival_ms()).into();
                        }
                        row.unread |= open.is_none() && !mine;
                        let looking = open.is_some() && cx.active_window().is_some();
                        let dnd = self.my_presence.as_ref().is_some_and(|(a, _)| *a == Availability::DoNotDisturb);
                        if real && is_new && !mine && !row.muted && !looking && !dnd {
                            let sender = message.display_name.clone().unwrap_or_default();
                            let title = if row.partner.is_some() || sender.is_empty() { row.name.to_string() } else { format!("{sender} in {}", row.name) };
                            cx.show_system_notification(SystemNotification {
                                tag: conv.clone().into(),
                                title: title.into(),
                                body: row.preview.clone(),
                                actions: Vec::new(),
                            });
                        }
                        // Favorites keep their place; other chats move to the top of "Chats".
                        let at = if row.favorite { ix } else { self.chats.iter().take_while(|r| r.favorite).count() };
                        self.chats.insert(at, row);
                        self.rebuild_list();
                    }
                    // Unknown conversation: a new chat. Channels live in the Teams tab and
                    // `48:*` pseudo-conversations (notes, saved…) aren't chats.
                    None if !conv.ends_with("@thread.tacv2") && !conv.starts_with("48:") => self.sync(cx),
                    None => {}
                }
            }
            UiEvent::Typing { conv, who } => {
                if let Some(view) = self.conversation.as_ref().filter(|c| c.read(cx).conv() == conv) {
                    view.update(cx, |view, cx| view.set_typing(who, cx));
                }
            }
            UiEvent::Resync => {
                self.sync(cx);
                self.load_activity(cx);
                if let Some(view) = &self.conversation {
                    view.update(cx, |view, cx| view.refresh(cx));
                }
            }
            UiEvent::Online(online) => {
                self.online = online;
                self.status = (!online).then(|| "Offline, reconnecting…".into());
            }
            UiEvent::Presence(list) => {
                for (mri, a, activity) in list {
                    self.presence.insert(mri, (a, activity));
                }
                self.update_conversation_subtitle(cx);
            }
            UiEvent::MyPresence(a, activity) => self.my_presence = Some((a, activity)),
        }
        self.update_badge();
        cx.notify();
    }

    fn set_show_hidden(&mut self, show: bool, cx: &mut Context<Self>) {
        self.settings.show_hidden_chats = show;
        if let Some(backend) = self.backend() {
            backend.save_settings(&self.settings);
            if let Some(data) = self.data.take() {
                self.set_data(data, &backend.me);
            }
        }
        cx.notify();
    }

    fn set_show_resource_bar(&mut self, show: bool, cx: &mut Context<Self>) {
        self.settings.show_resource_bar = show;
        if let Some(backend) = self.backend() {
            backend.save_settings(&self.settings);
        }
        self.stats = show.then(|| cx.new(StatsView::new));
        cx.notify();
    }

    fn set_theme(&mut self, pref: ThemePref, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme = pref;
        if let Some(backend) = self.backend() {
            backend.save_settings(&self.settings);
        }
        theme::apply(pref, Some(window), cx);
        cx.notify();
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let section = |title: &'static str| div().pt_4().pb_2().text_sm().font_weight(FontWeight::SEMIBOLD).child(title);
        let setting = |label: &'static str, help: &'static str, control: AnyElement, theme: &gpui_component::Theme| {
            div()
                .py_2()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex().flex_col().child(div().text_sm().child(label)).child(
                    div().text_xs().text_color(theme.muted_foreground).child(help),
                ))
                .child(control)
        };
        div()
            .size_full()
            .p_8()
            .flex()
            .flex_col()
            .max_w(px(720.))
            .child(div().text_xl().font_weight(FontWeight::BOLD).child("Settings"))
            .child(section("Chat list"))
            .child(setting(
                "Show hidden chats",
                "List group chats you hid in Teams. 1:1 chats are always listed.",
                Switch::new("show-hidden")
                    .checked(self.settings.show_hidden_chats)
                    .on_change(cx.listener(|shell, checked: &bool, _, cx| shell.set_show_hidden(*checked, cx)))
                    .into_any_element(),
                theme,
            ))
            .child(section("Appearance"))
            .child(setting(
                "Show resource usage bar",
                "CPU and memory used by this app, at the bottom of the window.",
                Switch::new("show-resources")
                    .checked(self.settings.show_resource_bar)
                    .on_change(cx.listener(|shell, checked: &bool, _, cx| shell.set_show_resource_bar(*checked, cx)))
                    .into_any_element(),
                theme,
            ))
            .child(setting(
                "Theme",
                "System follows macOS light/dark mode.",
                div()
                    .flex()
                    .gap_1()
                    .children([ThemePref::System, ThemePref::Light, ThemePref::Dark].into_iter().map(|pref| {
                        let active = self.settings.theme == pref;
                        div()
                            .id(SharedString::from(format!("theme-{pref:?}")))
                            .px_3()
                            .py_1()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if active { theme.primary } else { theme.border })
                            .text_sm()
                            .cursor_pointer()
                            .when(active, |d| d.text_color(theme.primary))
                            .child(format!("{pref:?}"))
                            .on_click(cx.listener(move |shell, _, window, cx| shell.set_theme(pref, window, cx)))
                    }))
                    .into_any_element(),
                theme,
            ))
    }

    fn update_badge(&self) {
        platform::set_badge(self.chats.iter().filter(|r| r.unread && !r.muted).count());
    }

    /// 1:1 chats show the other person's status under the title.
    fn update_conversation_subtitle(&self, cx: &mut Context<Self>) {
        let Some(view) = &self.conversation else { return };
        let conv = view.read(cx).conv().to_string();
        let subtitle = self
            .chats
            .iter()
            .find(|r| r.id == conv)
            .and_then(|r| r.partner.as_ref())
            .and_then(|p| self.presence.get(p))
            .map(|(a, activity)| status_text(*a, activity));
        view.update(cx, |view, cx| view.set_subtitle(subtitle.map(Into::into), cx));
    }

    fn set_status(&mut self, status: Option<Availability>, cx: &mut Context<Self>) {
        self.status_menu_open = false;
        let Some(backend) = self.backend() else { return };
        let task = backend.set_status(status);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |shell, cx| {
                match result {
                    Ok(p) => shell.my_presence = Some(p),
                    Err(e) => shell.status = Some(format!("Could not set status: {e}").into()),
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        if self.syncing {
            self.resync_pending = true;
            return;
        }
        self.syncing = true;
        let task = backend.sync_sidebar();
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |shell, cx| {
                shell.syncing = false;
                match result {
                    Ok(data) => {
                        shell.set_data(data, &backend.me);
                        if shell.online {
                            shell.status = None;
                        }
                        // Partners of chats created since we connected aren't subscribed yet.
                        let new: Vec<String> =
                            shell.chats.iter().filter_map(|r| r.partner.clone()).filter(|p| !shell.presence.contains_key(p)).collect();
                        if shell.online && !new.is_empty() {
                            backend.watch_presence(new);
                        }
                    }
                    Err(e) => shell.status = Some(format!("Sync failed: {e}").into()),
                }
                if std::mem::take(&mut shell.resync_pending) {
                    shell.sync(cx);
                }
                cx.notify();
            })
        })
        .detach();
    }

    fn set_data(&mut self, data: SidebarData, me: &str) {
        let my_name = self.backend().map(|b| b.my_name.clone()).unwrap_or_default();
        let by_id: HashMap<&str, &Chat> = data.sidebar.chats.iter().map(|c| (c.id.as_str(), c)).collect();
        let mut rows = Vec::new();
        let mut pinned = HashSet::new();
        for item in data.sidebar.favorites() {
            let row = if let Some(chat) = by_id.get(item.conversation_id.as_str()) {
                Some(chat_row(chat, &data, me, true))
            } else if item.thread_type == "streamofnotes" {
                let name: SharedString = format!("{my_name} (You)").into();
                Some(ChatRow {
                    id: item.conversation_id.clone(),
                    title: name.clone(),
                    name,
                    preview: "Notes to self".into(),
                    time: SharedString::default(),
                    unread: false,
                    muted: true,
                    partner: None,
                    favorite: true,
                    picture: RowPicture::Initials,
                })
            } else {
                data.sidebar.channel(&item.conversation_id).map(|(team, channel)| ChatRow {
                    id: item.conversation_id.clone(),
                    name: channel.display_name.clone().into(),
                    title: format!("{} › {}", team.display_name, channel.display_name).into(),
                    preview: team.display_name.clone().into(),
                    time: SharedString::default(),
                    unread: false,
                    muted: channel.is_muted,
                    partner: None,
                    favorite: true,
                    picture: team.group_id().map(|g| RowPicture::Team(g.to_string())).unwrap_or(RowPicture::Initials),
                })
            };
            if let Some(row) = row {
                pinned.insert(row.id.clone());
                rows.push(row);
            }
        }
        // "Chats": everything else by recency. CSA sets `hidden` on every 1:1 chat, so it
        // only hides group chats here (unless the "show hidden chats" setting is on).
        let show_hidden = self.settings.show_hidden_chats;
        let mut recent: Vec<&Chat> = data
            .sidebar
            .chats
            .iter()
            .filter(|c| !pinned.contains(&c.id) && c.last_message.as_ref().is_some_and(|m| !m.id.is_empty()))
            .filter(|c| show_hidden || !c.hidden || c.is_one_on_one)
            .collect();
        recent.sort_by(|a, b| last_activity(b).cmp(last_activity(a)));
        rows.extend(recent.into_iter().map(|c| chat_row(c, &data, me, false)));
        self.chats = rows;
        self.data = Some(data);
        self.rebuild_list();
        self.update_badge();
    }

    fn rebuild_list(&mut self) {
        let favorites = self.chats.iter().take_while(|r| r.favorite).count();
        let mut items = Vec::with_capacity(self.chats.len() + 2);
        if favorites > 0 {
            items.push(ListItem::Header("Favorites"));
            items.extend((0..favorites).map(ListItem::Row));
        }
        items.push(ListItem::Header("Chats"));
        items.extend((favorites..self.chats.len()).map(ListItem::Row));
        let scroll = self.chat_list.logical_scroll_top();
        self.chat_list.reset(items.len());
        self.chat_list.scroll_to(scroll);
        self.list_items = items;
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        self.state = State::SignedOut { busy: true, error: None };
        // The webview needs its own main thread/event loop, so sign-in runs as `msteams --login`.
        let login = cx.background_executor().spawn(async {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let status = std::process::Command::new(exe).arg("--login").status().map_err(|e| e.to_string())?;
            if status.success() { Ok(()) } else { Err("Sign-in was not completed".to_string()) }
        });
        cx.spawn(async move |this, cx| {
            let result = login.await;
            this.update(cx, |shell, cx| {
                match result.and_then(|()| Session::restore(http_client()).map_err(|e| e.to_string())) {
                    Ok(session) => shell.start(session, cx),
                    Err(e) => shell.state = State::SignedOut { busy: false, error: Some(e.into()) },
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn open(&mut self, conv: String, title: SharedString, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        if self.conversation.as_ref().is_some_and(|c| c.read(cx).conv() == conv) {
            return;
        }
        if let Some(row) = self.chats.iter_mut().find(|r| r.id == conv) {
            row.unread = false; // The conversation view sends the read receipt.
        }
        cx.dismiss_system_notification(&conv);
        self.show_settings = false;
        let members = self.members(&conv);
        let view = cx.new(|cx| ConversationView::new(backend, conv, title, members, cx));
        cx.subscribe(&view, |shell, _, event: &OpenChatWith, cx| shell.open_chat_with(&event.0, cx)).detach();
        self.conversation = Some(view);
        self.update_conversation_subtitle(cx);
        self.update_badge();
        cx.notify();
    }

    /// Opens the existing 1:1 chat with `mri` (starting new chats comes with M7 chat management).
    fn open_chat_with(&mut self, mri: &str, cx: &mut Context<Self>) {
        let found = self.chats.iter().find(|r| r.partner.as_deref() == Some(mri)).map(|r| (r.id.clone(), r.title.clone()));
        match found {
            Some((id, title)) => {
                self.tab = Tab::Chat;
                self.open(id, title, cx);
            }
            None => {
                self.status = Some("No existing chat with this person yet; starting new chats is coming.".into());
                cx.notify();
            }
        }
    }

    /// Members of a chat with known names (for @mentions); channels use recent senders instead.
    fn members(&self, conv: &str) -> Vec<(String, String)> {
        let Some(data) = &self.data else { return Vec::new() };
        let Some(chat) = data.sidebar.chats.iter().find(|c| c.id == conv) else { return Vec::new() };
        chat.members
            .iter()
            .filter_map(|m| Some((m.mri.clone(), data.names.get(&m.mri)?.clone())))
            .collect()
    }

    fn selected(&self, cx: &App) -> Option<String> {
        self.conversation.as_ref().map(|c| c.read(cx).conv().to_string())
    }

    fn render_signed_out(&self, busy: bool, error: Option<SharedString>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .child(div().text_2xl().font_weight(FontWeight::SEMIBOLD).child("Welcome to msteams"))
            .child(div().text_color(theme.muted_foreground).child("Sign in with your work account."))
            .child(
                Button::new("sign-in")
                    .primary()
                    .label(if busy { "Waiting for sign-in…" } else { "Sign in" })
                    .disabled(busy)
                    .on_click(cx.listener(|shell, _, _, cx| shell.sign_in(cx))),
            )
            .children(error.map(|e| div().text_sm().text_color(theme.danger).child(e)))
            .into_any_element()
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (primary, muted) = (cx.theme().primary, cx.theme().muted_foreground);
        let gear_color = if self.show_settings { primary } else { muted };
        let theme = cx.theme();
        let activity_unread = self.activities.iter().filter(|a| !a.is_read).count();
        let item = |tab: Tab, icon: IconName, label: &'static str, cx: &mut Context<Self>| {
            let active = self.tab == tab;
            let theme = cx.theme();
            let count = if tab == Tab::Activity { activity_unread } else { 0 };
            div()
                .id(label)
                .relative()
                .w_full()
                .py_2()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .text_xs()
                .cursor_pointer()
                .text_color(if active { theme.primary } else { theme.muted_foreground })
                .when(active, |d| d.border_l_2().border_color(theme.primary))
                .hover(|d| d.text_color(theme.primary))
                .child(Icon::new(icon).size_5())
                .child(label)
                .when(count > 0, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(2.))
                            .right(px(10.))
                            .px(px(5.))
                            .rounded_full()
                            .bg(rgb(0xc4314b))
                            .text_color(gpui::white())
                            .text_size(px(10.))
                            .child(count.to_string()),
                    )
                })
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.tab = tab;
                    cx.notify();
                }))
        };
        let me_name = self.backend().map(|b| b.my_name.clone()).unwrap_or_default();
        let (my_a, my_activity) = self.my_presence.clone().unwrap_or_default();
        let me_button = div()
            .id("me")
            .relative()
            .mb_2()
            .cursor_pointer()
            .child(self.avatar_for(self.backend().map(|b| format!("8:orgid:{}", b.me)).as_deref(), &me_name))
            .child(presence_dot(my_a, &my_activity).absolute().bottom_0().right_0())
            .on_click(cx.listener(|shell, _, _, cx| {
                shell.status_menu_open = !shell.status_menu_open;
                cx.notify();
            }));
        div()
            .w(px(68.))
            .flex_none()
            .h_full()
            .pt_3()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(me_button)
            .child(item(Tab::Activity, IconName::Bell, "Activity", cx))
            .child(item(Tab::Chat, IconName::MessagesSquare, "Chat", cx))
            .child(item(Tab::Teams, IconName::Users, "Teams", cx))
            .child(item(Tab::Calendar, IconName::Calendar, "Calendar", cx))
            .child(div().flex_1())
            .child(
                div()
                    .id("settings")
                    .mb_3()
                    .p_2()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_color(gear_color)
                    .hover(move |d| d.text_color(primary))
                    .child(Icon::new(IconName::Settings).size_5())
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.show_settings = !shell.show_settings;
                        cx.notify();
                    })),
            )
    }

    fn render_list_pane(&self, search: Option<Entity<InputState>>, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.tab {
            Tab::Chat if self.search.is_some() => self.render_search_results(cx).into_any_element(),
            Tab::Chat => self.render_chats(cx).into_any_element(),
            Tab::Teams => self.render_teams(cx).into_any_element(),
            Tab::Activity => self.render_activity(cx).into_any_element(),
            Tab::Calendar => div()
                .p_4()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Coming soon (M7).")
                .into_any_element(),
        };
        let theme = cx.theme();
        let title = match self.tab {
            Tab::Activity => "Activity",
            Tab::Chat => "Chat",
            Tab::Teams => "Teams",
            Tab::Calendar => "Calendar",
        };
        let header = div()
            .h(px(56.))
            .flex_none()
            .px_4()
            .flex()
            .items_center()
            .justify_between()
            .child(div().text_lg().font_weight(FontWeight::BOLD).child(title))
            .children(self.syncing.then(|| div().text_xs().text_color(theme.muted_foreground).child("Syncing…")));
        div()
            .w(px(320.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(header)
            .children(search.filter(|_| self.tab == Tab::Chat).map(|input| {
                div()
                    .px_3()
                    .pb_2()
                    .on_key_down(cx.listener(|shell, ev: &gpui::KeyDownEvent, window, cx| {
                        if ev.keystroke.key == "escape" {
                            shell.clear_search(window, cx);
                        }
                    }))
                    .child(Input::new(&input))
            }))
            .child(div().flex_1().min_h_0().child(body))
    }

    fn render_chats(&self, cx: &mut Context<Self>) -> impl IntoElement {
        list(
            self.chat_list.clone(),
            cx.processor(|shell, ix: usize, _window, cx| {
                let selected = shell.selected(cx);
                match shell.list_items.get(ix) {
                    Some(ListItem::Header(label)) => div()
                        .px_4()
                        .pt_3()
                        .pb_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().muted_foreground)
                        .child(*label)
                        .into_any_element(),
                    Some(ListItem::Row(row)) => shell.render_chat_row(*row, selected.as_deref(), cx),
                    None => div().into_any_element(),
                }
            }),
        )
        .size_full()
    }

    fn render_chat_row(&self, ix: usize, selected: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let row = &self.chats[ix];
        let theme = cx.theme();
        let is_selected = selected == Some(row.id.as_str());
        let (id, name) = (row.id.clone(), row.title.clone());
        let item = div()
            .id(ix)
            .size_full()
            .px_2()
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap_3()
            .cursor_pointer()
            .when(is_selected, |d| d.bg(theme.list_active))
            .hover(|d| d.bg(theme.list_hover))
            .child(
                div().relative().flex_none().child(self.row_avatar(row)).children(
                    row.partner.as_ref().and_then(|p| self.presence.get(p)).map(|(a, activity)| {
                        presence_dot(*a, activity).absolute().bottom_0().right_0()
                    }),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .when(row.unread, |d| d.font_weight(FontWeight::BOLD))
                                    .child(row.name.clone()),
                            )
                            .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(row.time.clone())),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(if row.unread { theme.foreground } else { theme.muted_foreground })
                            .child(row.preview.clone()),
                    ),
            )
            .on_click(cx.listener(move |shell, _, _, cx| shell.open(id.clone(), name.clone(), cx)));
        let (shell, conv, favorite, muted, unread) = (cx.entity().downgrade(), row.id.clone(), row.favorite, row.muted, row.unread);
        let is_chat = !conv.ends_with("@thread.tacv2") && !conv.starts_with("48:");
        let item = item.context_menu(move |menu, _, _| {
            let action = |label: &'static str, f: Box<dyn Fn(&mut Shell, &mut Context<Shell>)>| {
                let shell = shell.clone();
                PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    if let Some(s) = shell.upgrade() {
                        s.update(cx, |s, cx| f(s, cx));
                    }
                })
            };
            let c = conv.clone();
            let mut menu = menu.item(action(
                if favorite { "Unpin" } else { "Pin" },
                Box::new(move |s, cx| s.manage_chat(c.clone(), Some(!favorite), None, cx)),
            ));
            if is_chat {
                let (c1, c2) = (conv.clone(), conv.clone());
                menu = menu
                    .item(action(if muted { "Unmute" } else { "Mute" }, Box::new(move |s, cx| s.manage_chat(c1.clone(), None, Some(!muted), cx))))
                    .item(action(
                        if unread { "Mark as read" } else { "Mark as unread" },
                        Box::new(move |s, cx| s.set_unread(c2.clone(), !unread, cx)),
                    ));
            }
            menu
        });
        div().w_full().h(px(CHAT_ROW_HEIGHT)).px_2().child(item).into_any_element()
    }

    fn render_status_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let current = self.my_presence.as_ref().map(|(a, _)| *a);
        let entry = |id: SharedString, dot: Availability, label: &'static str, active: bool, theme: &gpui_component::Theme| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover))
                .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(presence_dot(dot, ""))
                .child(label)
        };
        let mut menu = div()
            .id("status-menu")
            .on_mouse_down_out(cx.listener(|shell, _, _, cx| {
                shell.status_menu_open = false;
                cx.notify();
            }))
            .absolute()
            .top(px(56.))
            .left(px(72.))
            .w(px(220.))
            .py_1()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_lg()
            .flex()
            .flex_col();
        for a in presence::SELECTABLE {
            let label = if a == Availability::Offline { "Appear offline" } else { a.label() };
            menu = menu.child(
                entry(format!("status-{a:?}").into(), a, label, current == Some(a), theme)
                    .on_click(cx.listener(move |shell, _, _, cx| shell.set_status(Some(a), cx))),
            );
        }
        menu.child(div().h(px(1.)).my_1().bg(theme.border)).child(
            div()
                .id("status-reset")
                .px_3()
                .py_1()
                .text_sm()
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover))
                .child("Reset status")
                .on_click(cx.listener(|shell, _, _, cx| shell.set_status(None, cx))),
        )
    }

    fn render_teams(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let selected = self.selected(cx);
        let mut col = div().id("teams").size_full().overflow_y_scroll().px_2().pb_4().flex().flex_col();
        let Some(data) = &self.data else { return col };
        for team in data.sidebar.teams.iter().filter(|t| !t.is_archived) {
            let expanded = self.expanded_teams.contains(&team.id);
            let team_id = team.id.clone();
            col = col.child(
                div()
                    .id(SharedString::from(format!("team-{}", team.id)))
                    .h(px(36.))
                    .px_2()
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.list_hover))
                    .child(Icon::new(if expanded { IconName::ChevronDown } else { IconName::ChevronRight }).size_4())
                    .child({
                        let a = Avatar::new().name(avatar_name(&team.display_name)).with_size(gpui_component::Size::Small);
                        match (self.backend(), team.group_id()) {
                            (Some(b), Some(g)) => match b.team_avatar(g, &team.display_name) {
                                Some(img) => a.src(gpui::ImageSource::Image(img)),
                                None => a,
                            },
                            _ => a,
                        }
                    })
                    .child(div().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(team.display_name.clone()))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if !shell.expanded_teams.remove(&team_id) {
                            shell.expanded_teams.insert(team_id.clone());
                        }
                        cx.notify();
                    })),
            );
            if !expanded {
                continue;
            }
            let mut channels: Vec<_> = team.channels.iter().filter(|c| !c.is_archived).collect();
            channels.sort_by_key(|c| (!c.is_general, c.display_name.to_lowercase()));
            for channel in channels {
                let (id, title) = (channel.id.clone(), SharedString::from(format!("{} › {}", team.display_name, channel.display_name)));
                let is_selected = selected.as_deref() == Some(channel.id.as_str());
                col = col.child(
                    div()
                        .id(SharedString::from(format!("channel-{}", channel.id)))
                        .h(px(32.))
                        .pl(px(44.))
                        .pr_2()
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .text_sm()
                        .cursor_pointer()
                        .when(is_selected, |d| d.bg(theme.list_active))
                        .hover(|d| d.bg(theme.list_hover))
                        .child(div().truncate().child(channel.display_name.clone()))
                        .on_click(cx.listener(move |shell, _, _, cx| shell.open(id.clone(), title.clone(), cx))),
                );
            }
        }
        col
    }
}

fn chat_row(c: &Chat, data: &SidebarData, me: &str, favorite: bool) -> ChatRow {
    let name: SharedString = chat_name(c, data, me).into();
    ChatRow {
        id: c.id.clone(),
        title: name.clone(),
        name,
        preview: c.last_message.as_ref().map(|m| preview(&m.content)).unwrap_or_default().into(),
        time: chrono::DateTime::parse_from_rfc3339(last_activity(c))
            .map(|t| format_time(t.timestamp_millis()))
            .unwrap_or_default()
            .into(),
        unread: !c.is_read,
        muted: c.is_muted,
        partner: c.is_one_on_one.then(|| c.members.iter().find(|m| !m.mri.ends_with(me)).map(|m| m.mri.clone())).flatten(),
        favorite,
        picture: if c.chat_type == "chat" && !c.is_one_on_one {
            RowPicture::Group(
                c.members
                    .iter()
                    .filter(|m| m.mri.starts_with("8:") && !m.mri.ends_with(me))
                    .filter_map(|m| Some((m.mri.clone(), data.names.get(&m.mri)?.clone())))
                    .take(3)
                    .collect(),
            )
        } else {
            RowPicture::Initials
        },
    }
}

/// Teams' presence colours; out-of-office shows purple whatever the availability.
fn presence_color(a: Availability, activity: &str) -> Hsla {
    let hex = if activity == "OutOfOffice" {
        0xb4009e
    } else {
        match a {
            Availability::Available | Availability::AvailableIdle => 0x6bb700,
            Availability::Busy | Availability::BusyIdle | Availability::DoNotDisturb => 0xc50f1f,
            Availability::Away | Availability::BeRightBack => 0xffaa44,
            Availability::Offline | Availability::PresenceUnknown => 0x8a8886,
        }
    };
    rgb(hex).into()
}

fn presence_dot(a: Availability, activity: &str) -> Div {
    div().size(px(10.)).rounded_full().border_1().border_color(gpui::white()).bg(presence_color(a, activity))
}

/// "Busy · In a call", "Away", "Out of office"…
fn status_text(a: Availability, activity: &str) -> String {
    let detail = match activity {
        "InACall" | "InAConferenceCall" => Some("In a call"),
        "InAMeeting" => Some("In a meeting"),
        "Presenting" => Some("Presenting"),
        "OutOfOffice" => return "Out of office".into(),
        "OffWork" => Some("Off work"),
        "Focusing" => Some("Focusing"),
        _ => None,
    };
    match detail {
        Some(d) => format!("{} · {d}", a.label()),
        None => a.label().into(),
    }
}

use crate::avatar::initials_name as avatar_name;

fn last_activity(c: &Chat) -> &str {
    c.last_message.as_ref().and_then(|m| m.original_arrival_time.as_deref()).unwrap_or("")
}

/// Title, or the other members' names for untitled chats (like Teams does).
fn chat_name(c: &Chat, data: &SidebarData, me: &str) -> String {
    if let Some(t) = c.title.as_deref().filter(|t| !t.is_empty()) {
        return t.to_string();
    }
    let names: Vec<&str> = c
        .members
        .iter()
        .filter(|m| !m.mri.ends_with(me))
        .filter_map(|m| data.names.get(&m.mri).map(String::as_str))
        .collect();
    if names.is_empty() { "Unnamed chat".into() } else { names.join(", ") }
}

/// One-line plain-text preview of a message's HTML.
fn preview(html: &str) -> String {
    let mut out = String::with_capacity(html.len().min(200));
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
        if out.len() > 200 {
            break;
        }
    }
    let out = out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let search = matches!(self.state, State::Ready(_)).then(|| self.ensure_search_input(window, cx));
        let calendar = (self.tab == Tab::Calendar && !self.show_settings && matches!(self.state, State::Ready(_)))
            .then(|| self.calendar_view(cx))
            .flatten();
        let main = match &self.state {
            State::SignedOut { busy, error } => self.render_signed_out(*busy, error.clone(), cx),
            State::Ready(_) => div()
                .relative()
                .flex()
                .size_full()
                .child(self.render_rail(cx))
                .when(calendar.is_none(), |d| d.child(self.render_list_pane(search.clone(), cx)))
                .when(self.show_settings, |d| d.child(div().flex_1().min_w_0().h_full().child(self.render_settings(cx))))
                .when_some(calendar.clone(), |d, c| d.child(div().flex_1().min_w_0().h_full().child(c)))
                .when(!self.show_settings && calendar.is_none(), |d| d.child(div().flex_1().min_w_0().h_full().children(self.conversation.clone()).when(
                    self.conversation.is_none(),
                    |d| {
                        d.flex()
                            .items_center()
                            .justify_center()
                            .text_color(cx.theme().muted_foreground)
                            .child("Select a chat to start reading.")
                    },
                )))
                .when(self.status_menu_open, |d| d.child(self.render_status_menu(cx)))
                .into_any_element(),
        };
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(div().flex_1().min_h_0().child(main))
            // Status bar: shown for the resource monitor, or while there's a status message.
            .when(self.stats.is_some() || self.status.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .justify_between()
                        .px_3()
                        .py_1()
                        .border_t_1()
                        .border_color(theme.border)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(div().children(self.status.clone()))
                        .children(self.stats.clone()),
                )
            })
    }
}
