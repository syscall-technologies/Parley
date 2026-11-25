//! Conversation pane: message history of one chat or channel, plus the composer.

use crate::theme::{SPACE_HALF, SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_6, SPACE_8};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local};
use gpui::{
    Anchor, AnyElement, AnyView, App, Context, ElementId, Entity, EventEmitter, ExternalPaths, FocusHandle, FontWeight, KeyDownEvent, ListAlignment,
    ListOffset, ListState, SharedString, Hsla, WeakEntity, Window, div, img, list, prelude::*, px, relative, rems, rgb,
};
use gpui_component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_component::popover::Popover;
use gpui_component::text::{TextView, TextViewStyle};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Icon, IconName, Sizable};
use gpui_kit_assets::IconName as Lucide;
use teams_core::cards::{self, Card};
use teams_core::chat::{self, Horizon, Message, QUICK_REACTIONS, Reaction, reaction_emoji};
use teams_core::funstuff;
use teams_core::mt::Profile;
use teams_core::richtext::{self, Block, Display, ImagePreview};

use crate::backend::{Action, Backend, SyncError, VISIBLE_MESSAGES};
use crate::calendar::JoinMeeting;
use crate::call::MeetingJoin;
use crate::composer::{self, Composer, EditLast, Sent};
use crate::emoji_picker::{EmojiPicker, Picked};
use crate::settings::{Animations, MessageLayout};
use crate::theme;

/// Consecutive messages from the same sender within this window share one header (like Teams).
const GROUP_WINDOW_MS: i64 = 5 * 60 * 1000;
/// Teams re-sends Control/Typing every few seconds while someone types.
const TYPING_TIMEOUT: Duration = Duration::from_secs(6);
/// Extra indent for replies in channel threads (the post's avatar column and gap).
const REPLY_INDENT: f32 = 40.;
/// Inner side padding of a channel thread card.
const CARD_PADDING: f32 = 16.;

/// Teams only shows read receipts in chats up to this many members.
const READ_RECEIPT_MAX_MEMBERS: usize = 20;
/// There is no push for other people's reads: while a chat is open and the window is in
/// front, "Seen" is re-read this often.
const HORIZON_REFRESH: Duration = Duration::from_secs(20);
/// Jumping to an old message pages back at most this many times (~50 messages each) before giving up.
const MAX_JUMP_PAGES: u32 = 60;
/// The jumped-to message stays tinted this long, then fades out over `HIGHLIGHT_FADE`.
const HIGHLIGHT_HOLD: Duration = Duration::from_millis(1500);
const HIGHLIGHT_FADE: Duration = Duration::from_millis(1000);
/// Status notices ("Saved to …") disappear after this long.
/// A message appended live slides up this far while fading in, over `APPEAR` (ease-out).
const APPEAR_RISE: f32 = 12.;
const APPEAR: Duration = Duration::from_millis(220);
/// This close to the end still counts as at the bottom: rows that grow after layout (a slide-in,
/// the receipt moving down, an image) leave the list a few pt short of its exact end.
const AT_BOTTOM_SLACK: f32 = 32.;
const NOTICE_TIMEOUT: Duration = Duration::from_secs(6);
/// Image viewer zoom: each click multiplies or divides by this, within the limits.
const ZOOM_STEP: f32 = 1.25;
const ZOOM_LIMITS: (f32, f32) = (0.25, 4.);

/// Asks the shell to open the 1:1 chat with someone (from a profile card).
pub struct OpenChatWith(pub String);

/// A Teams deep link (`/l/message`, `/l/chat`, ...) was clicked: the shell opens it in-app
/// when it knows the conversation, else in the browser.
pub struct OpenLink(pub String);

/// The message to jump to wasn't found in the history (the view stays at the newest messages).
pub struct JumpMissed;

/// "Forward" in a message's menu: the shell asks where to (`conversation_id` is set).
pub struct ForwardMessage(pub Message);

/// "Mark as unread" went through: the shell shows the chat unread.
pub struct MarkedUnread(pub String);

/// A message to scroll to (from search or Activity), until it's found or we give up.
struct Jump {
    id: String,
    pages: u32,
}

/// The viewer strip's thumbnails are 4 rem tall: 256 px covers Retina at 200 % zoom.
const STRIP_PX: u32 = 256;

/// The most pixels the viewer can show of an image on a side: the window in device pixels times
/// the zoom, rounded up to 512 so resizing doesn't decode it again for every few pixels.
fn viewer_px(window: &Window, zoom: f32) -> u32 {
    let size = window.viewport_size();
    let px = f32::from(size.width.max(size.height)) * window.scale_factor() * zoom.max(1.);
    (px as u32).div_ceil(512).max(1) * 512
}

/// Full-size image viewer: the image (its message and original's URL) and the zoom.
struct Viewer {
    msg: String,
    url: String,
    zoom: f32,
}

/// Profile card state: who, and their profile once loaded.
struct ProfileCard {
    mri: String,
    name: SharedString,
    profile: Option<Profile>,
}

struct Row {
    /// Index into `ConversationView::messages`.
    msg: usize,
    sender: SharedString,
    sender_mri: String,
    mine: bool,
    time: SharedString,
    show_header: bool,
    display: Display,
    edited: bool,
    reactions: Vec<Reaction>,
    /// Image attachments, shown as thumbnails under the body.
    images: Vec<ImagePreview>,
    /// Bot, app and connector cards and link previews, under the body (`crate::cards`).
    app_cards: Arc<[Card]>,
    /// Channel reply (indented under its post).
    thread_reply: bool,
    /// Channel post (the first message of its thread card).
    thread_root: bool,
    /// A collapsed thread's summary: (post id, "Open N replies from X, Y").
    expand: Option<(String, String)>,
    /// Channels: this row's slice of its thread card. One row per message keeps the list's
    /// measured heights, splicing and jump-to-message per message; the card is drawn by edges.
    card: Option<CardPart>,
    /// The date divider above this row ("Today", "Yesterday", "9 November") on a new day:
    /// chats, and inside opened (expanded) channel threads.
    day: Option<SharedString>,
    /// The "Last read" line above this row: the first message we hadn't read when the chat opened.
    read_line: bool,
}

/// Where a row sits in its channel thread card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CardPart {
    /// First row: top border and corners.
    top: bool,
    /// Last row: bottom border and corners, and the "Reply" footer.
    bottom: bool,
    /// First row under the post: a divider above it.
    divider: bool,
}

/// Parsed message bodies by message id, so rebuilding rows after a push doesn't
/// re-parse the whole window: (version, content, display, image attachments, cards).
#[derive(Default)]
/// Also holds the chat members' names (MRI, name) for system events, and the translations
/// being shown (message id → translated HTML).
struct Displays(
    HashMap<String, (Option<String>, String, Display, Vec<ImagePreview>, Arc<[Card]>)>,
    Vec<(String, String)>,
    HashMap<String, String>,
    /// Bare message links (e.g. sent by Parley) show Teams' "Sender: preview..." text.
    Option<Arc<Backend>>,
);

impl Displays {
    fn get(&mut self, m: &Message) -> (Display, Vec<ImagePreview>, Arc<[Card]>) {
        let translated;
        let m = match self.2.get(&m.id) {
            Some(html) => {
                translated = Message { content: html.clone(), ..m.clone() };
                &translated
            }
            None => m,
        };
        if let Some((version, content, display, images, cards)) = self.0.get(&m.id)
            && *version == m.version
            && *content == m.content
            && !m.is_deleted()
        {
            return (display.clone(), images.clone(), cards.clone());
        }
        let names = &self.1;
        let display = match richtext::display(m, &|mri| names.iter().find(|(m, _)| m == mri).map(|(_, n)| n.clone())) {
            Display::Html(html) if html.contains("/l/message/") => Display::Html(richtext::pretty_message_links(&html, &|u| self.3.as_ref()?.link_label(u))),
            display => display,
        };
        let images: Vec<_> = richtext::attachments(m).into_iter().filter_map(|a| a.image).collect();
        let cards: Arc<[Card]> = cards::cards(m).into();
        self.0.insert(m.id.clone(), (m.version.clone(), m.content.clone(), display.clone(), images.clone(), cards.clone()));
        (display, images, cards)
    }
}

/// Collapsed threads show this many of their latest replies (like Teams).
const VISIBLE_REPLIES: usize = 1;

pub struct ConversationView {
    backend: Arc<Backend>,
    conv: String,
    title: SharedString,
    is_channel: bool,
    members: Vec<(String, String)>,
    messages: Vec<Message>,
    rows: Vec<Row>,
    displays: Displays,
    list: ListState,
    limit: u32,
    loading_older: bool,
    at_beginning: bool,
    hovered: Option<usize>,
    /// "Name is typing…", cleared by ClearTyping or after a few seconds.
    typing: Option<(SharedString, Instant)>,
    composer: Option<Entity<Composer>>,
    /// e.g. the other person's status in a 1:1 chat.
    subtitle: Option<SharedString>,
    /// The header's avatar, built by the shell from the chat list row.
    avatar: Option<Rc<dyn Fn(&Window) -> AnyElement>>,
    /// Meeting chats: the header's Join.
    join: Option<MeetingJoin>,
    /// The channel's team id (tags and translation), and the group mentions offered.
    team: Option<String>,
    groups: Vec<chat::Mention>,
    /// Channels: the names a message's "Copy link" carries.
    channel_names: Option<crate::links::ChannelNames>,
    /// Channels: the Posts/Files tabs and the info button, drawn by the shell.
    header_extra: Option<Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>>,
    /// Shown instead of the messages and the compose box (a channel's Files tab).
    body: Option<AnyView>,
    /// Header chat management (rename, people, "…"), set by the shell.
    manage: Option<Entity<crate::chat_manage::ChatManage>>,
    /// No header: the meeting chat next to a call has the panel's own.
    pub headerless: bool,
    /// The pointer is over that Join (gpui's hover state, for `call::join_activation`). Kept here
    /// because gpui only reports hover changes: state made in `render` would reset on every frame.
    join_hovered: bool,
    /// `join_hovered` when the button went down: a 1 px move while it is held reports "not
    /// hovered" in gpui, which dropped real clicks (Boss needed 1–4 clicks).
    join_armed: bool,
    last_read: Option<String>,
    /// Our window is in front (read receipts wait until it is).
    window_active: bool,
    profile_card: Option<ProfileCard>,
    /// Channel threads the user expanded.
    expanded: std::collections::HashSet<String>,
    /// Members' read positions, for "Seen" on our messages (chats only).
    horizons: Vec<Horizon>,
    /// Our message with Teams' "Seen" eye, and our newest one with its "Sent" check (ids).
    status: (Option<String>, Option<String>),
    /// Our read position when the chat opened (`None` until fetched), and whether the first sync landed.
    my_horizon: Option<i64>,
    synced: bool,
    /// The message under the "Last read" line, placed once both are in (read receipts wait for it,
    /// so the receipt can't move the line); kept while the chat stays open, cleared when we send.
    read_line: Option<String>,
    read_line_placed: bool,
    /// Messages appended live, sliding in: when their entrance started (on first paint).
    appearing: HashMap<String, Option<Instant>>,
    /// A message arrived while scrolled up: the "New messages" pill.
    new_below: bool,
    /// The pill or arrow was clicked: easing down to the newest message.
    scrolling_to_end: bool,
    error: Option<SharedString>,
    jump: Option<Jump>,
    /// Message kept in view across list resets (e.g. the refresh after a jump), until the user scrolls.
    anchor: Option<String>,
    /// Tinted message and when the tint started (on its first paint).
    highlight: Option<(String, Option<Instant>)>,
    /// Search terms marked in a message opened from search: (message id, query).
    marked: Option<(String, String)>,
    /// Full-size image shown over the conversation.
    viewer: Option<Viewer>,
    /// Takes the viewer's keys (Esc, Left, Right).
    viewer_focus: FocusHandle,
    /// Short status line, e.g. where an image was saved.
    notice: Option<SharedString>,
    /// "Copied to clipboard", over the messages' top right like Teams' toast.
    toast: Option<SharedString>,
    /// Inline image under the mouse, and the one whose "…" menu is open (thumbnail URLs):
    /// either shows its Share / "…" overlay.
    image_hover: Option<String>,
    image_menu: Option<String>,
    /// Message whose "add reaction" choices are open.
    reacting: Option<String>,
    /// Hover bar's "More reactions" picker: (message id, picker).
    emoji_picker: Option<(String, Entity<EmojiPicker>)>,
    /// Message whose hover bar "…" menu is open (its bar stays up meanwhile).
    bar_menu: Option<String>,
    /// Dev aid for screenshots: `PARLEY_DEBUG_EMOJI=bar|react[:query]|compose[:query]` shows
    /// the hover bar on the newest message, or a picker, once messages are in.
    debug_emoji: Option<String>,
    /// Layout the rows were last drawn with; a change re-measures them.
    layout: MessageLayout,
    /// Chats: pinned messages, newest pin first (the bar over the messages).
    pinned: Vec<Message>,
}

impl EventEmitter<OpenChatWith> for ConversationView {}
impl EventEmitter<JumpMissed> for ConversationView {}
impl EventEmitter<OpenLink> for ConversationView {}
impl EventEmitter<JoinMeeting> for ConversationView {}
impl EventEmitter<ForwardMessage> for ConversationView {}
impl EventEmitter<MarkedUnread> for ConversationView {}

