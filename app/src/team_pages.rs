//! Teams' channel and team pages: the channel Files tab (SharePoint folder through Graph),
//! the channel/team info panel, and "Join a team" (suggestions, search, code).

use crate::theme::{SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_6, SPACE_8};
use std::sync::Arc;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, rems,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit_assets::IconName as Lucide;
use teams_core::csa::{ChannelKind, Team};
use teams_core::notifications::{ChannelNotifications, Delivery};
use teams_core::richtext;
use teams_core::teams::{self, ChannelMember, DriveItem, TeamCard};

use crate::backend::Backend;

/// Icon after a channel's name in the Teams tree and headers, like Teams.
pub fn kind_icon(kind: ChannelKind) -> Option<Icon> {
    match kind {
        ChannelKind::Standard => None,
        ChannelKind::Private => Some(Icon::new(Lucide::Lock)),
        ChannelKind::Shared => Some(Icon::new(Lucide::Users)),
    }
}

fn kind_label(kind: ChannelKind) -> &'static str {
    match kind {
        ChannelKind::Standard => "Standard channel",
        ChannelKind::Private => "Private channel",
        ChannelKind::Shared => "Shared channel",
    }
}

/// "30 April 2026", or "30 April" this year (Teams' Modified column).
pub fn modified_date(iso: &str, now_year: i32) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(iso) else { return String::new() };
    let t = t.with_timezone(&chrono::Local);
    use chrono::Datelike;
    if t.year() == now_year { t.format("%-d %B").to_string() } else { t.format("%-d %B %Y").to_string() }
}

fn delivery(d: Delivery) -> &'static str {
    match d {
        Delivery::BannerAndFeed => "Banner and feed",
        Delivery::Feed => "Only show in feed",
        Delivery::Off => "Off",
    }
}

/// The channel notification choices of the list's right-click menu, by name.
pub fn notifications_summary(n: &ChannelNotifications) -> Vec<(&'static str, String)> {
    vec![
        ("All new posts", delivery(n.all_new_posts).into()),
        ("Include all replies", if n.include_replies { "On" } else { "Off" }.into()),
        ("Channel mentions", delivery(n.channel_mentions).into()),
    ]
}

fn section_title(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    div().pt(SPACE_4).pb(SPACE_1).text_xs().font_weight(FontWeight::SEMIBOLD).text_color(cx.theme().muted_foreground).child(text.into())
}

// ---------------------------------------------------------------- Files tab

/// A channel's Files tab: its SharePoint folder, browsable, files open in the browser.
pub struct FilesView {
    backend: Arc<Backend>,
    /// Breadcrumb from the channel's root: (drive, folder item, name, web url).
    path: Vec<(String, String, SharedString, Option<String>)>,
    items: Vec<DriveItem>,
    loading: bool,
    error: Option<SharedString>,
    status: Option<SharedString>,
}

