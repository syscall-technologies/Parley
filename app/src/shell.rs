//! Main window: sign-in gate, left rail, list pane and conversation pane.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, SharedString, Window, div, prelude::*, px, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Disableable, Icon, Sizable, avatar::Avatar};
use gpui_kit_assets::IconName;
use teams_core::Session;
use teams_core::csa::Chat;
use teams_core::session::http_client;
use tokio::sync::mpsc;

use crate::backend::{Backend, SidebarData, UiEvent};
use crate::conversation::{ConversationView, format_time};
use crate::stats::StatsView;

const CHAT_ROW_HEIGHT: f32 = 64.;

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
}

pub struct Shell {
    state: State,
    tab: Tab,
    data: Option<SidebarData>,
    chats: Vec<ChatRow>,
    expanded_teams: HashSet<String>,
    conversation: Option<Entity<ConversationView>>,
    syncing: bool,
    /// A resync was requested while one was running.
    resync_pending: bool,
    online: bool,
    status: Option<SharedString>,
    stats: Entity<StatsView>,
}

impl Shell {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut shell = Self {
            state: State::SignedOut { busy: false, error: None },
            tab: Tab::Chat,
            data: None,
            chats: Vec::new(),
            expanded_teams: HashSet::new(),
            conversation: None,
            syncing: false,
            resync_pending: false,
            online: false,
            status: None,
            stats: cx.new(StatsView::new),
        };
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
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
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
        self.state = State::Ready(backend);
        // Dev aid for screenshots/tests: open the n-th chat (or a conversation id) at startup.
        if let Ok(target) = std::env::var("MSTEAMS_DEBUG_OPEN") {
            match target.parse::<usize>() {
                Ok(ix) => {
                    if let Some(row) = self.chats.get(ix) {
                        let (id, name) = (row.id.clone(), row.name.clone());
                        self.open(id, name, cx);
                    }
                }
                Err(_) => self.open(target.clone(), target.into(), cx),
            }
        }
        self.sync(cx);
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
            UiEvent::Message { conv, message } => {
                let open = self.conversation.as_ref().filter(|c| c.read(cx).conv() == conv).cloned();
                if let Some(view) = &open {
                    view.update(cx, |view, cx| view.reload(cx));
                }
                let mine = message.sender_mri().ends_with(&backend.me);
                match self.chats.iter().position(|r| r.id == conv) {
                    Some(ix) => {
                        let mut row = self.chats.remove(ix);
                        if !message.is_deleted() && !message.message_type.starts_with("ThreadActivity") {
                            row.preview = preview(&message.content).into();
                            row.time = format_time(message.arrival_ms()).into();
                        }
                        row.unread |= open.is_none() && !mine;
                        self.chats.insert(0, row);
                    }
                    // Unknown conversation: a new chat, or a channel (channels live in the Teams tab).
                    None if !conv.ends_with("@thread.tacv2") => self.sync(cx),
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
                if let Some(view) = &self.conversation {
                    view.update(cx, |view, cx| view.refresh(cx));
                }
            }
            UiEvent::Online(online) => {
                self.online = online;
                self.status = (!online).then(|| "Offline, reconnecting…".into());
            }
        }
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
        let mut chats: Vec<&Chat> = data.sidebar.chats.iter().filter(|c| !c.hidden).collect();
        chats.sort_by(|a, b| last_activity(b).cmp(last_activity(a)));
        self.chats = chats
            .into_iter()
            .map(|c| ChatRow {
                id: c.id.clone(),
                name: chat_name(c, &data, me).into(),
                preview: c.last_message.as_ref().map(|m| preview(&m.content)).unwrap_or_default().into(),
                time: chrono::DateTime::parse_from_rfc3339(last_activity(c))
                    .map(|t| format_time(t.timestamp_millis()))
                    .unwrap_or_default()
                    .into(),
                unread: !c.is_read,
            })
            .collect();
        self.data = Some(data);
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
            row.unread = false; // Local only until read receipts are sent (M5).
        }
        let members = self.members(&conv);
        self.conversation = Some(cx.new(|cx| ConversationView::new(backend, conv, title, members, cx)));
        cx.notify();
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
        let theme = cx.theme();
        let item = |tab: Tab, icon: IconName, label: &'static str, cx: &mut Context<Self>| {
            let active = self.tab == tab;
            let theme = cx.theme();
            div()
                .id(label)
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
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.tab = tab;
                    cx.notify();
                }))
        };
        div()
            .w(px(68.))
            .flex_none()
            .h_full()
            .pt_3()
            .flex()
            .flex_col()
            .gap_1()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(item(Tab::Activity, IconName::Bell, "Activity", cx))
            .child(item(Tab::Chat, IconName::MessagesSquare, "Chat", cx))
            .child(item(Tab::Teams, IconName::Users, "Teams", cx))
            .child(item(Tab::Calendar, IconName::Calendar, "Calendar", cx))
    }

    fn render_list_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.tab {
            Tab::Chat => self.render_chats(cx).into_any_element(),
            Tab::Teams => self.render_teams(cx).into_any_element(),
            Tab::Activity | Tab::Calendar => div()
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
            .child(div().flex_1().min_h_0().child(body))
    }

    fn render_chats(&self, cx: &mut Context<Self>) -> impl IntoElement {
        uniform_list(
            "chats",
            self.chats.len(),
            cx.processor(|shell, range: std::ops::Range<usize>, _window, cx| {
                let selected = shell.selected(cx);
                range.map(|ix| shell.render_chat_row(ix, selected.as_deref(), cx)).collect::<Vec<_>>()
            }),
        )
        .size_full()
    }

    fn render_chat_row(&self, ix: usize, selected: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let row = &self.chats[ix];
        let theme = cx.theme();
        let is_selected = selected == Some(row.id.as_str());
        let (id, name) = (row.id.clone(), row.name.clone());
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
            .child(Avatar::new().name(avatar_name(&row.name)))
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
        div().w_full().h(px(CHAT_ROW_HEIGHT)).px_2().child(item).into_any_element()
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
                    .child(Avatar::new().name(avatar_name(&team.display_name)).with_size(gpui_component::Size::Small))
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

/// Initials source for avatars: drops words without letters or digits ("DevOps - Sync" → "DevOps Sync").
fn avatar_name(name: &str) -> SharedString {
    name.split_whitespace()
        .filter(|w| w.chars().next().is_some_and(char::is_alphanumeric))
        .collect::<Vec<_>>()
        .join(" ")
        .into()
}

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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let main = match &self.state {
            State::SignedOut { busy, error } => self.render_signed_out(*busy, error.clone(), cx),
            State::Ready(_) => div()
                .flex()
                .size_full()
                .child(self.render_rail(cx))
                .child(self.render_list_pane(cx))
                .child(div().flex_1().min_w_0().h_full().children(self.conversation.clone()).when(
                    self.conversation.is_none(),
                    |d| {
                        d.flex()
                            .items_center()
                            .justify_center()
                            .text_color(cx.theme().muted_foreground)
                            .child("Select a chat to start reading.")
                    },
                ))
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
            .child(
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
                    .child(self.stats.clone()),
            )
    }
}