impl ConversationView {
    pub fn new(
        backend: Arc<Backend>,
        conv: String,
        title: SharedString,
        members: Vec<(String, String)>,
        is_channel: bool,
        window_active: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let list = ListState::new(0, ListAlignment::Bottom, px(800.));
        let weak = cx.entity().downgrade();
        list.set_scroll_handler(move |event, _window, cx| {
            let Some(view) = weak.upgrade() else { return };
            view.update(cx, |view, cx| {
                view.anchor = None;
                view.scrolling_to_end = false;
                if event.visible_range.start == 0 && event.is_scrolled {
                    view.load_older(cx);
                }
            });
        });
        let mut view = Self {
            backend: backend.clone(),
            is_channel,
            conv: conv.clone(),
            title,
            members: members.clone(),
            messages: Vec::new(),
            rows: Vec::new(),
            displays: Displays(HashMap::new(), members, HashMap::new(), Some(backend.clone())),
            list,
            limit: VISIBLE_MESSAGES,
            loading_older: false,
            at_beginning: false,
            hovered: None,
            typing: None,
            composer: None,
            subtitle: None,
            avatar: None,
            join: None,
            team: None,
            groups: Vec::new(),
            channel_names: None,
            header_extra: None,
            body: None,
            manage: None,
            headerless: false,
            join_hovered: false,
            join_armed: false,
            last_read: None,
            window_active,
            profile_card: None,
            expanded: Default::default(),
            horizons: Vec::new(),
            my_horizon: None,
            synced: false,
            read_line: None,
            read_line_placed: false,
            appearing: HashMap::new(),
            status: (None, None),
            new_below: false,
            scrolling_to_end: false,
            error: None,
            jump: None,
            anchor: None,
            highlight: None,
            marked: None,
            viewer: None,
            viewer_focus: cx.focus_handle(),
            notice: None,
            toast: None,
            image_hover: None,
            image_menu: None,
            reacting: None,
            emoji_picker: None,
            bar_menu: None,
            debug_emoji: std::env::var("PARLEY_DEBUG_EMOJI").ok(),
            layout: MessageLayout::default(),
            pinned: Vec::new(),
        };
        // Leaving the chat with the viewer open frees its images too.
        cx.on_release(|view, cx| {
            if view.viewer.is_some() {
                view.backend.images().keep_viewer(&[]).into_iter().for_each(|img| cx.drop_image(img, None));
            }
        })
        .detach();
        view.set_messages(backend.cached_messages(&conv));
        view.refresh(cx);
        view.load_pins(cx);
        let task = backend.my_horizon(conv.clone());
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |view, cx| {
                // Unknown: no line, and the read receipt mustn't wait for it.
                view.my_horizon = Some(result.unwrap_or_else(|e| {
                    log::warn!("read horizon: {e}");
                    i64::MAX
                }));
                view.place_read_line();
                cx.notify();
            })
        })
        .detach();
        // Ends when the chat closes (the view is dropped).
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(HORIZON_REFRESH).await;
                let alive = this.update(cx, |view, cx| {
                    if horizon_refresh_due(view.is_channel, view.members.len(), view.window_active) {
                        view.load_horizons(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        view
    }

    pub fn conv(&self) -> &str {
        &self.conv
    }

    /// Pulls new messages from the server.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_horizons(cx);
        let task = self.backend.sync_messages(self.conv.clone(), self.limit);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(SyncError::from).and_then(|r| r);
            this.update(cx, |view, cx| {
                match result {
                    Ok(messages) => {
                        view.error = None;
                        view.set_messages(messages);
                    }
                    // Network blips: the next resync (on reconnect) fetches them; no red line.
                    Err(e) if e.transient => log::warn!("refresh {}: {e}", view.conv),
                    Err(e) => view.error = Some(e.to_string().into()),
                }
                view.synced = true;
                view.place_read_line();
                cx.notify();
            })
        })
        .detach();
    }

    /// Re-reads the visible window from the cache (after a push, send or action).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let messages = self.backend.cached_window(&self.conv, self.limit);
        self.load_horizons(cx);
        self.typing = None;
        self.set_messages(messages);
        cx.notify();
    }

    /// Re-fetches who has read what (on open, resync, new messages and horizon pushes).
    pub fn load_horizons(&mut self, cx: &mut Context<Self>) {
        if !shows_receipts(self.is_channel, self.members.len()) {
            return;
        }
        let task = self.backend.read_horizons(self.conv.clone());
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |view, cx| match result {
                Ok(horizons) => {
                    view.horizons = horizons;
                    view.update_status();
                    cx.notify();
                }
                Err(e) => log::debug!("read horizons: {e}"),
            })
        })
        .detach();
    }

    /// Places Teams' status marks (after the rows or the horizons change, not per frame).
    fn update_status(&mut self) {
        let mine: Vec<&str> = self
            .rows
            .iter()
            .filter(|r| r.mine && r.expand.is_none() && matches!(r.display, Display::Html(_)))
            .map(|r| self.messages[r.msg].id.as_str())
            .collect();
        // Like Teams: only Sent above 20 members (`members` only lists named people; horizons are
        // the roster) or with read receipts off by policy or by the user.
        let receipts = self.horizons.len() <= READ_RECEIPT_MAX_MEMBERS && self.backend.policy().read_receipts;
        let horizons = if receipts { &self.horizons[..] } else { &[][..] };
        let (seen, sent) = status_marks(&mine, horizons, &self.backend.me);
        self.status = (seen.map(str::to_string), sent.map(str::to_string));
    }

    /// Teams' status mark at the right of our message: the "Sent" check or the "Seen" eye.
    fn render_status(&self, message_id: &str, cx: &App) -> Option<AnyElement> {
        let (icon, tip) = if self.status.0.as_deref() == Some(message_id) {
            let others = self.horizons.iter().filter(|h| !h.mri.ends_with(self.backend.me.as_str())).count();
            (Lucide::Eye, if others > 1 { "Seen by everyone" } else { "Seen" })
        } else if self.status.1.as_deref() == Some(message_id) {
            (Lucide::CircleCheck, "Sent")
        } else {
            return None;
        };
        Some(
            div()
                .id(SharedString::from(format!("status-{message_id}")))
                .flex_none()
                .text_color(cx.theme().primary.opacity(0.8))
                .child(Icon::new(icon).size_3p5())
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .into_any_element(),
        )
    }

    pub fn set_typing(&mut self, who: Option<String>, cx: &mut Context<Self>) {
        self.typing = who.map(|w| {
            let name = if w.is_empty() { "Someone".to_string() } else { w };
            (format!("{name} is typing…").into(), Instant::now())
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

    pub fn set_join(&mut self, join: Option<MeetingJoin>) {
        self.join = join;
    }

    pub fn set_groups(&mut self, groups: Vec<chat::Mention>, team: Option<String>) {
        (self.groups, self.team) = (groups, team);
    }

    pub fn set_channel_names(&mut self, names: Option<crate::links::ChannelNames>) {
        self.channel_names = names;
    }

    /// Shows a message translated (Teams' Translate), or its original again.
    fn toggle_translation(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.displays.2.remove(id).is_some() {
            self.set_messages(self.messages.clone());
            cx.notify();
            return;
        }
        let Some(m) = self.message(id) else { return };
        let root = m.thread_root().unwrap_or(&m.id).to_string();
        let task = self.backend.translate(self.conv.clone(), m.id.clone(), root, self.team.clone());
        let id = id.to_string();
        cx.spawn(async move |view, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            _ = view.update(cx, |view, cx| match result {
                Ok(html) => {
                    view.displays.2.insert(id, html);
                    view.set_messages(view.messages.clone());
                    cx.notify();
                }
                Err(e) => log::warn!("translate {id}: {e}"),
            });
        })
        .detach();
    }

    pub fn set_header_extra(&mut self, extra: Option<Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>>) {
        self.header_extra = extra;
    }

    pub fn set_body(&mut self, body: Option<AnyView>, cx: &mut Context<Self>) {
        self.body = body;
        cx.notify();
    }

    pub fn set_manage(&mut self, manage: Entity<crate::chat_manage::ChatManage>) {
        self.manage = Some(manage);
    }

    pub fn manage(&self) -> Option<Entity<crate::chat_manage::ChatManage>> {
        self.manage.clone()
    }

    pub fn set_title(&mut self, title: SharedString, cx: &mut Context<Self>) {
        if self.title != title {
            self.title = title;
            cx.notify();
        }
    }

    pub fn set_avatar(&mut self, avatar: Option<Rc<dyn Fn(&Window) -> AnyElement>>) {
        self.avatar = avatar;
    }

    pub fn set_subtitle(&mut self, subtitle: Option<SharedString>, cx: &mut Context<Self>) {
        if self.subtitle != subtitle {
            self.subtitle = subtitle;
            cx.notify();
        }
    }

    /// Called when content changed height (e.g. an image finished loading).
    /// Row heights changed with the zoom.
    pub fn remeasure(&self) {
        self.list.remeasure();
    }

    pub fn content_resized(&mut self, cx: &mut Context<Self>) {
        cx.notify();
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
                        let added = messages.len().saturating_sub(view.messages.len());
                        view.limit = messages.len() as u32;
                        view.messages = messages;
                        view.rebuild_rows();
                        // Channel threads reorder rows, so keep it simple there: full reset.
                        if view.is_channel {
                            view.list.reset(view.rows.len());
                        } else {
                            // Prepend without moving what the user is looking at.
                            view.list.splice(0..0, added);
                        }
                    }
                    Ok(None) => view.at_beginning = true,
                    Err(e) => view.error = Some(e.into()),
                }
                if view.jump.is_some() {
                    view.seek(cx);
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// The first load (and a jump) resets the list, which then follows the newest message.
    /// Later only the rows that changed are spliced in, so the scroll position and the
    /// measured heights of the other rows are kept.
    fn set_messages(&mut self, messages: Vec<Message>) {
        let old_messages = std::mem::replace(&mut self.messages, messages);
        let old_rows = std::mem::take(&mut self.rows);
        self.rebuild_rows();
        // Anchored means held above the end (a jump, the "Last read" line) until the user scrolls.
        let below = (self.list.max_offset_for_scrollbar().y + self.list.scroll_px_offset_for_scrollbar().y).as_f32();
        let mut at_end = self.anchor.is_none() && at_bottom(below, self.list.is_scrolled_to_end());
        // Appended live (after the opening sync): at the bottom they slide in; scrolled up,
        // they raise the "New messages" pill instead. Our own always go to the bottom, like Teams.
        if self.read_line_placed {
            let newest = old_messages.iter().filter_map(|m| m.id.parse::<i64>().ok()).max().unwrap_or(0);
            let new: Vec<&Message> = self.messages.iter().filter(|m| m.id.parse::<i64>().is_ok_and(|id| id > newest)).collect();
            if new.iter().any(|m| m.sender_mri().ends_with(&self.backend.me)) {
                at_end = true;
                self.anchor = None;
            }
            for m in new {
                if at_end {
                    log::debug!("appear: {}", m.id);
                    self.appearing.insert(m.id.clone(), None);
                } else {
                    self.new_below = true;
                }
            }
        }
        if old_rows.is_empty() || self.anchor.is_some() {
            self.list.reset(self.rows.len());
        } else {
            let (new_messages, new_rows) = (&self.messages, &self.rows);
            // The window slides when it's full: rows of messages that left it go first.
            let gone = old_rows.iter().take_while(|r| !new_messages.iter().any(|m| m.id == old_messages[r.msg].id)).count();
            if gone > 0 {
                self.list.splice(0..gone, 0);
            }
            let old_rows = &old_rows[gone..];
            let same = |i: usize, j: usize| {
                old_messages[old_rows[i].msg].id == new_messages[new_rows[j].msg].id && same_row(&old_rows[i], &new_rows[j])
            };
            let (range, count) = splice_range(old_rows.len(), new_rows.len(), same);
            if !range.is_empty() || count > 0 {
                self.list.splice(range, count);
            }
            if at_end {
                self.list.scroll_to_end();
            }
        }
        if let Some(id) = self.anchor.clone() {
            self.reveal(&id);
        }
        self.send_read_receipt();
    }

    /// Once the opening sync and our read horizon are both in: draws the "Last read" line above
    /// the first unread message and opens the chat there (when the unread don't all fit, the
    /// line ends up near the top), then lets the read receipt go.
    fn place_read_line(&mut self) {
        let Some(horizon) = self.my_horizon.filter(|_| self.synced && !self.read_line_placed) else { return };
        self.read_line_placed = true;
        self.read_line = last_read_line(&self.messages, horizon, &self.backend.me).map(str::to_string);
        log::debug!("last read: horizon {horizon}, line above {:?} of {} messages", self.read_line, self.messages.len());
        if let Some(id) = self.read_line.clone() {
            self.rebuild_rows();
            self.list.reset(self.rows.len());
            // Anchored, so a refresh right after (heights not measured yet) doesn't snap to the end.
            if self.jump.is_none() && self.anchor.is_none() && self.reveal(&id) {
                self.anchor = Some(id);
            }
        }
        self.send_read_receipt();
    }

    /// Scrolls to message `id` and tints it; `query` (from search) is marked in its text.
    /// Messages outside the cached window are looked up in the cache, then in older history.
    pub fn jump_to(&mut self, id: String, query: Option<String>, cx: &mut Context<Self>) {
        self.marked = query.filter(|q| !q.trim().is_empty()).map(|q| (id.clone(), q));
        self.highlight = None;
        self.jump = Some(Jump { id, pages: 0 });
        self.seek(cx);
        cx.notify();
    }

    fn seek(&mut self, cx: &mut Context<Self>) {
        let Some((id, pages)) = self.jump.as_ref().map(|j| (j.id.clone(), j.pages)) else { return };
        if self.loading_older {
            return; // `load_older` seeks again when its page lands
        }
        let ms = id.parse::<i64>().unwrap_or(0);
        // Cached, but older than the window: widen the window to reach it.
        let limit = self.backend.window_reaching(&self.conv, ms, self.limit);
        if limit > self.limit {
            self.limit = limit;
            self.messages = self.backend.cached_window(&self.conv, limit);
            self.rebuild_rows();
            self.list.reset(self.rows.len());
        }
        if self.reveal(&id) {
            self.jump = None;
            self.anchor = Some(id.clone());
            self.highlight = Some((id, None));
            return;
        }
        // Not cached: page back through older history, unless we're already past it.
        let past = self.messages.iter().filter_map(|m| m.id.parse::<i64>().ok()).min().is_some_and(|oldest| oldest < ms);
        if past || self.at_beginning || pages >= MAX_JUMP_PAGES {
            self.jump = None;
            self.marked = None;
            self.list.scroll_to_end();
            cx.emit(JumpMissed);
            return;
        }
        if let Some(j) = self.jump.as_mut() {
            j.pages += 1;
        }
        self.load_older(cx);
    }

    /// Scrolls so message `id` is at the top (expanding its collapsed thread); false if it isn't loaded.
    fn reveal(&mut self, id: &str) -> bool {
        let Some(m) = self.messages.iter().find(|m| m.id == id) else { return false };
        if let Some(root) = m.thread_root().filter(|r| *r != id).map(str::to_string)
            && self.is_channel
            && self.expanded.insert(root)
        {
            self.rebuild_rows();
            self.list.reset(self.rows.len());
        }
        let Some(ix) = self.rows.iter().position(|r| r.expand.is_none() && self.messages[r.msg].id == id) else { return false };
        // At the top: rows above can be tall (posts, images), so context could push it out of view.
        self.list.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(0.) });
        true
    }

    fn rebuild_rows(&mut self) {
        self.rows = if self.is_channel {
            thread_rows(&self.messages, &self.backend.me, &self.expanded, &mut self.displays)
        } else {
            chat_rows(&self.messages, &self.backend.me, &mut self.displays)
        };
        self.update_status();
        if let Some(row) = self.read_line.as_ref().and_then(|id| self.rows.iter_mut().find(|r| r.expand.is_none() && self.messages[r.msg].id == *id)) {
            row.read_line = true;
            row.show_header = true;
        }
        self.hovered = None;
    }

    /// Read receipt for the newest message from someone else (once per message).
    /// Only while the window is in front: messages that arrive while away stay unread.
    fn send_read_receipt(&mut self) {
        if !self.read_line_placed {
            return;
        }
        let Some(newest) = receipt_due(&self.messages, &self.backend.me, self.last_read.as_deref(), self.window_active) else { return };
        self.last_read = Some(newest.id.clone());
        let mut m = newest;
        m.conversation_id = self.conv.clone();
        self.backend.mark_read(m);
    }

    /// The window came to the front or went to the back; in front, catch up on the read receipt.
    pub fn set_window_active(&mut self, active: bool) {
        self.window_active = active;
        self.send_read_receipt();
    }

    /// Actions keep the message id, not its position: positions shift as new messages arrive.
    fn message(&self, id: &str) -> Option<&Message> {
        find_message(&self.messages, id)
    }

    fn act(&mut self, id: &str, action: Action, cx: &mut Context<Self>) {
        let Some(mut message) = self.message(id).cloned() else { return };
        message.conversation_id = self.conv.clone();
        let task = self.backend.act(message, action);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |view, cx| match result {
                Ok(()) => view.reload(cx),
                Err(e) => {
                    view.error = Some(e.into());
                    cx.notify();
                }
            })
        })
        .detach();
    }

    fn toggle_reaction(&mut self, id: &str, key: &str, cx: &mut Context<Self>) {
        let me = self.backend.me.clone();
        let mine = self.message(id).is_some_and(|m| m.reactions(&me).iter().any(|r| r.key == key && r.mine));
        self.act(id, Action::React { key: key.to_string(), add: !mine }, cx);
    }

    fn toggle_saved(&mut self, id: &str, cx: &mut Context<Self>) {
        let saved = self.message(id).is_some_and(|m| m.is_saved(&self.backend.me));
        self.act(id, Action::Save(!saved), cx);
    }

    fn forward(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(mut message) = self.message(id).cloned() else { return };
        message.conversation_id = self.conv.clone();
        cx.emit(ForwardMessage(message));
    }

    /// Unread from this message on; our read receipt waits for the next new message.
    fn mark_unread(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(mut message) = self.message(id).cloned() else { return };
        message.conversation_id = self.conv.clone();
        let task = self.backend.mark_unread_from(message);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |view, cx| match result {
                Ok(()) => cx.emit(MarkedUnread(view.conv.clone())),
                Err(e) => {
                    view.error = Some(format!("Could not mark as unread: {e}").into());
                    cx.notify();
                }
            })
        })
        .detach();
    }

    /// Chats' pin bar. shortcut: read on open and after our own pin/unpin, not on others'
    /// `ThreadActivity/PinnedItemsUpdate` pushes; re-open the chat to see theirs.
    fn load_pins(&mut self, cx: &mut Context<Self>) {
        if self.is_channel {
            return;
        }
        let task = self.backend.pinned(self.conv.clone());
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |view, cx| match result {
                Ok(pinned) => {
                    view.pinned = pinned;
                    cx.notify();
                }
                Err(e) => log::debug!("pinned messages: {e}"),
            })
        })
        .detach();
    }

    fn toggle_pin(&mut self, id: &str, cx: &mut Context<Self>) {
        let pin = !self.pinned.iter().any(|m| m.id == id);
        let task = self.backend.set_message_pinned(self.conv.clone(), id.to_string(), pin);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |view, cx| match result {
                Ok(()) => view.load_pins(cx),
                Err(e) => {
                    view.error = Some(format!("Could not {} the message: {e}", if pin { "pin" } else { "unpin" }).into());
                    cx.notify();
                }
            })
        })
        .detach();
    }

    /// Teams' bar over a chat's messages: the newest pinned message; a click goes to it.
    fn render_pinned_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.pinned.first()?;
        let theme = cx.theme();
        let (id, unpin_id) = (m.id.clone(), m.id.clone());
        let name = self.displays.1.iter().find(|(mri, _)| mri == m.sender_mri()).map(|(_, n)| n.clone())
            .or_else(|| m.display_name.clone())
            .unwrap_or_default();
        let preview = richtext::html_to_plain(&m.content).split_whitespace().collect::<Vec<_>>().join(" ");
        let more = (self.pinned.len() > 1).then(|| format!("{} pinned", self.pinned.len()));
        Some(
            div()
                .id("pinned-bar")
                .flex_none()
                .px(theme::PANE_KEYLINE)
                .py(SPACE_2)
                .flex()
                .items_center()
                .gap(SPACE_3)
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.background)
                .text_sm()
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover))
                .child(Icon::new(Lucide::Pin).size_4().text_color(theme.primary))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(preview)),
                )
                .children(more.map(|t| div().flex_none().text_xs().text_color(theme.muted_foreground).child(t)))
                .child(
                    Button::new("unpin")
                        .ghost()
                        .small()
                        .icon(Icon::new(Lucide::PinOff))
                        .tooltip("Unpin")
                        .on_click(cx.listener(move |view, _, _, cx| {
                            cx.stop_propagation();
                            view.toggle_pin(&unpin_id, cx);
                        })),
                )
                .on_click(cx.listener(move |view, _, _, cx| view.jump_to(id.clone(), None, cx)))
                .into_any_element(),
        )
    }

    fn edit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(message), Some(composer)) = (self.message(id).cloned(), self.composer.clone()) else { return };
        let mut message = message;
        message.conversation_id = self.conv.clone();
        composer.update(cx, |c, cx| c.start_edit(message, window, cx));
    }

    fn show_profile(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(m) = self.message(id) else { return };
        let mri = m.sender_mri().to_string();
        if !mri.starts_with("8:") {
            return; // bots and connectors have no profile
        }
        let name: SharedString = m.display_name.clone().unwrap_or_default().into();
        self.profile_card = Some(ProfileCard { mri: mri.clone(), name, profile: None });
        let task = self.backend.profile(mri.clone());
        cx.spawn(async move |this, cx| {
            let result = task.await.ok().and_then(|r| r.ok()).flatten();
            this.update(cx, |view, cx| {
                if let Some(card) = view.profile_card.as_mut().filter(|c| c.mri == mri) {
                    card.profile = result;
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn render_profile_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = self.profile_card.as_ref()?;
        let theme = cx.theme();
        let p = card.profile.as_ref();
        let line = |text: Option<String>| text.filter(|t| !t.is_empty()).map(|t| div().text_sm().text_color(theme.muted_foreground).child(t));
        let email = p.and_then(|p| p.email.clone().or_else(|| p.user_principal_name.clone()));
        let mri = card.mri.clone();
        Some(
            div()
                .absolute()
                .top(rems(4.))
                .right(rems(1.5))
                .w(rems(20.))
                .p(SPACE_4)
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(SPACE_1)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_3)
                        .child(crate::avatar::sized(crate::avatar::person(&self.backend, Some(&card.mri), &card.name), theme::AVATAR_LG))
                        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(card.name.clone())),
                )
                .children(line(p.and_then(|p| p.job_title.clone())))
                .children(line(p.and_then(|p| p.department.clone())))
                .children(email.clone().map(|e| {
                    let mailto = format!("mailto:{e}");
                    div()
                        .id("profile-email")
                        .text_sm()
                        .text_color(theme.link)
                        .cursor_pointer()
                        .child(e)
                        .on_click(move |_, _, cx| cx.open_url(&mailto))
                }))
                .when(p.is_none(), |d| d.child(div().text_xs().text_color(theme.muted_foreground).child("Loading profile…")))
                .child(
                    div()
                        .pt(SPACE_2)
                        .flex()
                        .gap(SPACE_2)
                        .child(
                            div()
                                .id("profile-chat")
                                .px(SPACE_3)
                                .py(SPACE_1)
                                .rounded(px(4.))
                                .bg(theme.primary)
                                .text_color(theme.primary_foreground)
                                .text_sm()
                                .cursor_pointer()
                                .child("Chat")
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.profile_card = None;
                                    cx.emit(OpenChatWith(mri.clone()));
                                })),
                        )
                        .child(
                            div()
                                .id("profile-close")
                                .px(SPACE_3)
                                .py(SPACE_1)
                                .rounded(px(4.))
                                .border_1()
                                .border_color(theme.border)
                                .text_sm()
                                .cursor_pointer()
                                .child("Close")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.profile_card = None;
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Chats: quote the message. Channels: reply in its thread.
    fn quote_or_reply(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_channel {
            return self.reply(id, window, cx);
        }
        let (Some(message), Some(composer)) = (self.message(id).cloned(), self.composer.clone()) else { return };
        composer.update(cx, |c, cx| c.start_quote(&message, window, cx));
    }

    fn reply(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(message), Some(composer)) = (self.message(id), self.composer.clone()) else { return };
        let root = message.thread_root().unwrap_or(&message.id).to_string();
        let author: SharedString = message.display_name.clone().unwrap_or_default().into();
        composer.update(cx, |c, cx| c.start_reply(root, author, window, cx));
    }

    fn ensure_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Composer> {
        if let Some(c) = &self.composer {
            return c.clone();
        }
        let members = self.mention_candidates();
        let placeholder = if self.is_channel { "Start a post" } else { "Type a message" };
        let (backend, conv) = (self.backend.clone(), self.conv.clone());
        let (groups, team) = (self.groups.clone(), self.team.clone());
        let composer = cx.new(|cx| {
            let mut c = Composer::new(backend, conv, members, placeholder, window, cx);
            c.set_groups(groups, team, cx);
            c
        });
        // Like Teams: sending drops the "Last read" line and goes to the newest message.
        cx.subscribe(&composer, |view, _, _: &Sent, cx| {
            view.read_line = None;
            view.anchor = None;
            view.list.scroll_to_end();
            view.reload(cx);
        })
        .detach();
        cx.subscribe_in(&composer, window, |view, _, EditLast(root), window, cx| {
            let me = view.backend.me.clone();
            let Some(id) = composer::last_editable(&view.messages, &me, view.is_channel, root.as_deref()).map(|m| m.id.clone()) else { return };
            view.edit(&id, window, cx);
            view.reveal(&id);
            cx.notify();
        })
        .detach();
        self.composer = Some(composer.clone());
        composer
    }

    /// Chat members, or (for channels) recent senders; never ourselves.
    fn mention_candidates(&self) -> Vec<(String, String)> {
        let me = &self.backend.me;
        let mut people: Vec<(String, String)> = self.members.clone();
        for m in self.messages.iter().rev() {
            let mri = m.sender_mri().to_string();
            if let Some(name) = m.display_name.clone().filter(|n| !n.is_empty())
                && mri.starts_with("8:")
                && !people.iter().any(|(p, _)| *p == mri)
            {
                people.push((mri, name));
            }
        }
        people.retain(|(mri, _)| !mri.ends_with(me.as_str()));
        people
    }

    /// A known name for `mri`: chat members, then senders in this conversation.
    fn person_name(&self, mri: &str) -> Option<String> {
        let mri = mri.trim_start_matches("8:orgid:");
        let named = |m: &str| m.trim_start_matches("8:orgid:") == mri;
        self.members.iter().find(|(m, _)| named(m)).map(|(_, n)| n.clone()).or_else(|| {
            self.messages.iter().find(|m| named(m.sender_mri())).and_then(|m| m.display_name.clone()).filter(|n| !n.is_empty())
        })
    }

    fn render_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Thread cards draw their dividers inside the card (`card_frame`).
        let day = self.rows.get(ix).filter(|r| r.card.is_none()).and_then(|r| r.day.clone());
        let read_line = self.rows.get(ix).is_some_and(|r| r.read_line);
        let id = self.rows.get(ix).map(|r| self.messages[r.msg].id.clone());
        let row = self.render_message_row(ix, window, cx);
        let entrance = match id.and_then(|id| self.appearing.get_mut(&id).map(|at| (id, at))) {
            Some((id, at)) => {
                let elapsed = at.get_or_insert_with(Instant::now).elapsed();
                let entrance = appear(elapsed, Animations::on(cx), crate::platform::reduce_motion());
                if entrance.is_some() {
                    window.request_animation_frame();
                } else {
                    self.appearing.remove(&id);
                }
                entrance
            }
            None => None,
        };
        if day.is_none() && !read_line && entrance.is_none() {
            return row;
        }
        // Date dividers are muted; the "Last read" line is in the accent, like Teams.
        let divider = |label: SharedString, line: Hsla, text: Hsla, bold: bool| {
            let rule = || div().flex_1().h(px(1.)).bg(line);
            div()
                .px(theme::PANE_KEYLINE)
                .pt(SPACE_4)
                .flex()
                .items_center()
                .gap(SPACE_4)
                .text_sm()
                .text_color(text)
                .when(bold, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(rule())
                .child(label)
                .child(rule())
        };
        let theme = cx.theme();
        let (border, muted, accent) = (theme.border, theme.muted_foreground, theme.primary);
        div()
            .w_full()
            .children(day.map(|day| divider(day, border, muted, false)))
            .children(read_line.then(|| divider("Last read".into(), accent, accent, true)))
            .child(row)
            .when_some(entrance, |d, (rise, opacity)| d.relative().top(px(rise)).opacity(opacity))
            .into_any_element()
    }

    fn render_message_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix) else { return div().into_any_element() };
        if let Some((root, label)) = row.expand.clone() {
            let card = row.card;
            let theme = cx.theme();
            let link = div()
                .px(px(CARD_PADDING))
                .pt(SPACE_3)
                .child(
                    div()
                        .id(SharedString::from(format!("expand-{root}")))
                        .text_sm()
                        .text_color(theme.primary)
                        .cursor_pointer()
                        .hover(|d| d.underline())
                        .child(label)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.expanded.insert(root.clone());
                            view.rebuild_rows();
                            view.list.reset(view.rows.len());
                            cx.notify();
                        })),
                )
                .into_any_element();
            return self.card_frame(link, card, None, None, cx);
        }
        let deleted = matches!(row.display, Display::Deleted);
        let receipt = if row.mine && !self.is_channel { self.render_status(&self.messages[row.msg].id, cx) } else { None };
        let thumbnails = self
            .rows
            .get(ix)
            .map(|r| (self.messages[r.msg].id.clone(), r.images.clone()))
            .and_then(|(msg, images)| self.render_thumbnails(&msg, &images, cx));
        let Some(row) = self.rows.get(ix) else { return div().into_any_element() };
        let Some(message) = self.messages.get(row.msg) else { return div().into_any_element() };
        let id: SharedString = message.id.clone().into();
        let (view, mine, can_act) = (cx.entity().downgrade(), row.mine, !deleted && !matches!(row.display, Display::Notice(_)));
        let translated = self.displays.2.contains_key(&message.id);
        let translate = if translated {
            Some("See original")
        } else if !mine && self.backend.policy().translation && funstuff::foreign_language(&message.properties, "en").is_some() {
            Some("Translate")
        } else {
            None
        };
        let state = MenuState {
            mine,
            chat: !self.is_channel,
            saved: message.is_saved(&self.backend.me),
            pinned: self.pinned.iter().any(|p| p.id == message.id),
            translate,
        };
        // A card message's content is only "Card - access it on …": copy the card's text.
        let plain = match row.app_cards.first() {
            Some(card) if message.message_type == "RichText/Media_Card" => cards::plain_text(card),
            _ => richtext::html_to_plain(&message.content),
        };
        // The hover bar stays up while its picker or menu is open (the pointer is over those).
        let bar_open = self.emoji_picker.as_ref().is_some_and(|(m, _)| *m == message.id) || self.bar_menu.as_ref() == Some(&message.id);
        let root = message.thread_root().unwrap_or(&message.id);
        let link = crate::links::message(&self.conv, &message.id, root, self.channel_names.as_ref(), &self.backend.tenant);
        let toolbar = (can_act && (self.hovered == Some(ix) || bar_open))
            .then(|| self.render_toolbar(id.clone(), message_menu(view.clone(), id.clone(), plain.clone(), link.clone(), state), cx).into_any_element());
        let palette = theme::palette(cx);
        let theme = cx.theme();
        let card = row.card;
        // Teams layout (chats): everyone on the left without bubbles.
        let teams = card.is_none() && MessageLayout::current(cx) == MessageLayout::Teams;
        // Vertical rhythm: every chat row has `SPACE_1` above and below its content (the hover
        // fill's edges), a new sender's group `SPACE_4` more above, reactions or not. Card rows
        // keep their own spacing inside the card.
        let (gap, pad_top, pad_bottom) = match (card.is_some(), row.show_header) {
            (true, true) => (gpui::rems(0.), SPACE_3, gpui::rems(0.)),
            (true, false) => (gpui::rems(0.), SPACE_HALF, gpui::rems(0.)),
            (false, true) => (SPACE_4, SPACE_1, SPACE_1),
            (false, false) => (gpui::rems(0.), SPACE_1, SPACE_1),
        };
        let indent = if row.thread_reply { px(REPLY_INDENT) } else { px(0.) };
        let side: gpui::DefiniteLength = if card.is_some() { px(CARD_PADDING).into() } else { theme::PANE_KEYLINE.into() };

        let body = match &row.display {
            // Like Teams: system lines sit left, an icon in the avatar column, then the time (calls and
            // recordings; membership lines have none) and the text.
            Display::Notice(text) if card.is_none() => {
                let time = notice_icon(&message.message_type).is_none().then(|| div().flex_none().child(row.time.clone()));
                return div()
                    .w_full()
                    .px(side)
                    .pt(SPACE_2)
                    .flex()
                    .items_center()
                    .gap(SPACE_3)
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(div().w(rems(theme::AVATAR_MD)).flex_none().flex().justify_center().child(notice_icon_for(&message.message_type).size_5()))
                    .children(time)
                    .child(text.clone())
                    .into_any_element();
            }
            Display::Notice(text) => {
                let notice = div()
                    .w_full()
                    .pt(SPACE_2)
                    .pb(SPACE_1)
                    .flex()
                    .justify_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("{text} · {}", row.time))
                    .into_any_element();
                return self.card_frame(notice, card, row.day.clone(), None, cx);
            }
            Display::Deleted => div()
                .italic()
                .text_color(theme.muted_foreground)
                .child("This message has been deleted.")
                .into_any_element(),
            // Only image attachments: the thumbnails are the body.
            Display::Html(html) if html.is_empty() => div().into_any_element(),
            Display::Html(html) => {
                let images = self.backend.images();
                let (view, tenant) = (cx.entity().downgrade(), self.backend.tenant.clone());
                let (id, html) = match &self.marked {
                    Some((id, query)) if *id == message.id => (format!("{id}-marked"), crate::search::mark_terms(html, query, palette.mark)),
                    _ => (message.id.clone(), html.clone()),
                };
                let fg = theme.foreground;
                let text_view = |key: String, html: String| {
                    let (images, view, tenant, msg) = (images.clone(), view.clone(), tenant.clone(), message.id.clone());
                    TextView::html(ElementId::Name(key.into()), html)
                        .text_size(rems(theme::TEXT_BODY))
                        // Like Teams: paragraphs and lists sit line to line (its blank `<p>`s make the gaps).
                        .line_height(relative(1.43))
                        .style(TextViewStyle { paragraph_gap: gpui::rems(0.), ..Default::default() })
                        // Teams' bullets are body-coloured; the default muted ones read faint.
                        .list_style(gpui::StyleRefinement::default().text_color(fg))
                        .selectable(true)
                        .image_source(move |uri| images.resolve(uri))
                        .on_link_click(move |url, _, window, cx| {
                            // An inline image opens the viewer, a Teams meeting link the pre-join screen, other
                            // Teams deep links the shell (in-app when it can), anything else the browser.
                            if let Some(src) = url.strip_prefix("image:") {
                                let full = src.strip_suffix("/views/imgo").map_or(src.to_string(), |o| format!("{o}/views/imgpsh_fullsize"));
                                view.update(cx, |v, cx| v.open_image(msg.clone(), full, window, cx)).ok();
                            } else if let Some(meeting) = teams_core::calling::meeting_from_join_url(url, &tenant) {
                                let source = "meeting link in a message".to_string();
                                view.update(cx, |_, cx| cx.emit(JoinMeeting { meeting, title: "Teams meeting".into(), source })).ok();
                            } else if crate::links::target(url).is_some() {
                                view.update(cx, |_, cx| cx.emit(OpenLink(url.to_string()))).ok();
                            } else if richtext::is_safe_link(url) {
                                cx.open_url(url);
                            }
                        })
                        .into_any_element()
                };
                // Quoted replies and code blocks are drawn here, like Teams; the rest is HTML,
                // split views of it following on with no gap.
                let mut prev_html = false;
                let parts = richtext::blocks(&html).into_iter().enumerate().map(|(i, block)| {
                    let html_block = matches!(block, Block::Html(_) | Block::Numbered { .. });
                    let gap = if i > 0 && !(html_block && prev_html) { px(6.) } else { px(0.) };
                    prev_html = html_block;
                    let part = match block {
                        Block::Html(html) => text_view(if i == 0 { id.clone() } else { format!("{id}-{i}") }, html),
                        Block::Quote { mri, name, time_ms, text } => {
                            let name = self.person_name(&mri).unwrap_or(name);
                            render_quote(name, time_ms, text, cx)
                        }
                        Block::Code { language, lines } => render_code(format!("{id}-code-{i}"), language, lines, cx),
                        // The number hangs in a column like the HTML view's own list markers.
                        Block::Numbered { number, html } => div()
                            .flex()
                            .child(
                                div()
                                    .flex_none()
                                    .min_w(rems(1.4))
                                    .pr(rems(0.42))
                                    .text_size(rems(theme::TEXT_BODY))
                                    .line_height(relative(1.43))
                                    .text_right()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("{number}.")),
                            )
                            .child(div().flex_1().min_w_0().child(text_view(format!("{id}-{i}"), html)))
                            .into_any_element(),
                    };
                    div().pt(gap).child(part)
                });
                div().flex().flex_col().children(parts.collect::<Vec<_>>()).into_any_element()
            }
        };

        // "Edited" goes next to the time in the header, like Teams; above the text when there is none.
        let edited = (row.edited && !row.show_header).then(|| div().text_xs().text_color(theme.muted_foreground).child("Edited"));
        let tint = match &mut self.highlight {
            Some((id, at)) if *id == message.id => highlight_alpha(at.get_or_insert_with(Instant::now).elapsed()),
            _ => None,
        };
        if tint.is_some() {
            window.request_animation_frame();
        } else if self.highlight.as_ref().is_some_and(|(id, _)| *id == message.id) {
            // The fade is over: drop the search marks with it (Boss asked for them to clear).
            self.highlight = None;
            self.marked = None;
            window.request_animation_frame(); // this frame still drew the marks
        }
        // In a card, messages sit on the card itself (no bubble), ours like everyone else's.
        let bubble_bg = if card.is_some() {
            palette.card
        } else if row.mine {
            palette.own_bubble
        } else {
            palette.other_bubble
        };
        let (bubble_bar, row_bar) = if teams { (None, toolbar) } else { (toolbar, None) };
        let bubble = div()
            .relative()
            .when(!teams, |d| {
                // Messages-like bubbles: 16 px corners, 12 × 8 px insets.
                d.when(card.is_none(), |d| d.max_w(rems(42.)).px(SPACE_3).py(SPACE_2).rounded(px(16.)))
                    // Card width, so the hover bar sits at the card's top-right like Teams.
                    .when(card.is_some(), |d| d.w_full().py(SPACE_HALF).rounded(px(6.)))
                    .bg(tint.map_or(bubble_bg, |a| bubble_bg.blend(theme.primary.opacity(a))))
            })
            .when(teams, |d| d.w_full())
            .children(edited)
            .child(body)
            .when(translated, |d| {
                let id = message.id.clone();
                d.child(
                    div()
                        .flex()
                        .gap(SPACE_1)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Translated ·")
                        .child(
                            div()
                                .id(SharedString::from(format!("original-{id}")))
                                .text_color(theme.primary)
                                .cursor_pointer()
                                .child("See original")
                                .on_click(cx.listener(move |v, _, _, cx| v.toggle_translation(&id, cx))),
                        ),
                )
            })
            .children(thumbnails)
            .children(crate::cards::render(&message.id, &row.app_cards, &self.backend.images(), cx))
            // Bubbles: the bar floats over the bubble's top-right corner (Messages' tapbacks).
            .children(bubble_bar.map(|bar| div().absolute().top(-SPACE_8).right(SPACE_2).child(bar)));
        let bubble = if !can_act {
            bubble.into_any_element()
        } else {
            bubble.context_menu(message_menu(view.clone(), id.clone(), plain, link, state)).into_any_element()
        };

        let reactions = (!row.reactions.is_empty()).then(|| {
            let picking = teams && self.reacting.as_deref() == Some(message.id.as_str());
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(SPACE_1)
                .when(teams, |d| d.pt(SPACE_2).gap(SPACE_2))
                .children(row.reactions.iter().map(|r| {
                    let key = r.key.clone();
                    let emoji = reaction_emoji(&r.key);
                    div()
                        .id(SharedString::from(format!("rx-{}-{}", message.id, r.key)))
                        .px(SPACE_2)
                        .rounded(px(10.))
                        .border_1()
                        .border_color(if r.mine { theme.primary } else { theme.border })
                        .bg(theme.background)
                        .cursor_pointer()
                        .when(!teams, |d| d.text_xs().child(format!("{emoji} {}", r.count)))
                        // Like Teams: emoji-sized pills (24 pt), the count only when someone else joined in.
                        .when(teams, |d| {
                            d.h(SPACE_6)
                                .flex()
                                .items_center()
                                .rounded_full()
                                .text_sm()
                                .when(r.mine, |d| d.bg(theme.primary.opacity(0.12)))
                                .child(if r.count > 1 { format!("{emoji} {}", r.count) } else { emoji })
                        })
                        .on_click(cx.listener({
                            let id = id.clone();
                            move |view, _, _, cx| view.toggle_reaction(&id, &key, cx)
                        }))
                }))
                .when(teams, |d| {
                    let toggle = id.clone();
                    d.child(
                        div()
                            .id(SharedString::from(format!("rx-add-{}", message.id)))
                            .size(SPACE_6)
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .text_color(theme.muted_foreground)
                            .cursor_pointer()
                            .hover(|d| d.bg(theme.list_hover))
                            .tooltip(|window, cx| Tooltip::new("Add reaction").build(window, cx))
                            .child(Icon::new(IconName::Plus).size_4())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.reacting = (view.reacting.as_deref() != Some(&*toggle)).then(|| toggle.to_string());
                                cx.notify();
                            })),
                    )
                    .when(picking, |d| {
                        d.children(QUICK_REACTIONS.iter().map(|&(key, emoji)| {
                            let id = id.clone();
                            div()
                                .id(SharedString::from(format!("rx-pick-{key}")))
                                .px(SPACE_1)
                                .rounded(px(4.))
                                .text_base()
                                .cursor_pointer()
                                .hover(|d| d.bg(theme.list_hover))
                                .child(emoji)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.reacting = None;
                                    view.toggle_reaction(&id, key, cx);
                                }))
                        }))
                    })
                })
        });
        // The thread's "Reply" sits at the bottom of its card (any message there replies to its post).
        let reply_to = card.filter(|c| c.bottom).map(|_| id.clone());

        let row_el = div()
            .id(SharedString::from(format!("row-{}", message.id)))
            .relative()
            .w_full()
            .when(teams && self.hovered == Some(ix), |d| d.bg(theme.list_hover))
            .when_some(tint, |d, a| d.bg(theme.primary.opacity(a)))
            .pt(pad_top)
            .pb(pad_bottom)
            .pr(side)
            .pl(if card.is_some() { (px(CARD_PADDING) + indent).into() } else { side })
            .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                if *hovered {
                    view.hovered = Some(ix);
                } else if view.hovered == Some(ix) {
                    view.hovered = None;
                }
                cx.notify();
            }));

        if row.mine && card.is_none() && !teams {
            return row_el
                .flex()
                .flex_col()
                .items_end()
                .gap(SPACE_1)
                .when(row.show_header, |d| {
                    let time = if row.edited { format!("{} · Edited", row.time) } else { row.time.to_string() };
                    d.child(div().text_xs().text_color(theme.muted_foreground).child(time))
                })
                .child(bubble)
                .children(reactions)
                .children(receipt)
                .map(|row| div().pt(gap).child(row))
                .into_any_element();
        }

        // Thread cards: a full-size avatar on the post, smaller ones on replies (as in Teams).
        let avatar = if card.is_some() && !row.thread_root { theme::AVATAR_SM } else { theme::AVATAR_MD };
        let avatar_col = div()
            .id(SharedString::from(format!("avatar-{}", message.id)))
            .w(rems(avatar))
            .flex_none()
            .when(teams, |d| d.pt(SPACE_1))
            .cursor_pointer()
            .when(row.show_header, |d| {
                d.child(crate::avatar::sized(crate::avatar::person(&self.backend, Some(&row.sender_mri), &row.sender), avatar))
            })
            .on_click(cx.listener({
                let id = id.clone();
                move |view, _, _, cx| view.show_profile(&id, cx)
            }));
        let header = row.show_header.then(|| {
            div()
                .flex()
                .gap(SPACE_2)
                // An 18 px line puts the name's cap height 4 px down: the avatar's `SPACE_1` top.
                .when(teams, |d| d.items_baseline().text_sm().line_height(rems(18. / 15.)))
                .when(!teams, |d| d.text_xs())
                .child(
                    div()
                        .id(SharedString::from(format!("sender-{}", message.id)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(|d| d.underline())
                        .child(row.sender.clone())
                        .on_click(cx.listener(move |view, _, _, cx| view.show_profile(&id, cx))),
                )
                .child(div().when(teams, |d| d.text_xs()).text_color(theme.muted_foreground).child(row.time.clone()))
                .when(row.edited, |d| d.child(div().when(teams, |d| d.text_xs()).text_color(theme.muted_foreground).child("Edited")))
        });
        let row_el = row_el
            .flex()
            .gap(SPACE_2)
            .when(card.is_some_and(|c| c.bottom), |d| d.pb(SPACE_2))
            .child(avatar_col)
            .when(teams, |d| d.gap(SPACE_3))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .when(!teams, |d| d.gap(SPACE_1))
                    .when(teams || card.is_some(), |d| d.flex_1())
                    .min_w_0()
                    .children(header)
                    .child(bubble)
                    .children(reactions),
            )
            // Teams: the status mark at the row's right edge, level with its last line.
            .children(receipt.map(|r| div().flex_none().self_end().pb(SPACE_1).child(r)))
            // Teams: the bar pinned to the row's top-right, over its top edge, on the content's
            // trailing edge. Last child, so it paints over the row's content (a code block's box).
            .children(row_bar.map(|bar| div().absolute().top(-SPACE_4).right(side).child(bar)))
            .map(|row| div().pt(gap).child(row))
            .into_any_element();
        let day = self.rows.get(ix).and_then(|r| r.day.clone());
        self.card_frame(row_el, card, day, reply_to, cx)
    }

    /// Draws `content`'s slice of its thread card: sides always, top or bottom edge and
    /// corners at the ends, a divider under the post, a date divider on a new day (opened
    /// threads), and Teams' "Reply in thread" footer (our avatar) at the bottom.
    fn card_frame(
        &self,
        content: AnyElement,
        card: Option<CardPart>,
        day: Option<SharedString>,
        reply_to: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(card) = card else { return content };
        let palette = theme::palette(cx);
        let muted = cx.theme().muted_foreground;
        let radius = px(8.);
        let day = day.map(|day| {
            let rule = || div().flex_1().h(px(1.)).bg(palette.card_border);
            div().px(px(CARD_PADDING)).pt(SPACE_3).flex().items_center().gap(SPACE_4).text_xs().text_color(muted).child(rule()).child(day).child(rule())
        });
        let footer = reply_to.map(|id| {
            div()
                .id(SharedString::from(format!("reply-{id}")))
                .border_t_1()
                .border_color(palette.card_border)
                .px(px(CARD_PADDING))
                .py(SPACE_3)
                .flex()
                .items_center()
                .gap(SPACE_3)
                .text_sm()
                .text_color(muted)
                .cursor_pointer()
                .hover(|d| d.text_color(cx.theme().foreground))
                .child(
                    crate::avatar::sized(
                        crate::avatar::person(&self.backend, Some(&format!("8:orgid:{}", self.backend.me)), &self.backend.my_name),
                        theme::AVATAR_SM),
                )
                .child("Reply in thread")
                .on_click(cx.listener(move |view, _, window, cx| view.reply(&id, window, cx)))
        });
        // Padding, not margins, around the card: the list measures rows without their margins.
        div()
            .px(theme::PANE_KEYLINE)
            .when(card.top, |d| d.pt(SPACE_4))
            .child(
                div()
                    .bg(palette.card)
                    .border_x_1()
                    .border_color(palette.card_border)
                    .when(card.top, |d| d.border_t_1().rounded_t(radius))
                    .when(card.bottom, |d| d.border_b_1().rounded_b(radius))
                    .child(div().when(card.divider, |d| d.border_t_1().border_color(palette.card_border)).children(day).child(content))
                    .children(footer),
            )
            .into_any_element()
    }

    /// Image attachments as a row of thumbnails (wrapping); a click opens the full image.
    fn render_thumbnails(&self, msg: &str, images: &[ImagePreview], cx: &mut Context<Self>) -> Option<AnyElement> {
        if images.is_empty() {
            return None;
        }
        let border = cx.theme().border;
        let cache = self.backend.images();
        let thumbs = images.iter().enumerate().map(|(i, image)| {
            let (w, h) = thumbnail_size(image.width, image.height);
            let (msg, full) = (msg.to_string(), image.full_url.clone());
            let key = image.thumb_url.clone();
            let overlay = [&self.image_hover, &self.image_menu]
                .iter()
                .any(|k| k.as_deref() == Some(key.as_str()))
                .then(|| self.render_image_actions(i, image, cx));
            div()
                .id(SharedString::from(format!("thumb-{i}-{}", image.thumb_url)))
                .relative()
                .w(px(w))
                .h(px(h))
                .rounded(px(4.))
                .overflow_hidden()
                .border_1()
                .border_color(border)
                .cursor_pointer()
                .child(img(cache.resolve(&image.thumb_url)).size_full())
                .children(overlay)
                .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                    if *hovered {
                        view.image_hover = Some(key.clone());
                    } else if view.image_hover.as_deref() == Some(key.as_str()) {
                        view.image_hover = None;
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(move |view, _, window, cx| view.open_image(msg.clone(), full.clone(), window, cx)))
        });
        Some(div().pt(SPACE_1).flex().flex_wrap().gap(SPACE_2).children(thumbs).into_any_element())
    }

    /// Overlay at an inline image's top-right, like Teams: Share and a "…" menu.
    /// Share (forward) and Favorite aren't in our captures yet, so they are disabled.
    fn render_image_actions(&self, i: usize, image: &ImagePreview, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let view = cx.entity().downgrade();
        let key = image.thumb_url.clone();
        let (file_url, full_url, name) = (image.file_url.clone(), image.full_url.clone(), image.name.clone());
        div()
            .id(("image-actions", i))
            .absolute()
            .top_1()
            .right_1()
            .flex()
            .items_center()
            .gap(SPACE_1)
            .p(SPACE_HALF)
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_sm()
            .child(
                div()
                    .id(("image-share", i))
                    .p(SPACE_1)
                    .text_color(theme.muted_foreground)
                    .opacity(0.5)
                    .child(Icon::new(Lucide::Share).size_4())
                    .tooltip(|window, cx| Tooltip::new("Share: needs a capture").build(window, cx)),
            )
            .child(
                Button::new(("image-more", i))
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .dropdown_menu_with_anchor(gpui::Anchor::TopRight, move |menu, _, _| {
                        let (v1, v2, u1, u2, u3, name) =
                            (view.clone(), view.clone(), file_url.clone(), full_url.clone(), file_url.clone(), name.clone());
                        // Kept for when Share and Favorite are captured: disabled, with the reason on hover.
                        let needs_capture = |label: &'static str, icon: Lucide| {
                            PopupMenuItem::element(move |_, _| {
                                div()
                                    .id(label)
                                    .child(label)
                                    .tooltip(|window, cx| Tooltip::new("Needs a capture").build(window, cx))
                            })
                            .icon(icon)
                            .disabled(true)
                        };
                        menu.item(PopupMenuItem::new("Open in browser").icon(Lucide::Globe).on_click(move |_, _, cx| {
                            if richtext::is_safe_link(&u1) {
                                cx.open_url(&u1);
                            }
                        }))
                            .item(PopupMenuItem::new("Download").icon(Lucide::Download).on_click(move |_, _, cx| {
                                if let Some(v) = v1.upgrade() {
                                    v.update(cx, |v, cx| v.download_image(u2.clone(), name.clone(), cx));
                                }
                            }))
                            .item(needs_capture("Share", Lucide::Share))
                            .item(PopupMenuItem::new("Copy link").icon(Lucide::Link).on_click(move |_, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(u3.clone()));
                                if let Some(v) = v2.upgrade() {
                                    v.update(cx, |v, cx| v.set_notice("Link copied".into(), cx));
                                }
                            }))
                            .item(needs_capture("Favorite", Lucide::Star))
                    })
                    .on_open_change(cx.listener(move |view, open: &bool, _, cx| {
                        view.image_menu = open.then(|| key.clone());
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// The conversation's image attachments in display order: (row, image).
    fn gallery(&self) -> Vec<(usize, &ImagePreview)> {
        self.rows.iter().enumerate().flat_map(|(ix, r)| r.images.iter().map(move |i| (ix, i))).collect()
    }

    fn open_image(&mut self, msg: String, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.show_in_viewer(Some(Viewer { msg, url, zoom: 1. }), window, cx);
        window.focus(&self.viewer_focus, cx);
        // Again after this click: an inline image's text view takes focus for its selection once the click ends.
        cx.defer_in(window, |view, window, cx| window.focus(&view.viewer_focus, cx));
        cx.notify();
    }

    /// Sets the viewer's image; the one it showed (every zoom's decode) leaves memory and the GPU.
    fn show_in_viewer(&mut self, viewer: Option<Viewer>, window: &mut Window, cx: &mut Context<Self>) {
        log::debug!("viewer: {:?}", viewer.as_ref().map(|v| &v.url));
        self.viewer = viewer;
        self.keep_viewer_images(window, cx);
    }

    /// The viewer keeps only its image and the ones ‹ › step to (decoded ahead, for instant steps);
    /// everything else it decoded leaves memory and the GPU, all of it once it closes.
    fn keep_viewer_images(&self, window: &mut Window, cx: &mut App) {
        let cache = self.backend.images();
        let keep = self.viewer_ring(window);
        for (url, max) in keep.iter().skip(1).take_while(|(_, max)| *max != STRIP_PX) {
            cache.resolve_view(url, *max); // starts the neighbour's download and decode
        }
        let keep: Vec<(&str, u32)> = keep.iter().map(|(url, max)| (url.as_str(), *max)).collect();
        cache.keep_viewer(&keep).into_iter().for_each(|img| cx.drop_image(img, Some(window)));
    }

    /// The viewer's image, then its gallery neighbours, each with the size to decode it at, then
    /// the strip's thumbnails.
    fn viewer_ring(&self, window: &Window) -> Vec<(String, u32)> {
        let Some(viewer) = &self.viewer else { return Vec::new() };
        let strip = self.gallery().into_iter().map(|(_, i)| (i.thumb_url.clone(), STRIP_PX));
        let max = viewer_px(window, viewer.zoom);
        let gallery = self.gallery();
        let current = gallery.iter().position(|(ix, i)| self.messages[self.rows[*ix].msg].id == viewer.msg && i.full_url == viewer.url);
        let len = gallery.len();
        let neighbours = current.into_iter().flat_map(|c| [-1, 1].into_iter().filter_map(move |d| step(c, len, d)));
        let ring = std::iter::once(viewer.url.clone()).chain(neighbours.map(|n| gallery[n].1.full_url.clone())).map(|url| (url, max));
        ring.chain(strip).collect()
    }

    fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_in_viewer(None, window, cx);
        if let Some(composer) = &self.composer {
            composer.update(cx, |c, cx| c.focus(window, cx));
        }
        cx.notify();
    }

    /// Moves the viewer `delta` images through the conversation's images.
    fn step_image(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &self.viewer else { return };
        let gallery = self.gallery();
        let current = gallery.iter().position(|(ix, i)| self.messages[self.rows[*ix].msg].id == viewer.msg && i.full_url == viewer.url);
        let Some((ix, image)) = current.and_then(|c| step(c, gallery.len(), delta)).map(|n| gallery[n]) else { return };
        let next = Viewer { msg: self.messages[self.rows[ix].msg].id.clone(), url: image.full_url.clone(), zoom: 1. };
        self.show_in_viewer(Some(next), window, cx);
        cx.notify();
    }

    fn zoom(&mut self, zoom_in: bool, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.viewer {
            let zoom = if zoom_in { viewer.zoom * ZOOM_STEP } else { viewer.zoom / ZOOM_STEP };
            viewer.zoom = zoom.clamp(ZOOM_LIMITS.0, ZOOM_LIMITS.1);
            cx.notify();
        }
    }

    /// Puts an image attachment's original on the clipboard.
    fn copy_image(&mut self, url: String, cx: &mut Context<Self>) {
        let task = self.backend.fetch_image(url);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |view, cx| match result {
                Ok(image) => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
                    view.set_notice("Image copied".into(), cx);
                }
                Err(e) => view.set_notice(format!("Couldn't copy the image: {e}").into(), cx),
            })
        })
        .detach();
    }

    /// Saves an image attachment's original to ~/Downloads.
    fn download_image(&mut self, url: String, name: String, cx: &mut Context<Self>) {
        let task = self.backend.save_image(url, name);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |view, cx| match result {
                Ok(path) => view.set_notice(format!("Saved to {}", path.display()).into(), cx),
                Err(e) => view.set_notice(format!("Couldn't download the image: {e}").into(), cx),
            })
        })
        .detach();
    }

    /// Teams' "Copy link": the URL as text and a "Sender: preview" anchor as HTML (pasted in
    /// Teams or Parley it shows as that text), then a toast.
    fn copy_link(&mut self, id: &str, link: String, cx: &mut Context<Self>) {
        let channel = self.channel_names.as_ref().map(|c| c.channel.as_str());
        let label = self.message(id).and_then(|m| crate::links::message_label(m, channel));
        let rich = label.is_some_and(|l| crate::platform::copy_rich(&link, &crate::links::clipboard_html(&link, &l)));
        if !rich {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(link));
        }
        let toast: SharedString = "Copied to clipboard".into();
        self.toast = Some(toast.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_TIMEOUT).await;
            let _ = this.update(cx, |view, cx| {
                if view.toast.as_ref() == Some(&toast) {
                    view.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn set_notice(&mut self, notice: SharedString, cx: &mut Context<Self>) {
        self.notice = Some(notice.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_TIMEOUT).await;
            let _ = this.update(cx, |view, cx| {
                if view.notice.as_ref() == Some(&notice) {
                    view.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The full-size image over the conversation, like Teams: a header (sender, file, time,
    /// Show message, zoom, download), ‹ › through the conversation's images and a strip of them.
    fn render_viewer(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let viewer = self.viewer.as_ref()?;
        let gallery = self.gallery();
        let current = gallery.iter().position(|(ix, i)| self.messages[self.rows[*ix].msg].id == viewer.msg && i.full_url == viewer.url);
        let (row, name) = match current.map(|c| gallery[c]) {
            Some((ix, image)) => (self.rows.get(ix), image.name.clone()),
            None => (None, String::new()),
        };
        let cache = self.backend.images();
        let (url, msg, zoom) = (viewer.url.clone(), viewer.msg.clone(), viewer.zoom);
        let accent = cx.theme().primary;
        let button = |id: &'static str, icon: Icon| {
            div().id(id).p(SPACE_2).rounded(px(4.)).cursor_pointer().hover(|d| d.bg(gpui::white().opacity(0.1))).child(icon.size_5())
        };
        let header = div()
            .h(rems(4.))
            .flex_none()
            .px(SPACE_4)
            .flex()
            .items_center()
            .gap(SPACE_3)
            .bg(rgb(0x1f1f1f))
            .child(button("viewer-back", Icon::new(IconName::ArrowLeft)).on_click(cx.listener(|view, _, window, cx| view.close_viewer(window, cx))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().font_weight(FontWeight::SEMIBOLD).truncate().children(row.map(|r| r.sender.clone())))
                    .child(
                        div()
                            .flex()
                            .gap(SPACE_2)
                            .text_sm()
                            .text_color(gpui::white().opacity(0.8))
                            .child(div().min_w_0().truncate().child(name.clone()))
                            .children(row.map(|r| div().flex_none().child(format!("| {} |", r.time))))
                            .child(
                                div()
                                    .id("viewer-show-message")
                                    .flex_none()
                                    .text_color(accent)
                                    .cursor_pointer()
                                    .child("Show message")
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.close_viewer(window, cx);
                                        view.jump_to(msg.clone(), None, cx);
                                    })),
                            ),
                    ),
            )
            .child(button("viewer-zoom-out", Icon::new(Lucide::ZoomOut)).on_click(cx.listener(|view, _, _, cx| view.zoom(false, cx))))
            .child(button("viewer-zoom-in", Icon::new(Lucide::ZoomIn)).on_click(cx.listener(|view, _, _, cx| view.zoom(true, cx))))
            .child(div().w(px(1.)).h(rems(1.5)).bg(gpui::white().opacity(0.3)))
            .child(button("viewer-download", Icon::new(Lucide::Download)).on_click(cx.listener({
                let (url, name) = (url.clone(), name.clone());
                move |view, _, _, cx| view.download_image(url.clone(), name.clone(), cx)
            })));

        let view = cx.entity().downgrade();
        let image = div()
            .id("viewer-scroll")
            .size_full()
            .overflow_scroll()
            .flex()
            .child(
                // Auto margins center the image, and keep all of it scrollable once zoomed past the pane.
                div()
                    .id("viewer-image")
                    .flex_none()
                    .m_auto()
                    .w(relative(zoom))
                    .h(relative(zoom))
                    .child(img(cache.resolve_view(&url, viewer_px(window, zoom))).size_full().object_fit(gpui::ObjectFit::Contain))
                    .context_menu(move |menu, _window, _cx| {
                        let (v1, v2, u1, u2, name) = (view.clone(), view.clone(), url.clone(), url.clone(), name.clone());
                        menu.item(PopupMenuItem::new("Copy image").on_click(move |_, _, cx| {
                            if let Some(v) = v1.upgrade() {
                                v.update(cx, |v, cx| v.copy_image(u1.clone(), cx));
                            }
                        }))
                        .item(PopupMenuItem::new("Download").on_click(move |_, _, cx| {
                            if let Some(v) = v2.upgrade() {
                                v.update(cx, |v, cx| v.download_image(u2.clone(), name.clone(), cx));
                            }
                        }))
                    }),
            );
        let arrow = |id: &'static str, icon: IconName, delta: isize| {
            current.and_then(|c| step(c, gallery.len(), delta)).map(|_| {
                div()
                    .id(id)
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .when(delta < 0, |d| d.left_2())
                    .when(delta > 0, |d| d.right_2())
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .p(SPACE_2)
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|d| d.bg(gpui::white().opacity(0.1)))
                            .child(Icon::new(icon).size_8()),
                    )
                    .on_click(cx.listener(move |view, _, window, cx| view.step_image(delta, window, cx)))
            })
        };
        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .px(rems(4.))
            .py(SPACE_6)
            .child(image)
            .children(arrow("viewer-prev", IconName::ChevronLeft, -1))
            .children(arrow("viewer-next", IconName::ChevronRight, 1))
            .children(self.notice.clone().map(|n| {
                div().absolute().bottom_2().left_0().right_0().flex().justify_center().child(
                    div().px(SPACE_3).py(SPACE_1).rounded(px(6.)).bg(rgb(0x1f1f1f)).text_sm().child(n),
                )
            }));
        // The conversation's images, the current one framed.
        let strip = (gallery.len() > 1).then(|| {
            div().id("viewer-strip").flex_none().flex().justify_center().gap(SPACE_2).pb(SPACE_3).overflow_x_scroll().children(
                gallery.iter().enumerate().map(|(n, (ix, image))| {
                    let (msg, full) = (self.messages[self.rows[*ix].msg].id.clone(), image.full_url.clone());
                    div()
                        .id(("viewer-thumb", n))
                        .flex_none()
                        .w(rems(6.))
                        .h(rems(4.))
                        .rounded(px(4.))
                        .overflow_hidden()
                        .border_2()
                        .border_color(if Some(n) == current { gpui::white() } else { gpui::transparent_black() })
                        .when(Some(n) != current, |d| d.opacity(0.6))
                        .cursor_pointer()
                        .child(img(cache.resolve_view(&image.thumb_url, STRIP_PX)).size_full().object_fit(gpui::ObjectFit::Cover))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.show_in_viewer(Some(Viewer { msg: msg.clone(), url: full.clone(), zoom: 1. }), window, cx);
                            cx.notify();
                        }))
                }),
            )
        });
        Some(
            div()
                .id("image-viewer")
                .absolute()
                .inset_0()
                // Clicks on the viewer must not reach the messages under it.
                .occlude()
                .flex()
                .flex_col()
                .bg(gpui::black().opacity(0.9))
                .text_color(gpui::white())
                .track_focus(&self.viewer_focus)
                .on_key_down(cx.listener(|view, e: &KeyDownEvent, window, cx| {
                    match e.keystroke.key.as_str() {
                        "escape" => view.close_viewer(window, cx),
                        "left" => view.step_image(-1, window, cx),
                        "right" => view.step_image(1, window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(header)
                .child(body)
                .children(strip)
                .into_any_element(),
        )
    }

    /// Hover bar, like Teams: quick reactions, "More reactions" (the emoji picker),
    /// Quote, and "…" with the right-click actions.
    fn render_toolbar(
        &self,
        id: SharedString,
        menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let button = |name: String| {
            div()
                .id(SharedString::from(name))
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover))
        };
        let picker = self.emoji_picker.as_ref().filter(|(m, _)| **m == *id).map(|(_, p)| p.clone());
        let view = cx.entity().downgrade();
        let more = Popover::new(SharedString::from(format!("more-rx-{id}")))
            .anchor(Anchor::BottomRight)
            .open(picker.is_some())
            .trigger(
                Button::new(SharedString::from(format!("more-rx-btn-{id}")))
                    .ghost()
                    .size(px(28.))
                    .icon(Icon::empty().path("icons/face-slightly-smiling-plus.svg"))
                    .tooltip("More reactions"),
            )
            .on_open_change({
                let (view, id) = (view.clone(), id.clone());
                move |open, window, cx| {
                    _ = view.update(cx, |v, cx| {
                        if *open {
                            v.open_picker(&id, window, cx);
                        } else {
                            v.close_picker(cx);
                        }
                    });
                }
            })
            .when_some(picker, |p, picker| p.content(move |_, _, _| picker.clone()));
        let actions = Button::new(SharedString::from(format!("bar-more-{id}")))
            .ghost()
            .size(px(28.))
            .icon(IconName::Ellipsis)
            .tooltip("More actions")
            .dropdown_menu_with_anchor(Anchor::TopRight, menu)
            .on_open_change({
                let id = id.to_string();
                move |open, _, cx| {
                    _ = view.update(cx, |v, cx| {
                        v.bar_menu = open.then(|| id.clone());
                        cx.notify();
                    });
                }
            });
        // A floating capsule (Messages' tapback bar): full radius, a soft shadow, 28 px targets.
        div()
            .flex()
            .items_center()
            .gap(SPACE_HALF)
            .px(SPACE_1)
            .py(SPACE_HALF)
            .rounded_full()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md()
            .text_base()
            .children(QUICK_REACTIONS.iter().map(|&(key, emoji)| {
                let id = id.clone();
                button(format!("q-{key}"))
                    .child(emoji)
                    .on_click(cx.listener(move |view, _, _, cx| view.toggle_reaction(&id, key, cx)))
            }))
            .child(more)
            .child(div().w(px(1.)).h(rems(1.25)).mx(SPACE_1).bg(theme.border))
            .child(
                button("bar-quote".into())
                    .tooltip(|window, cx| Tooltip::new("Quote").build(window, cx))
                    .child(Icon::empty().path("icons/quote.svg").size_4())
                    .on_click(cx.listener(move |view, _, window, cx| view.quote_or_reply(&id, window, cx))),
            )
            .child(actions)
    }

    fn open_picker(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<EmojiPicker> {
        let picker = cx.new(|cx| EmojiPicker::new(self.backend.clone(), window, cx));
        let message = id.to_string();
        cx.subscribe(&picker, move |view, _, Picked(e), cx| {
            view.close_picker(cx);
            view.toggle_reaction(&message, e.key, cx);
        })
        .detach();
        picker.read(cx).focus_handle(cx).focus(window, cx);
        self.emoji_picker = Some((id.to_string(), picker.clone()));
        cx.notify();
        picker
    }

    fn open_debug_emoji(&mut self, target: &str, composer: &Entity<Composer>, window: &mut Window, cx: &mut Context<Self>) {
        let (what, query) = target.split_once(':').unwrap_or((target, ""));
        let Some(ix) = self.rows.iter().rposition(|r| r.expand.is_none() && matches!(r.display, Display::Html(_))) else { return };
        // Pinned like an open "…" menu would (a real hover ends with the next mouse event).
        self.bar_menu = Some(self.messages[self.rows[ix].msg].id.clone());
        let picker = match what {
            "react" => Some(self.open_picker(&self.messages[self.rows[ix].msg].id.clone(), window, cx)),
            "compose" => Some(composer.update(cx, |c, cx| c.open_picker(window, cx))),
            _ => None,
        };
        if let Some(picker) = picker {
            picker.update(cx, |p, cx| p.set_query(query, window, cx));
        }
    }

    fn close_picker(&mut self, cx: &mut Context<Self>) {
        self.emoji_picker = None;
        cx.notify();
    }
}

/// What a message's menu offers.
#[derive(Clone, Copy)]
struct MenuState {
    mine: bool,
    /// Chats (not channels): Pin and Mark as unread.
    chat: bool,
    saved: bool,
    pinned: bool,
    /// "Translate" or "See original", when offered.
    translate: Option<&'static str>,
}

/// A message's actions: the right-click menu, also behind "…" on the hover bar.
fn message_menu(
    view: WeakEntity<ConversationView>,
    id: SharedString,
    plain: String,
    link: String,
    state: MenuState,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, _window, _cx| {
        let item = |label: &'static str, f: fn(&mut ConversationView, &str, &mut Window, &mut Context<ConversationView>)| {
            let (view, id) = (view.clone(), id.clone());
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                if let Some(view) = view.upgrade() {
                    view.update(cx, |v, cx| f(v, &id, window, cx));
                }
            })
        };
        let copy_text = plain.clone();
        let mut menu = menu
            .item(item("Reply", |v, m, w, cx| v.quote_or_reply(m, w, cx)))
            .item(PopupMenuItem::new("Copy text").on_click(move |_, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_text.clone()))
            }));
        if let Some(label) = state.translate {
            menu = menu.item(item(label, |v, m, _, cx| v.toggle_translation(m, cx)));
        }
        menu = menu
            .separator()
            .item(item(if state.saved { "Unsave this message" } else { "Save this message" }, |v, m, _, cx| v.toggle_saved(m, cx)))
            .item(item("Forward", |v, m, _, cx| v.forward(m, cx)))
            .item({
                let (view, id, link) = (view.clone(), id.clone(), link.clone());
                PopupMenuItem::new("Copy link").on_click(move |_, _, cx| {
                    if let Some(v) = view.upgrade() {
                        v.update(cx, |v, cx| v.copy_link(&id, link.clone(), cx));
                    }
                })
            });
        if state.chat {
            menu = menu
                .item(item(if state.pinned { "Unpin" } else { "Pin" }, |v, m, _, cx| v.toggle_pin(m, cx)))
                .item(item("Mark as unread", |v, m, _, cx| v.mark_unread(m, cx)));
        }
        if state.mine {
            menu = menu
                .separator()
                .item(item("Edit", |v, m, w, cx| v.edit(m, w, cx)))
                .item(item("Delete", |v, m, _, cx| v.act(m, Action::Delete, cx)));
        }
        menu
    }
}