impl FilesView {
    pub fn new(backend: Arc<Backend>, group_id: String, channel_id: String, cx: &mut Context<Self>) -> Self {
        let task = backend.call(move |s| async move { teams::files_folder(&s, &group_id, &channel_id).await });
        cx.spawn(async move |this, cx| {
            let root = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |view, cx| match root {
                Ok(root) => {
                    let drive = root.parent_reference.and_then(|p| p.drive_id).unwrap_or_default();
                    view.path.push((drive, root.id, "Documents".into(), root.web_url));
                    view.load(cx);
                }
                Err(e) => {
                    view.loading = false;
                    view.error = Some(format!("Couldn't load the files: {e}").into());
                    cx.notify();
                }
            });
        })
        .detach();
        Self { backend, path: Vec::new(), items: Vec::new(), loading: true, error: None, status: None }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some((drive, item, ..)) = self.path.last().cloned() else { return };
        self.loading = true;
        self.error = None;
        let depth = self.path.len();
        let task = self.backend.call(move |s| async move { teams::children(&s, &drive, &item).await });
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |view, cx| {
                if view.path.len() != depth {
                    return; // navigated away meanwhile
                }
                view.loading = false;
                match result {
                    Ok(items) => view.items = items,
                    Err(e) => view.error = Some(format!("Couldn't load the files: {e}").into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_item(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(item) = self.items.get(ix).cloned() else { return };
        if item.is_folder() {
            let drive = self.path.last().map(|p| p.0.clone()).unwrap_or_default();
            self.path.push((drive, item.id, item.name.into(), item.web_url));
            self.items.clear();
            self.load(cx);
        } else if let Some(url) = item.web_url.filter(|u| richtext::is_safe_link(u)) {
            cx.open_url(&url);
        }
    }

    fn up_to(&mut self, depth: usize, cx: &mut Context<Self>) {
        if depth < self.path.len() {
            self.path.truncate(depth);
            self.items.clear();
            self.load(cx);
        }
    }

    fn download(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(item) = self.items.get(ix).cloned() else { return };
        let drive = self.path.last().map(|p| p.0.clone()).unwrap_or_default();
        self.status = Some(format!("Downloading {}…", item.name).into());
        let task = self.backend.save_drive_item(drive, item.id, item.name);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |view, cx| {
                view.status = Some(match result {
                    Ok(path) => format!("Saved to {}", path.display()).into(),
                    Err(e) => format!("Download failed: {e}").into(),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for FilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let year = chrono::Datelike::year(&chrono::Local::now());
        let crumbs = self.path.iter().enumerate().flat_map(|(i, (.., name, _))| {
            let last = i + 1 == self.path.len();
            let sep = (i > 0).then(|| Icon::new(Lucide::ChevronRight).size_3().text_color(theme.muted_foreground).into_any_element());
            let crumb = div()
                .id(("crumb", i))
                .when(last, |d| d.font_weight(FontWeight::SEMIBOLD))
                .when(!last, |d| d.cursor_pointer().text_color(theme.muted_foreground).hover(|d| d.underline()))
                .child(name.clone())
                .on_click(cx.listener(move |view, _, _, cx| view.up_to(i + 1, cx)))
                .into_any_element();
            sep.into_iter().chain([crumb])
        });
        let site = self.path.last().and_then(|p| p.3.clone()).filter(|u| richtext::is_safe_link(u));
        let toolbar = div()
            .flex()
            .items_center()
            .gap(SPACE_1)
            .px(SPACE_6)
            .py(SPACE_2)
            .text_sm()
            .children(crumbs)
            .child(div().flex_1())
            .children(site.map(|url| {
                Button::new("files-sharepoint").ghost().small().icon(Lucide::ExternalLink).label("Open in SharePoint").on_click(move |_, _, cx| cx.open_url(&url))
            }));
        let column = |text: &'static str| div().text_xs().text_color(theme.muted_foreground).child(text);
        let header = div()
            .flex()
            .items_center()
            .gap(SPACE_3)
            .mx(SPACE_6)
            .px(SPACE_2)
            .h(rems(2.))
            .border_b_1()
            .border_color(theme.border)
            .child(div().w(rems(1.25)))
            .child(column("Name").flex_1())
            .child(column("Modified").w(rems(9.)))
            .child(column("Modified By").w(rems(11.)))
            .child(div().w(rems(1.75)));
        let rows = self.items.iter().enumerate().map(|(ix, item)| {
            let icon = if item.is_folder() { Lucide::Folder } else { Lucide::File };
            let modified = item.last_modified_date_time.as_deref().map(|t| modified_date(t, year)).unwrap_or_default();
            let download = (!item.is_folder()).then(|| {
                Button::new(("files-download", ix))
                    .ghost()
                    .xsmall()
                    .icon(Lucide::Download)
                    .tooltip("Download")
                    .on_click(cx.listener(move |view, _, _, cx| {
                        cx.stop_propagation();
                        view.download(ix, cx)
                    }))
            });
            div()
                .id(("file", ix))
                .flex()
                .items_center()
                .gap(SPACE_3)
                .mx(SPACE_6)
                .px(SPACE_2)
                .h(rems(2.5))
                .text_sm()
                .border_b_1()
                .border_color(theme.border)
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover))
                .child(Icon::new(icon).size_4().text_color(if item.is_folder() { theme.primary } else { theme.muted_foreground }))
                .child(div().flex_1().min_w_0().truncate().child(item.name.clone()))
                .child(div().w(rems(9.)).text_xs().text_color(theme.muted_foreground).child(modified))
                .child(div().w(rems(11.)).truncate().text_xs().text_color(theme.muted_foreground).child(item.modified_by().to_string()))
                .child(div().w(rems(1.75)).children(download))
                .on_click(cx.listener(move |view, _, _, cx| view.open_item(ix, cx)))
        });
        let note = |text: SharedString| div().px(SPACE_8).py(SPACE_4).text_sm().text_color(theme.muted_foreground).child(text);
        let empty = (!self.loading && self.error.is_none() && self.items.is_empty()).then(|| note("This folder is empty.".into()));
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(toolbar)
            .child(header)
            .child(
                div()
                    .id("files-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .when(self.loading, |d| d.child(note("Loading…".into())))
                    .children(self.error.clone().map(note))
                    .children(empty),
            )
            .children(self.status.clone().map(|s| div().px(SPACE_6).py(SPACE_1).text_xs().text_color(theme.muted_foreground).child(s)))
    }
}

// ---------------------------------------------------------------- Info panel

pub struct CloseInfo;

/// What the info panel is about.
#[derive(Clone)]
pub enum InfoSubject {
    Channel { team: Team, channel_id: String },
    Team(Team),
}

/// Teams' right-hand "Channel info" / "Team info" panel, read-only.
pub struct InfoPanel {
    backend: Arc<Backend>,
    subject: InfoSubject,
    members: Option<Result<Vec<ChannelMember>, String>>,
    notifications: Option<Result<ChannelNotifications, String>>,
}

impl EventEmitter<CloseInfo> for InfoPanel {}

impl InfoPanel {
    pub fn new(backend: Arc<Backend>, subject: InfoSubject, cx: &mut Context<Self>) -> Self {
        let (team, channel_id) = match &subject {
            InfoSubject::Channel { team, channel_id } => (team, channel_id.clone()),
            // A team's members are its General channel's.
            InfoSubject::Team(team) => (team, team.channels.iter().find(|c| c.is_general).map_or(team.id.clone(), |c| c.id.clone())),
        };
        if let Some(group) = team.group_id().map(str::to_string) {
            let channel = channel_id.clone();
            let task = backend.call(move |s| async move { teams::channel_members(&s, &group, &channel).await });
            cx.spawn(async move |this, cx| {
                let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
                let _ = this.update(cx, |p, cx| {
                    p.members = Some(result);
                    cx.notify();
                });
            })
            .detach();
        }
        if matches!(subject, InfoSubject::Channel { .. }) {
            let team_id = team.id.clone();
            let task = backend.clone().call(move |s| async move { teams_core::notifications::get_channel(&s, &team_id, &channel_id).await });
            cx.spawn(async move |this, cx| {
                let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
                let _ = this.update(cx, |p, cx| {
                    p.notifications = Some(result);
                    cx.notify();
                });
            })
            .detach();
        }
        Self { backend, subject, members: None, notifications: None }
    }

    pub fn is_about(&self, id: &str) -> bool {
        match &self.subject {
            InfoSubject::Channel { channel_id, .. } => channel_id == id,
            InfoSubject::Team(team) => team.id == id,
        }
    }
}

impl Render for InfoPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (title, name, lines, description, team) = match &self.subject {
            InfoSubject::Channel { team, channel_id } => {
                let channel = team.channels.iter().find(|c| &c.id == channel_id);
                let kind = channel.map_or(ChannelKind::Standard, |c| c.kind());
                let name = channel.map_or(String::new(), |c| c.display_name.clone());
                ("Channel info", name, vec![kind_label(kind).to_string(), team.display_name.clone()], channel.and_then(|c| c.description.clone()), team)
            }
            InfoSubject::Team(team) => {
                let access = match team.access_type {
                    Some(1) => "Private team",
                    Some(3) => "Public team",
                    _ => "Team",
                };
                let role = if team.member_role_string.as_deref() == Some("admin") { "You're an owner" } else { "You're a member" };
                ("Team info", team.display_name.clone(), vec![access.into(), role.into()], team.description.clone(), team)
            }
        };
        let header = div()
            .flex()
            .items_center()
            .h(rems(3.5))
            .px(SPACE_4)
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(Button::new("info-close").ghost().small().icon(Lucide::X).tooltip("Close").on_click(cx.listener(|_, _, _, cx| cx.emit(CloseInfo))));
        let about = div()
            .child(div().pt(SPACE_4).text_lg().font_weight(FontWeight::SEMIBOLD).child(name))
            .children(lines.into_iter().map(|l| div().text_sm().text_color(muted).child(l)))
            .child(section_title("About", cx))
            .child(div().text_sm().when(description.is_none(), |d| d.text_color(muted)).child(description.filter(|d| !d.is_empty()).unwrap_or("No description".into())));
        let notifications = match &self.notifications {
            None if matches!(self.subject, InfoSubject::Channel { .. }) => Some(div().text_sm().text_color(muted).child("Loading…").into_any_element()),
            None => None,
            Some(Err(e)) => Some(div().text_sm().text_color(theme.danger).child(e.clone()).into_any_element()),
            Some(Ok(n)) => Some(
                div()
                    .children(notifications_summary(n).into_iter().map(|(k, v)| {
                        div().flex().justify_between().text_sm().child(k).child(div().text_color(muted).child(v))
                    }))
                    .into_any_element(),
            ),
        };
        // Team info lists its channels, hidden ones marked (Teams' "Channels" tab of Manage team);
        // private and shared channels only when we're in them (`isMember` there is membership).
        let channels = matches!(self.subject, InfoSubject::Team(_)).then(|| {
            let mut list: Vec<_> = team.channels.iter().filter(|c| !c.is_archived && (c.is_member || c.kind() == ChannelKind::Standard)).collect();
            list.sort_by_key(|c| (!c.is_general, c.display_name.to_lowercase()));
            div().children(list.into_iter().map(|c| {
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_1)
                    .h(rems(1.75))
                    .text_sm()
                    .child(div().min_w_0().truncate().child(c.display_name.clone()))
                    .children(kind_icon(c.kind()).map(|i| i.size_3().text_color(muted)))
                    .when(!c.is_shown(), |d| d.child(div().ml_auto().text_xs().text_color(muted).child("Hidden")))
            }))
        });
        let total = team.membership_summary.as_ref().and_then(|m| m.total_member_count);
        let members = match &self.members {
            None => div().text_sm().text_color(muted).child("Loading…").into_any_element(),
            Some(Err(e)) => div().text_sm().text_color(theme.danger).child(e.clone()).into_any_element(),
            Some(Ok(list)) => div()
                .children(list.iter().map(|m| {
                    let role = if m.is_owner() { "Owner" } else if m.roles.iter().any(|r| r == "guest") { "Guest" } else { "" };
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_2)
                        .h(rems(2.))
                        .text_sm()
                        .child({
                            let mri = m.user_id.as_ref().map(|id| format!("8:orgid:{id}"));
                            crate::avatar::sized(crate::avatar::person(&self.backend, mri.as_deref(), &m.display_name), crate::theme::AVATAR_SM)
                        })
                        .child(div().flex_1().min_w_0().truncate().child(m.display_name.clone()))
                        .child(div().text_xs().text_color(muted).child(role))
                }))
                .into_any_element(),
        };
        let member_count = match (&self.members, &self.subject) {
            (Some(Ok(list)), InfoSubject::Channel { .. }) => format!("Members ({})", list.len()),
            (_, InfoSubject::Team(_)) if total.is_some() => format!("Members ({})", total.unwrap_or_default()),
            (Some(Ok(list)), _) => format!("Members ({})", list.len()),
            _ => "Members".into(),
        };
        div()
            .flex()
            .flex_col()
            .w(rems(20.))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(header)
            .child(
                div()
                    .id("info-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(SPACE_4)
                    .pb(SPACE_4)
                    .child(about)
                    .when_some(notifications, |d, n| d.child(section_title("Notifications", cx)).child(n))
                    .when_some(channels, |d, c| d.child(section_title("Channels", cx)).child(c))
                    .child(section_title(member_count, cx))
                    .child(members),
            )
    }
}

// ---------------------------------------------------------------- Join a team

/// A team was joined (or asked to join): the sidebar needs a resync.
pub struct TeamJoined;

/// "Join a team": suggestions, search by name, and joining with a code.
pub struct JoinTeamsPage {
    backend: Arc<Backend>,
    search: Entity<InputState>,
    code: Entity<InputState>,
    teams: Vec<TeamCard>,
    loading: bool,
    /// Group ids asked for (joined, or waiting for a private team's owner).
    requested: Vec<String>,
    status: Option<SharedString>,
    query_seq: u64,
}

impl EventEmitter<TeamJoined> for JoinTeamsPage {}

impl JoinTeamsPage {
    pub fn new(backend: Arc<Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search teams"));
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("Enter code"));
        cx.subscribe(&search, |page, input, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                let q = input.read(cx).value().trim().to_string();
                page.load(q, cx);
            }
        })
        .detach();
        cx.subscribe(&code, |page, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) {
                page.join_code(cx);
            }
        })
        .detach();
        let mut page = Self { backend, search, code, teams: Vec::new(), loading: true, requested: Vec::new(), status: None, query_seq: 0 };
        page.load(String::new(), cx);
        page
    }

    /// Suggestions for an empty query, else a search (debounced).
    fn load(&mut self, query: String, cx: &mut Context<Self>) {
        self.query_seq += 1;
        let seq = self.query_seq;
        self.loading = true;
        let backend = self.backend.clone();
        cx.spawn(async move |this, cx| {
            if !query.is_empty() {
                cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
            }
            if this.update(cx, |p, _| p.query_seq != seq).unwrap_or(true) {
                return;
            }
            let task = backend.call(move |s| async move { if query.is_empty() { teams::suggested(&s).await } else { teams::find(&s, &query).await } });
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |p, cx| {
                if p.query_seq != seq {
                    return;
                }
                p.loading = false;
                match result {
                    Ok(teams) => p.teams = teams,
                    Err(e) => p.status = Some(format!("Couldn't load teams: {e}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn join(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(card) = self.teams.get(ix).cloned() else { return };
        self.requested.push(card.group_id.clone());
        let group = card.group_id.clone();
        let task = self.backend.call(move |s| async move { teams::join(&s, &group).await });
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |p, cx| {
                match result {
                    Ok(()) if card.access_type.as_deref() == Some("Private") => {
                        p.status = Some(format!("Request sent to join {}. A team owner needs to approve it.", card.display_name).into())
                    }
                    Ok(()) => {
                        p.status = Some(format!("You joined {}.", card.display_name).into());
                        cx.emit(TeamJoined);
                    }
                    Err(e) => {
                        p.requested.retain(|g| g != &card.group_id);
                        p.status = Some(format!("Couldn't join {}: {e}", card.display_name).into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn join_code(&mut self, cx: &mut Context<Self>) {
        let code = self.code.read(cx).value().trim().to_string();
        if code.is_empty() {
            return;
        }
        self.status = Some("Joining…".into());
        let task = self.backend.call(move |s| async move { teams::join_by_code(&s, &code).await });
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |p, cx| {
                p.status = Some(match result {
                    Ok(j) if j.is_team_owner_approval_required => "Request sent. A team owner needs to approve it.".into(),
                    Ok(_) => {
                        cx.emit(TeamJoined);
                        "You joined the team.".into()
                    }
                    Err(e) => format!("Couldn't join with that code: {e}").into(),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for JoinTeamsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let card = |id: SharedString| {
            div()
                .id(id)
                .w(rems(15.))
                .h(rems(11.))
                .p(SPACE_4)
                .flex()
                .flex_col()
                .gap(SPACE_1)
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
        };
        let code_card = card("join-code".into())
            .items_center()
            .justify_center()
            .gap(SPACE_2)
            .child(Icon::new(Lucide::UserPlus).size_6().text_color(theme.primary))
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Join a team with a code"))
            .child(Input::new(&self.code).small())
            .child(Button::new("join-code-button").primary().small().label("Join team").on_click(cx.listener(|p, _, _, cx| p.join_code(cx))));
        let cards = self.teams.iter().enumerate().map(|(ix, t)| {
            let requested = self.requested.contains(&t.group_id);
            let label = match (requested, t.access_type.as_deref()) {
                (true, Some("Private")) => "Requested",
                (true, _) => "Joined",
                (false, Some("Private")) => "Request to join",
                (false, _) => "Join team",
            };
            let meta = match t.members_count {
                Some(n) => format!("{} · {n} members", t.access_type.as_deref().unwrap_or("Public")),
                None => t.access_type.clone().unwrap_or_default(),
            };
            card(SharedString::from(format!("team-card-{ix}")))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_2)
                        .child(crate::avatar::sized(gpui_component::avatar::Avatar::new().name(crate::avatar::initials_name(&t.display_name)), crate::theme::AVATAR_MD))
                        .child(div().min_w_0().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(t.display_name.clone())),
                )
                .child(div().text_xs().text_color(theme.muted_foreground).child(meta))
                .child(div().flex_1().min_h_0().overflow_hidden().text_xs().child(t.description.clone().unwrap_or_default()))
                .child(Button::new(("join-team", ix)).small().label(label).disabled(requested).on_click(cx.listener(move |p, _, _, cx| p.join(ix, cx))))
        });
        let empty = (!self.loading && self.teams.is_empty()).then(|| div().text_sm().text_color(theme.muted_foreground).child("No teams found."));
        div()
            .id("join-teams")
            .size_full()
            .overflow_y_scroll()
            .bg(crate::theme::palette(cx).chat_bg)
            .p(SPACE_6)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_4)
                    .pb(SPACE_4)
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Join a team"))
                    .child(div().flex_1())
                    .child(div().w(rems(16.)).child(Input::new(&self.search).small().prefix(Icon::new(Lucide::Search).size_4()))),
            )
            .children(self.status.clone().map(|s| div().pb(SPACE_3).text_sm().child(s)))
            .child(div().flex().flex_wrap().gap(SPACE_4).child(code_card).children(cards))
            .when(self.loading, |d| d.child(div().pt(SPACE_4).text_sm().text_color(theme.muted_foreground).child("Loading…")))
            .children(empty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modified_dates_like_teams() {
        assert_eq!(modified_date("2026-04-30T11:47:42Z", 2026), "30 April");
        assert_eq!(modified_date("2025-07-03T23:19:48Z", 2026).ends_with("2025"), true);
        assert_eq!(modified_date("garbage", 2026), "");
    }

    #[test]
    fn notification_lines() {
        let n = ChannelNotifications { all_new_posts: Delivery::Feed, include_replies: true, channel_mentions: Delivery::BannerAndFeed };
        assert_eq!(
            notifications_summary(&n),
            [("All new posts", "Only show in feed".into()), ("Include all replies", "On".into()), ("Channel mentions", "Banner and feed".into())]
        );
    }
}