/// Thumbnail size for an image of `w`×`h`: scaled to fit [`richtext::IMAGE_BOX`] (never up), like Teams.
fn thumbnail_size(w: u32, h: u32) -> (f32, f32) {
    if w == 0 || h == 0 {
        return (240., 160.);
    }
    let (w, h) = richtext::fit_image(w, h);
    (w as f32, h as f32)
}

/// "Seen" is shown in 1:1 and group chats up to [`READ_RECEIPT_MAX_MEMBERS`], not channels.
/// The image `delta` steps from `current` among `len`, if any (no wrap-around, like Teams).
fn step(current: usize, len: usize, delta: isize) -> Option<usize> {
    current.checked_add_signed(delta).filter(|&n| n < len)
}

/// A system line's icon: the membership ones above, a camera for calls, a record dot for recordings.
fn notice_icon_for(message_type: &str) -> Icon {
    match (notice_icon(message_type), message_type) {
        (Some(path), _) => Icon::empty().path(path),
        (None, "RichText/Media_CallRecording") => Icon::new(Lucide::CircleDot),
        (None, "RichText/Media_CallTranscript") => Icon::new(Lucide::FileText),
        (None, "Event/Call") => Icon::empty().path("icons/video.svg"),
        _ => Icon::new(Lucide::Info),
    }
}

fn notice_icon(message_type: &str) -> Option<&'static str> {
    match message_type {
        "ThreadActivity/AddMember" | "ThreadActivity/MemberJoined" => Some("icons/user-plus.svg"),
        "ThreadActivity/DeleteMember" | "ThreadActivity/MemberLeft" => Some("icons/user-minus.svg"),
        "ThreadActivity/TopicUpdate" => Some("icons/pencil.svg"),
        _ => None,
    }
}

fn shows_receipts(is_channel: bool, members: usize) -> bool {
    !is_channel && members <= READ_RECEIPT_MAX_MEMBERS
}

/// Periodic "Seen" refresh: only for chats that show it, and only while the window is in front.
fn horizon_refresh_due(is_channel: bool, members: usize, window_active: bool) -> bool {
    window_active && shows_receipts(is_channel, members)
}

/// The newest message from someone else, if a read receipt for it is due.
fn receipt_due(messages: &[Message], me: &str, last_read: Option<&str>, window_active: bool) -> Option<Message> {
    let newest = messages.iter().rev().find(|m| !m.message_type.starts_with("Control/"))?;
    let due = window_active && !newest.sender_mri().ends_with(me) && last_read != Some(newest.id.as_str());
    due.then(|| newest.clone())
}

/// The message the "Last read" line goes above: the oldest one newer than our read `horizon`
/// that someone else sent; `None` when nothing is unread.
fn last_read_line<'a>(messages: &'a [Message], horizon: i64, me: &str) -> Option<&'a str> {
    messages
        .iter()
        .filter(|m| !m.message_type.starts_with("Control/") && !m.message_type.starts_with("ThreadActivity/"))
        .filter(|m| !m.sender_mri().ends_with(me))
        .filter_map(|m| Some((m.id.parse::<i64>().ok().filter(|&id| id > horizon)?, m.id.as_str())))
        .min()
        .map(|(_, id)| id)
}

/// A live message's entrance `elapsed` into it: (px it still sits below its place, opacity),
/// `None` once done or with Settings › Animations off. Ease-out; Reduce Motion fades in place.
fn appear(elapsed: Duration, animations: bool, reduce_motion: bool) -> Option<(f32, f32)> {
    let t = elapsed.as_secs_f32() / APPEAR.as_secs_f32();
    if !animations || t >= 1. {
        return None;
    }
    let eased = 1. - (1. - t).powi(3);
    Some((if reduce_motion { 0. } else { APPEAR_RISE * (1. - eased) }, eased))
}

/// At (or within `AT_BOTTOM_SLACK` of) the end; `None` (heights not measured yet, or everything
/// fits) counts as at the end. `below`: how far the end is under the viewport, in pt.
fn at_bottom(below: f32, scrolled_to_end: Option<bool>) -> bool {
    scrolled_to_end != Some(false) || below <= AT_BOTTOM_SLACK
}

/// Rows equal except for their index into the message window (which shifts as it slides).
fn same_row(a: &Row, b: &Row) -> bool {
    (&a.sender, &a.sender_mri, a.mine, &a.time, a.show_header, &a.display, a.edited, &a.reactions, a.thread_reply, a.thread_root, &a.expand, a.card)
        == (&b.sender, &b.sender_mri, b.mine, &b.time, b.show_header, &b.display, b.edited, &b.reactions, b.thread_reply, b.thread_root, &b.expand, b.card)
        && a.images == b.images
        && a.day == b.day
        && a.read_line == b.read_line
}

/// The smallest list splice turning `old_len` rows into `new_len`: the old range to
/// replace and how many new rows go there. `same(i, j)` compares old row i to new row j.
fn splice_range(old_len: usize, new_len: usize, same: impl Fn(usize, usize) -> bool) -> (std::ops::Range<usize>, usize) {
    let prefix = (0..old_len.min(new_len)).take_while(|&i| same(i, i)).count();
    let max_suffix = old_len.min(new_len) - prefix;
    let suffix = (0..max_suffix).take_while(|&k| same(old_len - 1 - k, new_len - 1 - k)).count();
    (prefix..old_len - suffix, new_len - prefix - suffix)
}

fn find_message<'a>(messages: &'a [Message], id: &str) -> Option<&'a Message> {
    messages.iter().rev().find(|m| m.id == id)
}

fn row_for(m: &Message, msg: usize, me: &str, show_header: bool, displays: &mut Displays) -> Row {
    let (display, images, app_cards) = displays.get(m);
    Row {
        msg,
        sender: m.display_name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| "Unknown".into()).into(),
        sender_mri: m.sender_mri().to_string(),
        mine: m.sender_mri().ends_with(me),
        time: format_time(m.arrival_ms()).into(),
        show_header,
        edited: m.is_edited() && !m.is_deleted(),
        reactions: if m.is_deleted() { Vec::new() } else { m.reactions(me) },
        images: if m.is_deleted() { Vec::new() } else { images },
        app_cards: if m.is_deleted() { Arc::from([]) } else { app_cards },
        display,
        thread_reply: false,
        thread_root: false,
        expand: None,
        card: None,
        day: None,
        read_line: false,
    }
}

/// Chats: chronological, consecutive messages from one sender grouped under one header.
fn chat_rows(messages: &[Message], me: &str, displays: &mut Displays) -> Vec<Row> {
    let today = Local::now().date_naive();
    let mut out = Vec::with_capacity(messages.len());
    let mut prev: Option<(&str, i64, bool)> = None;
    for (i, m) in messages.iter().enumerate() {
        let at = m.arrival_ms();
        let day = day_label(at, today);
        let new_day = prev.is_none_or(|(_, t, _)| day_label(t, today) != day);
        let show_header = match prev {
            Some((p, t, was_notice)) => new_day || was_notice || p != m.sender_mri() || at - t > GROUP_WINDOW_MS,
            None => true,
        };
        let mut row = row_for(m, i, me, show_header, displays);
        row.day = new_day.then(|| day.into());
        // The divider carries the date, so the header only needs the time (like Teams).
        if let Some(t) = DateTime::from_timestamp_millis(at) {
            row.time = t.with_timezone(&Local).format("%H:%M").to_string().into();
        }
        prev = Some((m.sender_mri(), at, matches!(row.display, Display::Notice(_))));
        // Teams shows a repeated system line once ("Meeting recording available" twice in a row).
        if row.day.is_none() && matches!(row.display, Display::Notice(_)) && out.last().is_some_and(|p: &Row| p.display == row.display) {
            continue;
        }
        out.push(row);
    }
    out
}

/// Channels: each post followed by its replies (indented), threads ordered by the post's time,
/// each thread one card. Threads not in `expanded` show only their latest reply, under Teams'
/// "Open N replies from …" link; opened ones show every reply, with date dividers between days.
fn thread_rows(messages: &[Message], me: &str, expanded: &std::collections::HashSet<String>, displays: &mut Displays) -> Vec<Row> {
    let today = Local::now().date_naive();
    let mut threads: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut order: Vec<&str> = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        let root = m.thread_root().unwrap_or(&m.id);
        threads.entry(root).or_insert_with(|| {
            order.push(root);
            Vec::new()
        });
        threads.get_mut(root).unwrap().push(i);
    }
    // The root id is the post's arrival time, so sorting by it orders threads by post time.
    order.sort_by_key(|root| root.parse::<i64>().unwrap_or(i64::MAX));
    let mut out = Vec::with_capacity(messages.len());
    for root in order {
        let start = out.len();
        let mut prev: Option<&str> = None;
        let members = &threads[root];
        let replies = members.iter().filter(|&&i| messages[i].id != root).count();
        let opened = expanded.contains(root);
        let hide = if opened { 0 } else { replies.saturating_sub(VISIBLE_REPLIES) };
        let (mut skipped, mut prev_day) = (0, None);
        for &i in members {
            let m = &messages[i];
            let is_root = m.id == root;
            if !is_root && skipped < hide {
                skipped += 1;
                if skipped == hide {
                    let anchor = out.last().map(|r: &Row| r.msg).unwrap_or(i);
                    let mut row = row_for(m, anchor, me, false, displays);
                    row.expand = Some((root.to_string(), replies_summary(members.iter().map(|&i| &messages[i]).filter(|m| m.id != root))));
                    out.push(row);
                    prev = None;
                }
                continue;
            }
            let day = day_label(m.arrival_ms(), today);
            let new_day = opened && prev_day.as_ref().is_some_and(|d| *d != day);
            let show_header = is_root || new_day || prev != Some(m.sender_mri());
            let mut row = row_for(m, i, me, show_header, displays);
            row.thread_reply = !is_root;
            row.thread_root = is_root;
            row.day = new_day.then(|| day.clone().into());
            // Under a divider the header only needs the time, as in chats.
            if new_day && let Some(t) = DateTime::from_timestamp_millis(m.arrival_ms()) {
                row.time = t.with_timezone(&Local).format("%H:%M").to_string().into();
            }
            prev_day = Some(day);
            prev = Some(m.sender_mri());
            out.push(row);
        }
        set_card(&mut out[start..]);
    }
    out
}

/// Teams' collapsed-thread link: "Open 9 replies from Ann Lee, Bo Chen, Cy Diaz and 2 others".
fn replies_summary<'a>(replies: impl Iterator<Item = &'a Message>) -> String {
    let (mut count, mut names) = (0, Vec::<&str>::new());
    for m in replies {
        count += 1;
        let name = m.display_name.as_deref().filter(|n| !n.is_empty()).unwrap_or("Unknown");
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let shown = names.len().min(3);
    let mut from = names[..shown].join(", ");
    if names.len() > shown {
        from += &format!(" and {} others", names.len() - shown);
    }
    format!("Open {count} {} from {from}", if count == 1 { "reply" } else { "replies" })
}

/// Marks a thread's rows as one card. Threads of only notices ("X joined") stay plain.
fn set_card(rows: &mut [Row]) {
    if rows.iter().all(|r| matches!(r.display, Display::Notice(_)) && r.expand.is_none()) {
        return;
    }
    let (last, has_post) = (rows.len() - 1, rows[0].thread_root);
    for (k, row) in rows.iter_mut().enumerate() {
        row.card = Some(CardPart { top: k == 0, bottom: k == last, divider: has_post && k == 1 });
    }
}

/// Teams' status marks on our messages (`mine`: their ids, oldest first): the "Seen" eye on the
/// newest one every other member has read, the "Sent" check on the newest one when it isn't
/// read yet. No other member's horizon (receipts off, or none known): only "Sent".
fn status_marks<'a>(mine: &[&'a str], horizons: &[Horizon], me: &str) -> (Option<&'a str>, Option<&'a str>) {
    let read = horizons.iter().filter(|h| !h.mri.ends_with(me)).map(|h| h.read_up_to).min().unwrap_or(0);
    let seen = mine.iter().rev().find(|id| id.parse::<i64>().is_ok_and(|id| id <= read)).copied();
    let sent = mine.last().copied().filter(|&newest| Some(newest) != seen);
    (seen, sent)
}

/// Tint of a jumped-to message `elapsed` after the jump: held, then fading out; `None` once gone.
fn highlight_alpha(elapsed: Duration) -> Option<f32> {
    const MAX: f32 = 0.3;
    let fading = elapsed.checked_sub(HIGHLIGHT_HOLD).unwrap_or_default();
    (fading < HIGHLIGHT_FADE).then(|| MAX * (1. - fading.as_secs_f32() / HIGHLIGHT_FADE.as_secs_f32()))
}

/// A quoted reply as a Teams card: accent bar, "Name  19/11/2026 11:29", the quoted text.
fn render_quote(name: String, time_ms: Option<i64>, text: String, cx: &App) -> AnyElement {
    let (theme, palette) = (cx.theme(), theme::palette(cx));
    let time = time_ms.and_then(DateTime::from_timestamp_millis).map(|t| t.with_timezone(&Local).format("%d/%m/%Y %H:%M").to_string());
    let card = div()
        .max_w(rems(35.))
        .flex()
        .gap(SPACE_2)
        .p(SPACE_2)
        .rounded(px(4.))
        .border_1()
        .border_color(palette.card_border)
        .child(div().w(px(3.)).flex_none().rounded(px(2.)).bg(theme.muted_foreground.opacity(0.6)))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(SPACE_HALF)
                .child(div().flex().gap(SPACE_2).text_sm().text_color(theme.muted_foreground).child(name).children(time))
                .child(div().text_color(theme.foreground).child(text)),
        );
    // Sized to its content like Teams, not stretched to the message width.
    div().flex().child(card).into_any_element()
}

/// A code block like Teams: a header with the language and Copy, then numbered lines.
fn render_code(id: String, language: Option<String>, lines: Vec<Vec<(String, Option<String>)>>, cx: &App) -> AnyElement {
    let (theme, palette) = (cx.theme(), theme::palette(cx));
    let dark = theme.is_dark();
    let code: String = lines.iter().map(|l| l.iter().map(|(t, _)| t.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n");
    let digits = lines.len().to_string().len() as f32;
    let rows = lines.into_iter().enumerate().map(|(n, runs)| {
        let mut text = String::new();
        let mut highlights = Vec::new();
        for (t, class) in runs {
            if let Some(color) = class.and_then(|c| code_color(&c, dark)) {
                highlights.push((text.len()..text.len() + t.len(), gpui::HighlightStyle { color: Some(color), ..Default::default() }));
            }
            text.push_str(&t);
        }
        if text.is_empty() {
            text.push(' ');
        }
        div()
            .flex()
            .gap(SPACE_4)
            .child(div().w(px(8. * digits + 8.)).flex_none().text_right().text_color(theme.muted_foreground).child((n + 1).to_string()))
            .child(div().flex_none().child(gpui::StyledText::new(text).with_highlights(highlights)))
    });
    let copy = Button::new(ElementId::Name(format!("{id}-copy").into()))
        .ghost()
        .xsmall()
        .icon(Icon::new(Lucide::Copy))
        .tooltip("Copy code")
        .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(code.clone())));
    div()
        .w_full()
        .rounded(px(6.))
        .border_1()
        .border_color(palette.card_border)
        .bg(palette.card)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(SPACE_3)
                .py(SPACE_1)
                .border_b_1()
                .border_color(palette.card_border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_2)
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(Icon::new(Lucide::SquareCode).small())
                        .children(language.map(|l| richtext::code_language_label(&l))),
                )
                .child(copy),
        )
        .child(
            div()
                .id(ElementId::Name(id.into()))
                .overflow_x_scroll()
                .px(SPACE_3)
                .py(SPACE_2)
                .font_family(theme.mono_font_family.clone())
                .text_sm()
                .line_height(relative(1.6))
                .whitespace_nowrap()
                .children(rows.collect::<Vec<_>>()),
        )
        .into_any_element()
}

/// Colours for highlight.js classes (Teams sends its highlighting in the code HTML).
fn code_color(class: &str, dark: bool) -> Option<Hsla> {
    let (dark_hex, light_hex) = match class {
        "keyword" | "selector-tag" | "meta" | "doctag" => (0x9a9cf8, 0x5b5fc7),
        "string" | "regexp" | "addition" | "selector-attr" => (0x7ec27e, 0x107c10),
        "comment" | "quote" => (0x8a8a8a, 0x707070),
        "number" | "literal" | "symbol" | "bullet" | "deletion" => (0xd19a66, 0xa0522d),
        "title" | "section" | "function" | "selector-id" | "selector-class" => (0xdcdcaa, 0x795e26),
        "attr" | "attribute" | "variable" | "template-variable" | "property" | "params" => (0x9cdcfe, 0x0451a5),
        "built_in" | "type" | "class" | "name" | "tag" => (0x4ec9b0, 0x267f99),
        _ => return None,
    };
    Some(theme::color(if dark { dark_hex } else { light_hex }))
}

/// "14:05" today, "Mon 14:05" this week, "29/10/2026 14:05" otherwise (local time).
/// Teams' date divider text for a message time, given today's local date.
fn day_label(ms: i64, today: chrono::NaiveDate) -> String {
    let Some(date) = DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(&Local).date_naive()) else {
        return String::new();
    };
    match (today - date).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ if date.year() == today.year() => date.format("%-d %B").to_string(),
        _ => date.format("%-d %B %Y").to_string(),
    }
}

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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let composer = self.ensure_composer(window, cx);
        if !self.rows.is_empty()
            && let Some(target) = self.debug_emoji.take()
        {
            self.open_debug_emoji(&target, &composer, window, cx);
        }
        let layout = MessageLayout::current(cx);
        if layout != self.layout {
            self.layout = layout;
            self.list.reset(self.rows.len());
        }
        // A zoom or a window resize changes the viewer's decode size: keep only the current ones.
        if self.viewer.is_some() {
            self.keep_viewer_images(window, cx);
        }
        // Dev aid (`PARLEY_DEBUG_VIEWER=<seconds>`): open the viewer on the newest image that long
        // after the chat is shown (memory tests: a baseline first).
        static DEBUG_VIEWER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if let Ok(secs) = std::env::var("PARLEY_DEBUG_VIEWER")
            && !DEBUG_VIEWER.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            let delay = Duration::from_secs(secs.parse().unwrap_or(0));
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(delay).await;
                this.update_in(cx, |view, window, cx| {
                    if let Some((ix, image)) = view.gallery().last().copied() {
                        let (msg, url) = (view.messages[view.rows[ix].msg].id.clone(), image.full_url.clone());
                        view.open_image(msg, url, window, cx);
                    }
                })
            })
            .detach();
        }
        // Scroll position, for the jump buttons; the list notifies us when it scrolls.
        let below = self.list.max_offset_for_scrollbar().y + self.list.scroll_px_offset_for_scrollbar().y;
        if self.scrolling_to_end {
            if below <= px(1.) {
                self.scrolling_to_end = false;
                self.list.scroll_to_end();
            } else {
                // Ease out: a fraction of what's left each frame.
                self.list.scroll_by((below * 0.25).max(px(4.)));
                window.request_animation_frame();
            }
        }
        // Not `below`: right after a reset (an anchored reload) heights are unknown and it reads 0.
        if self.anchor.is_none() && at_bottom(below.as_f32(), self.list.is_scrolled_to_end()) {
            self.new_below = false;
        }
        // More than a screen up: the "jump to latest" arrow.
        let far_from_bottom = below > self.list.viewport_bounds().size.height;
        let jump_button = (self.new_below || far_from_bottom).then(|| {
            let button = Button::new("jump-latest").rounded(ButtonRounded::Large).icon(Icon::new(IconName::ArrowDown));
            let button = if self.new_below {
                button.primary().label("New messages")
            } else {
                button.outline().tooltip("Jump to latest")
            };
            div()
                .absolute()
                .bottom(SPACE_4)
                .right(theme::PANE_KEYLINE)
                .rounded(px(10.))
                .shadow_md()
                .child(button.on_click(cx.listener(|view, _, _, cx| {
                    view.new_below = false;
                    view.anchor = None;
                    // Smooth with Settings › Animations on; a plain jump otherwise.
                    if Animations::on(cx) {
                        view.scrolling_to_end = true;
                    } else {
                        view.list.scroll_to_end();
                    }
                    cx.notify();
                })))
        });
        let profile_card = self.render_profile_card(cx);
        let header_extra = self.header_extra.clone().map(|f| f(window, cx));
        let manage = self.manage.clone();
        let title = match &manage {
            Some(m) => m.update(cx, |m, cx| m.render_title(self.title.clone(), cx)),
            None => div().min_w_0().truncate().text_lg().font_weight(FontWeight::SEMIBOLD).child(self.title.clone()).into_any_element(),
        };
        let manage_buttons = manage.as_ref().map(|m| m.update(cx, |m, cx| m.render_buttons(cx)));
        let people = manage.as_ref().and_then(|m| m.update(cx, |m, cx| m.render_panel(cx)));
        let theme = cx.theme();
        // Leading edge on the keyline; trailing ghost buttons' glyphs (4 px in) on it too.
        let header = div()
            .h(rems(3.5))
            .flex_none()
            .pl(theme::PANE_KEYLINE)
            .pr(theme::PANE_KEYLINE - SPACE_1)
            .flex()
            .items_center()
            .gap(SPACE_3)
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.background)
            .children(self.avatar.as_ref().map(|a| a(window)))
            .child(title)
            .children(self.subtitle.clone().map(|s| div().flex_none().text_xs().text_color(theme.muted_foreground).child(s)))
            .children(self.typing.as_ref().map(|(t, _)| {
                div().text_xs().italic().text_color(theme.muted_foreground).child(t.clone())
            }))
            .children(header_extra)
            .children(self.join.clone().map(|join| {
                // Teams' purple Join with a camera icon, at the right of a meeting chat's header.
                let button = Button::new("conv-join").primary().small().icon(Icon::empty().path("icons/video.svg")).label("Join");
                let (button, browser) = match join {
                    MeetingJoin::InApp(meeting, url) => {
                        let title = self.title.clone();
                        let button = button
                            .on_hover(cx.listener(|view, h: &bool, _, _| view.join_hovered = *h))
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|view, _, _, _| view.join_armed = view.join_hovered))
                            .on_click(cx.listener(move |view, event, _, cx| match crate::call::join_activation(event, view.join_armed) {
                                Some(how) => cx.emit(JoinMeeting {
                                    meeting: meeting.clone(),
                                    title: title.clone(),
                                    source: format!("meeting chat Join, {how}"),
                                }),
                                None => log::warn!("call: meeting chat Join ignored: a click without the pointer over the button"),
                            },
                        ));
                        let browser = url.map(|url| {
                            Button::new("conv-join-browser").ghost().small().icon(Lucide::Globe).tooltip("Join in browser").on_click(move |_, _, cx| {
                                if richtext::is_safe_link(&url) {
                                    cx.open_url(&url);
                                }
                            })
                        });
                        (button, browser)
                    }
                    MeetingJoin::Browser(url) => {
                        let button = button.tooltip("Join in browser").on_click(move |_, _, cx| {
                            if richtext::is_safe_link(&url) {
                                cx.open_url(&url);
                            }
                        });
                        (button, None)
                    }
                };
                div().ml_auto().flex_none().flex().items_center().gap(SPACE_1).child(button).children(browser)
            }))
            .children(manage_buttons.map(|b| div().when(self.join.is_none(), |d| d.ml_auto()).child(b)));
        let error = self.error.clone().map(|e| div().px(theme::PANE_KEYLINE).py(SPACE_1).text_xs().text_color(theme.danger).child(e));
        let notice = self.notice.clone().map(|n| div().px(theme::PANE_KEYLINE).py(SPACE_1).text_xs().text_color(theme.muted_foreground).child(n));
        let toast = self.toast.clone().map(|t| {
            div()
                .absolute()
                .top(SPACE_4)
                .right(SPACE_6)
                .flex()
                .items_center()
                .gap(SPACE_2)
                .px(SPACE_4)
                .py(SPACE_2)
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .shadow_md()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(Icon::new(Lucide::Copy).size_4())
                .child(t)
        });
        let seeking = self.jump.as_ref().filter(|j| j.pages > 0).map(|_| {
            div().px(theme::PANE_KEYLINE).py(SPACE_1).text_xs().text_color(theme.muted_foreground).child("Finding the message in older history…")
        });
        // Files dragged in from Finder: over the whole pane, attached like a paste.
        let drop_target = composer.downgrade();
        let drop_overlay = cx.has_active_drag().then(|| {
            div()
                .id("conv-drop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .border_2()
                .border_color(theme.primary)
                .bg(theme.primary.opacity(0.08))
                .child(
                    div()
                        .px(SPACE_4)
                        .py(SPACE_2)
                        .rounded(px(10.))
                        .shadow_md()
                        .bg(theme.background)
                        .text_color(theme.primary)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Drop to attach"),
                )
                .opacity(0.)
                .drag_over::<ExternalPaths>(|s, _, _, _| s.opacity(1.))
                .on_drop(move |paths: &ExternalPaths, window, cx| {
                    _ = drop_target.update(cx, |c, cx| c.drop_files(paths.paths().to_vec(), window, cx));
                })
        });
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::palette(cx).chat_bg)
            .when(!self.headerless, |d| d.child(header))
            .children(error)
            .children(notice)
            .children(seeking)
            .when_some(self.body.clone(), |d, body| d.child(div().flex_1().min_h_0().child(body)))
            .when(self.body.is_none(), |d| {
                d.children(self.render_pinned_bar(cx))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(list(self.list.clone(), cx.processor(Self::render_row)).flex_1().pb(SPACE_4))
                            .children(jump_button)
                            .children(toast),
                    )
                    .child(composer)
            })
            .children(profile_card)
            .children(people)
            .children(self.render_viewer(window, cx))
            .children(drop_overlay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seen_refresh_only_for_open_chats_in_front() {
        assert!(horizon_refresh_due(false, 2, true));
        assert!(!horizon_refresh_due(false, 2, false), "window in the back");
        assert!(!horizon_refresh_due(true, 2, true), "channel");
        assert!(!horizon_refresh_due(false, READ_RECEIPT_MAX_MEMBERS + 1, true), "large group");
    }

    #[test]
    fn read_receipt_waits_for_the_window() {
        let m = |id: &str, from: &str| Message { id: id.into(), from: format!("https://x/contacts/{from}"), ..Default::default() };
        let messages = [m("1", "8:orgid:me"), m("2", "8:orgid:jane")];
        assert!(receipt_due(&messages, "me", None, false).is_none(), "window in the back: stays unread");
        assert_eq!(receipt_due(&messages, "me", None, true).map(|m| m.id), Some("2".into()));
        assert!(receipt_due(&messages, "me", Some("2"), true).is_none(), "sent once");
        assert!(receipt_due(&messages[..1], "me", None, true).is_none(), "our own message");
    }

    #[test]
    fn last_read_line_is_the_first_unread_from_someone_else() {
        let m = |id: &str, from: &str| Message { id: id.into(), from: format!("https://x/contacts/{from}"), ..Default::default() };
        let messages = [m("10", "8:orgid:jane"), m("20", "8:orgid:me"), m("30", "8:orgid:jane"), m("40", "8:orgid:jane")];
        assert_eq!(last_read_line(&messages, 40, "me"), None, "all read");
        assert_eq!(last_read_line(&messages, 10, "me"), Some("30"), "our own message after the horizon is skipped");
        assert_eq!(last_read_line(&messages, 0, "me"), Some("10"), "all unread");
        assert_eq!(last_read_line(&messages[..2], 10, "me"), None, "only ours after the horizon");
        let control = Message { message_type: "Control/Typing".into(), ..m("50", "8:orgid:jane") };
        assert_eq!(last_read_line(&[control], 40, "me"), None, "signals aren't messages");
    }

    #[test]
    fn at_bottom_allows_a_few_pt() {
        assert!(at_bottom(0., Some(true)));
        assert!(at_bottom(500., None), "heights unknown: treated as at the end");
        assert!(at_bottom(6., Some(false)), "a slide-in or receipt grew the last row after layout");
        assert!(at_bottom(AT_BOTTOM_SLACK, Some(false)));
        assert!(!at_bottom(AT_BOTTOM_SLACK + 1., Some(false)));
        assert!(!at_bottom(400., Some(false)));
    }

    #[test]
    fn appear_eases_in_and_clamps() {
        assert_eq!(appear(Duration::ZERO, true, false), Some((APPEAR_RISE, 0.)));
        let (rise, opacity) = appear(APPEAR / 2, true, false).unwrap();
        assert!(rise > 0. && rise < APPEAR_RISE / 2., "ease-out: past halfway at half time");
        assert!(opacity > 0.5 && opacity < 1.);
        let (rise, opacity) = appear(APPEAR - Duration::from_millis(1), true, false).unwrap();
        assert!(rise < 0.01 && opacity > 0.99, "lands in place, opaque");
        assert_eq!(appear(APPEAR, true, false), None, "done");
        assert_eq!(appear(APPEAR * 3, true, false), None, "clamped: stays done");
        assert_eq!(appear(Duration::ZERO, true, true), Some((0., 0.)), "reduce motion: no slide");
        assert_eq!(appear(APPEAR / 2, true, true).map(|a| a.0), Some(0.));
        let (_, opacity) = appear(APPEAR - Duration::from_millis(1), true, true).unwrap();
        assert!(opacity > 0.99, "reduce motion ends fully opaque");
        assert_eq!(appear(Duration::ZERO, false, false), None, "animations off: complete at once");
    }

    #[test]
    fn only_changed_rows_are_spliced() {
        let diff = |old: &[&str], new: &[&str]| splice_range(old.len(), new.len(), |i, j| old[i] == new[j]);
        assert_eq!(diff(&["a", "b", "c"], &["a", "b", "c", "d"]), (3..3, 1), "new message appended");
        assert_eq!(diff(&["b", "c"], &["b", "c", "d"]), (2..2, 1), "window slid (\"a\" already removed)");
        assert_eq!(diff(&["a", "b", "c"], &["a", "B", "c"]), (1..2, 1), "reaction on b");
        assert_eq!(diff(&["a", "b"], &["a", "b"]), (2..2, 0), "nothing changed");
    }

    /// A menu opened on "b"; a new message arrives and the window keeps the newest 3.
    #[test]
    fn actions_find_their_message_by_id() {
        let m = |id: &str| Message { id: id.into(), ..Default::default() };
        let before = [m("a"), m("b"), m("c")];
        let (clicked_ix, clicked_id) = (1, before[1].id.clone());
        let after = [m("b"), m("c"), m("d")];
        assert_eq!(after[clicked_ix].id, "c", "a position now points at another message");
        assert_eq!(find_message(&after, &clicked_id).map(|m| m.id.as_str()), Some("b"));
        assert!(find_message(&after[1..], &clicked_id).is_none(), "gone from the window: no action");
    }

    #[test]
    fn status_marks_like_teams() {
        let h = |mri: &str, read_up_to| Horizon { mri: mri.into(), read_up_to };
        let mine = ["100", "200", "300"];
        // 1:1, Bob read up to 250 (someone's message between ours): eye on 200, check on 300.
        assert_eq!(status_marks(&mine, &[h("8:orgid:me", 300), h("8:orgid:bob", 250)], "me"), (Some("200"), Some("300")));
        // All read: only the eye, on the newest.
        assert_eq!(status_marks(&mine, &[h("8:orgid:bob", 300)], "me"), (Some("300"), None));
        // Group: the eye waits for the slowest reader.
        assert_eq!(status_marks(&mine, &[h("8:orgid:bob", 300), h("8:orgid:eve", 150)], "me"), (Some("100"), Some("300")));
        // Nothing read, or no horizons (receipts off / unknown): only Sent.
        assert_eq!(status_marks(&mine, &[h("8:orgid:bob", 50)], "me"), (None, Some("300")));
        assert_eq!(status_marks(&mine, &[], "me"), (None, Some("300")));
        assert_eq!(status_marks(&[], &[h("8:orgid:bob", 50)], "me"), (None, None));
    }

    /// Each thread is one card: the post on top, a divider under it, the "Reply" footer on its last row.
    #[test]
    fn channel_threads_are_cards() {
        let m = |id: &str, root: &str, kind: &str| Message {
            id: id.into(),
            root_message_id: Some(root.into()),
            message_type: kind.into(),
            from: "https://x/contacts/8:orgid:jane".into(),
            ..Default::default()
        };
        let text = |id: &str, root: &str| m(id, root, "Text");
        let messages = [
            text("100", "100"),
            text("101", "100"),
            text("200", "200"),
            m("250", "250", "ThreadActivity/MemberJoined"),
            text("301", "300"), // post older than the window
            text("302", "300"),
            text("400", "400"),
            text("401", "400"),
            text("402", "400"),
            text("403", "400"),
        ];
        let rows = thread_rows(&messages, "me", &Default::default(), &mut Displays::default());
        let card = |top, bottom, divider| Some(CardPart { top, bottom, divider });
        let got: Vec<_> = rows.iter().map(|r| r.card).collect();
        assert_eq!(
            got,
            [
                card(true, false, false), // post 100
                card(false, true, true),  // its reply
                card(true, true, false),  // post 200, no replies
                None,                     // a notice stays plain
                card(true, false, false), // replies without their post: no divider
                card(false, true, false),
                card(true, false, false), // post 400
                card(false, false, true), // "Open 3 replies from …", under the divider
                card(false, true, false), // 403, the latest
            ]
        );
        assert_eq!(rows[7].expand, Some(("400".into(), "Open 3 replies from Unknown".into())));
    }

    /// Teams' summary names the repliers once each, in order, at most three.
    #[test]
    fn thread_summary_names_repliers() {
        let m = |name: &str| Message { display_name: Some(name.into()), ..Default::default() };
        let replies = [m("Ann"), m("Bo"), m("Ann"), m("Cy"), m("Di"), m("Ed")];
        assert_eq!(replies_summary(replies[..3].iter()), "Open 3 replies from Ann, Bo");
        assert_eq!(replies_summary(replies.iter()), "Open 6 replies from Ann, Bo, Cy and 2 others");
    }

    /// An opened thread gets a date divider where a reply starts a new day; a collapsed one doesn't.
    #[test]
    fn opened_threads_have_day_dividers() {
        let day = 86_400_000i64;
        let t0 = Local::now().timestamp_millis() - 3 * day;
        let m = |at: i64| Message {
            id: at.to_string(),
            root_message_id: Some(t0.to_string()),
            message_type: "Text".into(),
            ..Default::default()
        };
        let messages = [m(t0), m(t0 + 60_000), m(t0 + 2 * day), m(t0 + 2 * day + 60_000)];
        let expanded = [t0.to_string()].into();
        let rows = thread_rows(&messages, "me", &expanded, &mut Displays::default());
        let days: Vec<_> = rows.iter().map(|r| r.day.is_some()).collect();
        assert_eq!(days, [false, false, true, false]);
        let rows = thread_rows(&messages, "me", &Default::default(), &mut Displays::default());
        assert!(rows.iter().all(|r| r.day.is_none()));
    }

    /// Infra Alarms (2026-11-19), anonymised: a bot alert post, a later alert, then replies to the
    /// first that came by Trouter push (no `rootMessageId`, only `conversationLink`).
    #[test]
    fn pushed_replies_join_their_post() {
        let link = |root: &str| serde_json::json!(format!("https://x/v1/users/ME/conversations/19:c@thread.tacv2;messageid={root}"));
        let m = |id: &str, root: Option<&str>, link_root: &str| {
            let mut msg = Message { id: id.into(), root_message_id: root.map(Into::into), message_type: "Text".into(), from: "https://x/contacts/8:orgid:jane".into(), ..Default::default() };
            msg.extra.insert("conversationLink".into(), link(link_root));
            msg
        };
        let messages = [m("100", None, "100"), m("150", Some("150"), "150"), m("160", None, "100"), m("170", Some("100"), "100"), m("180", None, "999")];
        let expanded = ["100".to_string()].into();
        let rows = thread_rows(&messages, "me", &expanded, &mut Displays::default());
        let ids: Vec<_> = rows.iter().map(|r| (messages[r.msg].id.as_str(), r.thread_root, r.thread_reply)).collect();
        assert_eq!(
            ids,
            [
                ("100", true, false),
                ("160", false, true),
                ("170", false, true),
                ("150", true, false),
                ("180", false, true), // its post isn't loaded: still a reply, in its own card
            ]
        );
    }

    #[test]
    fn chats_have_no_cards() {
        let m = |id: &str| Message { id: id.into(), message_type: "Text".into(), ..Default::default() };
        let rows = chat_rows(&[m("1"), m("2")], "me", &mut Displays::default());
        assert!(rows.iter().all(|r| r.card.is_none()));
    }

    #[test]
    fn repeated_system_lines_collapse() {
        let m = |id: &str, t: &str| Message { id: id.into(), message_type: t.into(), ..Default::default() };
        let rec = "RichText/Media_CallRecording";
        let rows = chat_rows(&[m("1", rec), m("2", rec), m("3", "RichText/Media_CallTranscript"), m("4", rec)], "me", &mut Displays::default());
        assert_eq!(rows.iter().map(|r| r.msg).collect::<Vec<_>>(), [0, 2, 3]);
    }

    #[test]
    fn viewer_steps_without_wrapping() {
        assert_eq!(step(0, 3, 1), Some(1));
        assert_eq!(step(2, 3, 1), None);
        assert_eq!(step(0, 3, -1), None);
        assert_eq!(step(2, 3, -1), Some(1));
        assert_eq!(step(0, 0, 1), None);
    }

    #[test]
    fn thumbnails_fit_without_upscaling() {
        assert_eq!(thumbnail_size(5084, 2592), (400., 204.));
        assert_eq!(thumbnail_size(1000, 2000), (150., 300.));
        assert_eq!(thumbnail_size(100, 50), (100., 50.));
        assert_eq!(thumbnail_size(0, 0), (240., 160.));
    }

    #[test]
    fn day_dividers() {
        use chrono::{NaiveDate, TimeZone};
        let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).unwrap();
        let ms = |date: NaiveDate| Local.from_local_datetime(&date.and_hms_opt(12, 0, 0).unwrap()).unwrap().timestamp_millis();
        let today = d(2026, 11, 19);
        assert_eq!(day_label(ms(today), today), "Today");
        assert_eq!(day_label(ms(d(2026, 11, 18)), today), "Yesterday");
        assert_eq!(day_label(ms(d(2026, 11, 9)), today), "9 November");
        assert_eq!(day_label(ms(d(2025, 12, 31)), today), "31 December 2025");
    }

    #[test]
    fn highlight_holds_then_fades() {
        assert_eq!(highlight_alpha(Duration::ZERO), Some(0.3));
        assert!(highlight_alpha(HIGHLIGHT_HOLD + HIGHLIGHT_FADE / 2).is_some_and(|a| (a - 0.15).abs() < 1e-3));
        assert_eq!(highlight_alpha(HIGHLIGHT_HOLD + HIGHLIGHT_FADE), None);
    }
}
