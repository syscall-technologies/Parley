//! Main window: sign-in gate, left rail, list pane and conversation pane.

use crate::theme::{SPACE_HALF, SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_5, SPACE_6, SPACE_8};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, Bounds, Context, Div, Entity, FontWeight, Hsla, ListAlignment, ListState, Pixels,
    PromptLevel, SharedString, Window, deferred, div, list, prelude::*, pulsating_between, px, rems, rgb,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::menu::DropdownMenu;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme, Disableable, Icon, Selectable, Sizable, avatar::Avatar};
use gpui_kit_assets::IconName as Lucide;
use gpui_kit_assets::IconName;
use teams_core::Session;
use teams_core::activity::{self, Activity, Kind};
use teams_core::chat::Message;
use teams_core::csa::{Chat, LastMessage};
use teams_core::richtext::{self, Display};
use teams_core::cards;
use teams_core::presence::{self, Availability};
use teams_core::search::{MessageHit, PersonHit};

use crate::search::{Results, SearchTab};
use teams_core::session::http_client;
use tokio::sync::mpsc;

use crate::backend::{Backend, CallTarget, ChatOp, FolderOp, SidebarData, SyncError, UiEvent};
use crate::calendar::{CalendarView, JoinMeeting, OpenConversation};
use crate::call::{CallClosed, CallMinimized, CallSettings, CallView};
use crate::calls::CallsView;
use crate::chat_list::{self, Filter, Item, RowKind, Section};
use crate::conversation::{ConversationView, ForwardMessage, JumpMissed, MarkedUnread, OpenChatWith, OpenLink, format_time};
use crate::forward::{ForwardClosed, ForwardDialog, Forwarded};
use crate::saved::{OpenSaved, SavedView};
use crate::platform;
use crate::prejoin::{JoinNow, JoinOptions, PreJoinCancelled, PreJoinSettings, PreJoinView};
use crate::settings::{Accent, Backdrop, MessageLayout, Settings, ShareFrameRate, ShareResolution, ThemePref};
use crate::theme::{self, Zoom};
use crate::stats::StatsView;
use crate::team_pages::{CloseInfo, FilesView, InfoPanel, InfoSubject, JoinTeamsPage, TeamJoined};
use teams_media::audio::{AudioConfig, DeviceInfo, Sink, Source};

/// In rems, so rows grow with the zoom (64 px at 100 %).
const CHAT_ROW_HEIGHT: f32 = 4.;
/// Sidebar and list pane widths, in rems.
const SIDEBAR_W: f32 = 12.;
const SIDEBAR_COMPACT_W: f32 = 4.;
const LIST_W: f32 = 21.;
/// Like Teams: no input for this long reports you as Away.
const IDLE_AFTER_SECS: f64 = 5. * 60.;
const IDLE_CHECK_EVERY: Duration = Duration::from_secs(30);
/// The splash gives way after this even if the first chat list never arrives.
const SPLASH_MAX: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Activity,
    Chat,
    Calendar,
    Calls,
}

/// Startup splash until the first chat list (cached or synced) is ready.
fn render_splash(cx: &App) -> AnyElement {
    let theme = cx.theme();
    let pulse = |i: usize| {
        Animation::new(std::time::Duration::from_millis(1200))
            .repeat()
            .with_max_fps(30.)
            .with_easing(move |t| pulsating_between(0.25, 1.)((t + i as f32 * 0.2) % 1.))
    };
    let dot = |i: usize| {
        div()
            .size_2()
            .rounded_full()
            .bg(theme.primary)
            .with_animation(SharedString::from(format!("splash-dot-{i}")), pulse(i), |d, o| d.opacity(o))
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(SPACE_4)
        .bg(theme.background)
        .child(
            div()
                .size_16()
                .rounded_xl()
                .bg(rgb(0x5B5FC7))
                .flex()
                .items_center()
                .justify_center()
                .text_3xl()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(0xFFFFFF))
                .child("P")
                .with_animation("splash-mark", Animation::new(std::time::Duration::from_millis(1600)).repeat().with_max_fps(30.).with_easing(pulsating_between(0.7, 1.)), |d, o| d.opacity(o)),
        )
        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(crate::APP_NAME))
        .child(div().text_sm().text_color(theme.muted_foreground).child("Invoke the right of parley."))
        .child(div().flex().gap(SPACE_2).children((0..3).map(dot)))
        .into_any_element()
}

/// Orders sidebar results: each request takes a number, and a result older than one
/// already applied is dropped (a late resync must not undo a section change).
#[derive(Default)]
struct Latest {
    issued: u64,
    applied: u64,
}

impl Latest {
    fn issue(&mut self) -> u64 {
        self.issued += 1;
        self.issued
    }

    fn accept(&mut self, seq: u64) -> bool {
        let fresh = seq > self.applied;
        if fresh {
            self.applied = seq;
        }
        fresh
    }
}

enum State {
    SignedOut { busy: bool, error: Option<SharedString> },
    Ready(Arc<Backend>),
}

#[derive(Clone)]
struct ChatRow {
    id: String,
    name: SharedString,
    preview: SharedString,
    time: SharedString,
    unread: bool,
    muted: bool,
    /// Hidden with Hide (shown only with the "Show hidden chats" setting).
    hidden: bool,
    /// The other person in a 1:1 chat (for the presence dot).
    partner: Option<String>,
    /// In a user section (Favorites or custom): keeps its place, doesn't jump to the top.
    favorite: bool,
    /// The section (CSA folder id) it's in; `None` = "Chats".
    section: Option<String>,
    kind: RowKind,
    /// Title for the conversation pane (channels: "Team › Channel").
    title: SharedString,
    picture: RowPicture,
}

/// Dragged chat/channel row.
#[derive(Clone)]
struct DraggedRow {
    conv: String,
    section: Option<String>,
    name: SharedString,
}

struct DragPreview(SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div().px(SPACE_3).py(SPACE_1).rounded(px(6.)).bg(theme.background).border_1().border_color(theme.primary).shadow_md().text_sm().child(self.0.clone())
    }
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

/// Shown under the Screen sharing settings when they go past what Teams sends (docs/calling.md §15).
const SHARE_BEYOND_TEAMS_HINT: &str = "More than Teams itself sends (1080p, 30 fps). The meeting server accepts it, but viewers on slow connections or older devices may get a choppier picture, or none.";

pub struct Shell {
    state: State,
    tab: Tab,
    data: Option<SidebarData>,
    /// Section rows first (user order), then other chats by recency.
    chats: Vec<ChatRow>,
    sections: Vec<Section>,
    /// Teams and their channels in display order: (team id, channel ids).
    team_view: Vec<(String, Vec<String>)>,
    list_items: Vec<Item>,
    chat_list: ListState,
    expanded_teams: HashSet<String>,
    collapsed: HashSet<String>,
    filter: Filter,
    /// Name filter typed in the list's search box.
    list_query: String,
    /// People matching `list_query` (directory search, debounced).
    list_people: Vec<PersonHit>,
    /// Creating (`None`) or renaming (`Some(folder)`) a section.
    section_edit: Option<(Option<String>, Entity<InputState>)>,
    conversation: Option<Entity<ConversationView>>,
    syncing: bool,
    /// A resync was requested while one was running.
    resync_pending: bool,
    /// Sidebar syncs failed in a row with a network error (see `sync_retry_delay`).
    sync_retries: u32,
    online: bool,
    status: Option<SharedString>,
    /// Errors stay until dismissed; info messages fade after a few seconds.
    status_is_error: bool,
    /// Only exists while the resource bar is shown (it samples every 2 s).
    stats: Option<Entity<StatsView>>,
    /// Other people's presence by MRI: (availability, activity).
    presence: HashMap<String, (Availability, String)>,
    my_presence: Option<(Availability, String)>,
    status_menu_open: bool,
    idle: bool,
    settings: Settings,
    /// Activity feed, newest first.
    activities: Vec<Activity>,
    /// The chat list has been shown once (cached or synced); until then, the splash.
    loaded: bool,
    /// The main window is in front: the open chat counts as read only then.
    window_active: bool,
    sidebar_results: Latest,
    /// Items that arrived before this (ms) are read: Teams' "Mark all as read".
    activity_read_before: i64,
    activity_filter: ActivityFilter,
    /// Text filter (search icon in the Activity header).
    activity_search: Option<Entity<InputState>>,
    activity_query: String,
    activity_list: ListState,
    /// Indices into `activities` currently shown.
    activity_items: Vec<usize>,
    calendar: Option<Entity<CalendarView>>,
    /// Call history; made at sign-in for the missed-calls badge.
    calls: Option<Entity<CallsView>>,
    /// The call in progress (M11) and whether its screen is up (else a bar to return).
    call: Option<Entity<CallView>>,
    call_visible: bool,
    /// The call's own window, when calls open in one (`Settings::call_window`).
    call_window: Option<gpui::AnyWindowHandle>,
    /// `watch_window` runs for each main window; the quit hook is added once.
    quit_hooked: bool,
    /// The pre-join screen and the meeting it joins; it covers the window like the call screen.
    prejoin: Option<(Entity<PreJoinView>, teams_core::calling::MeetingRef)>,
    /// Settings → Devices: (inputs, outputs), listed when the page is first shown.
    audio_devices: Option<(Vec<DeviceInfo>, Vec<DeviceInfo>)>,
    /// Cameras for Settings → Devices, listed with the audio devices.
    cameras: Vec<DeviceInfo>,
    /// The device lists are being listed in the background (first Settings open).
    devices_loading: bool,
    search_input: Option<Entity<InputState>>,
    /// Top search bar and its suggestions dropdown.
    top_search: Option<Entity<InputState>>,
    suggestions: Vec<MessageHit>,
    suggestions_open: bool,
    /// Results page in the main area (`None` = normal view).
    search: Option<SearchResults>,
    /// The message each conversation's banner is about (a click opens it there).
    notified: HashMap<String, String>,
    /// Dev aid (`PARLEY_DEBUG_OPEN=jump:<q>`): open the first message hit once results arrive.
    debug_jump: bool,
    /// The open channel's Files tab (`None` = Posts).
    channel_files: Option<Entity<FilesView>>,
    /// Channel or team info at the right of the conversation.
    info_panel: Option<Entity<InfoPanel>>,
    /// "Join a team" in the main area.
    join_page: Option<Entity<JoinTeamsPage>>,
    /// Dev aid (`PARLEY_DEBUG_OPEN=tab:join`): open "Join a team" on the next frame (it needs the window).
    debug_join: bool,
    /// "Forward" was picked; the dialog is made at the next render (it needs the window).
    forward_request: Option<Message>,
    forward: Option<Entity<ForwardDialog>>,
    /// The Saved page in the main area (avatar menu → Saved).
    saved: Option<Entity<SavedView>>,
}

/// Full search results page (top search bar, Enter).
struct SearchResults {
    query: String,
    tab: SearchTab,
    loading: bool,
    results: Results,
    error: Option<SharedString>,
}

#[derive(Clone, Copy, PartialEq)]
enum ActivityFilter {
    All,
    Unread,
    Mentions,
    TagMentions,
}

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
            sections: Vec::new(),
            team_view: Vec::new(),
            collapsed: HashSet::new(),
            filter: Filter::All,
            list_query: String::new(),
            list_people: Vec::new(),
            section_edit: None,
            conversation: None,
            syncing: false,
            resync_pending: false,
            sync_retries: 0,
            online: false,
            status: None,
            status_is_error: false,
            stats: Some(cx.new(StatsView::new)),
            presence: HashMap::new(),
            my_presence: None,
            status_menu_open: false,
            idle: false,
            settings: Settings::default(),
            activities: Vec::new(),
            loaded: false,
            window_active: true,
            sidebar_results: Latest::default(),
            activity_read_before: 0,
            activity_filter: ActivityFilter::All,
            activity_search: None,
            activity_query: String::new(),
            activity_list: ListState::new(0, ListAlignment::Top, px(600.)),
            activity_items: Vec::new(),
            calendar: None,
            calls: None,
            call: None,
            call_visible: false,
            call_window: None,
            quit_hooked: false,
            prejoin: None,
            audio_devices: None,
            cameras: Vec::new(),
            devices_loading: false,
            search_input: None,
            top_search: None,
            suggestions: Vec::new(),
            suggestions_open: false,
            debug_jump: false,
            channel_files: None,
            info_panel: None,
            join_page: None,
            debug_join: false,
            forward_request: None,
            forward: None,
            saved: None,
            search: None,
            notified: HashMap::new(),
        };
        // Clicking a notification opens its chat or channel at the message (the tag is the
        // conversation id), bringing the window back if it was closed to the menu bar.
        let weak = cx.entity().downgrade();
        cx.on_system_notification_response(move |response, cx| {
            crate::show_main_window(cx);
            if let Some(shell) = weak.upgrade() {
                shell.update(cx, |shell, cx| shell.notification_clicked(response.tag.to_string(), cx));
            }
        });
        #[cfg(target_os = "linux")]
        if let Some(mut clicks) = crate::notify::clicks() {
            cx.spawn(async move |this, cx| {
                while let Some(conv) = clicks.recv().await {
                    let _ = cx.update(crate::show_main_window);
                    if this.update(cx, |shell, cx| shell.notification_clicked(conv, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        // ⌘= / ⌘- / ⌘0 (main.rs) set the global zoom; keep it in the settings. A `PARLEY_DEBUG_ZOOM` run never saves it.
        cx.observe_global::<Zoom>(|shell, cx| {
            // Row heights were measured at the old size.
            shell.chat_list.remeasure();
            shell.activity_list.remeasure();
            if let Some(c) = &shell.conversation {
                c.read(cx).remeasure();
            }
            let zoom = Zoom::current(cx).0;
            if zoom == shell.settings.zoom || std::env::var_os("PARLEY_DEBUG_ZOOM").is_some() {
                return;
            }
            shell.settings.zoom = zoom;
            if let Some(backend) = shell.backend() {
                backend.save_settings(&shell.settings);
            }
        })
        .detach();
        // Dev aid for screenshots: the welcome screen, without reading or touching the session.
        if std::env::var_os("PARLEY_DEBUG_SIGNED_OUT").is_some() {
            return shell;
        }
        match Session::restore(http_client()) {
            Ok(session) => shell.start(session, cx),
            Err(teams_core::Error::NotLoggedIn) => {}
            Err(e) => shell.state = State::SignedOut { busy: false, error: Some(e.to_string().into()) },
        }
        shell
    }

    /// Read receipts and unread state follow whether the window is in front.
    pub fn watch_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.window_active = window.is_window_active();
        cx.observe_window_activation(window, |shell, window, cx| shell.set_window_active(window.is_window_active(), cx)).detach();
        // A call is always left, whatever ends the app: closing the window or quitting. A call
        // in its own window goes on: the main window only hides (the Dock or menu bar icon brings it back).
        let shell = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let Some(shell) = shell.upgrade() else { return true };
            if shell.read(cx).call_window.is_some() {
                crate::platform::hide_window(window);
                return false;
            }
            shell.read(cx).leave_call_blocking(cx);
            true
        });
        if !std::mem::replace(&mut self.quit_hooked, true) {
            cx.on_app_quit(|shell, cx| {
                shell.leave_call_blocking(cx);
                async {}
            })
            .detach();
        }
    }

    /// The call window was closed: it leaves the call, as in Teams, and its frame is kept for the next one.
    pub fn call_window_closed(&mut self, frame: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.call_window = None;
        log::info!("call: call window closed, leaving");
        self.update_settings(cx, |s| s.call_window_bounds = Some(crate::call_window::frame(frame)));
        self.leave_call(cx);
    }

    /// Brings the call's window to the front (call bar, Window menu); false without one.
    pub fn show_call_window(&self, cx: &mut App) -> bool {
        let Some(window) = self.call_window else { return false };
        log::info!("call: call window to the front");
        window.update(cx, |_, window, _| window.activate_window()).is_ok()
    }

    /// Leaves the running call, if any (menu bar icon).
    pub fn leave_call(&mut self, cx: &mut Context<Self>) {
        if let Some(call) = &self.call {
            call.update(cx, |call, cx| call.leave(cx));
        }
    }

    /// What the menu bar icon shows.
    pub fn tray_state(&self, cx: &App) -> crate::tray::State {
        crate::tray::State {
            status: matches!(self.state, State::Ready(_)).then(|| self.my_presence.as_ref().map(|(a, _)| *a)).flatten(),
            unread: self.unread_count(),
            in_call: self.call.as_ref().is_some_and(|call| !call.read(cx).ended()),
            signed_in: matches!(self.state, State::Ready(_)),
        }
    }

    fn leave_call_blocking(&self, cx: &App) {
        if let Some(call) = &self.call {
            call.read(cx).leave_blocking();
        }
    }

    /// Starts a call with the saved devices and shows its screen. One call at a time.
    fn start_call(&mut self, target: CallTarget, title: SharedString, join: JoinOptions, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        let opened = std::time::Instant::now();
        if self.call.is_some() {
            if !self.show_call_window(cx) {
                self.call_visible = true;
            }
            cx.notify();
            return;
        }
        let processing = self.settings.audio_processing();
        let mut audio = AudioConfig { source: Source::Mic(self.settings.mic_device.clone()), sink: Sink::Speaker(self.settings.speaker_device.clone()), processing };
        // Dev aid for automated runs: a test tone or silence out, nothing played, never the mic.
        match std::env::var("PARLEY_DEBUG_CALL_AUDIO").as_deref() {
            Ok("tone") => audio = AudioConfig { source: Source::Tone, sink: Sink::Discard, processing },
            Ok("silence") => audio = AudioConfig { source: Source::Silence, sink: Sink::Discard, processing },
            _ => {}
        }
        // A meeting's chat, for the in-call Chat panel, and its organiser.
        let chat = match &target {
            CallTarget::Meeting(m) => Some((m.thread_id.clone(), self.members(&m.thread_id), format!("8:orgid:{}", m.organizer_id))),
            _ => None,
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let controls = std::sync::Arc::new(teams_media::audio::Controls::default());
        controls.volume.store(self.settings.speaker_volume, std::sync::atomic::Ordering::Relaxed);
        controls.mute_cue.store(self.settings.mute_sound, std::sync::atomic::Ordering::Relaxed);
        let handle = backend.start_call(target, audio, controls, join.muted, self.settings.share_quality(), self.settings.camera_device.clone(), tx);
        let view = cx.new(|cx| CallView::new(backend, handle, rx, title, join, self.settings.clone(), cx));
        if let Some((thread, members, organizer)) = chat {
            view.update(cx, |call, _| {
                call.set_chat(thread, members);
                call.organizer = Some(organizer);
            });
        }
        // Devices and audio processing picked in the call's menus.
        cx.subscribe(&view, |shell, _, CallSettings(new): &CallSettings, cx| {
            shell.update_settings(cx, |s| {
                (s.mic_device, s.speaker_device, s.camera_device) = (new.mic_device.clone(), new.speaker_device.clone(), new.camera_device.clone());
                (s.echo_cancellation, s.noise_suppression) = (new.echo_cancellation, new.noise_suppression);
                s.speaker_volume = new.speaker_volume;
                s.camera_effects = new.camera_effects.clone();
            })
        })
        .detach();
        cx.subscribe(&view, |shell, _, _: &CallClosed, cx| {
            shell.call = None;
            shell.call_visible = false;
            // Left from the call screen or the bar: the window goes with the call.
            if let Some(window) = shell.call_window.take() {
                let frame = window.update(cx, |_, window, _| {
                    let frame = window.window_bounds().get_bounds();
                    window.remove_window();
                    frame
                });
                if let Ok(frame) = frame {
                    shell.update_settings(cx, |s| s.call_window_bounds = Some(crate::call_window::frame(frame)));
                }
            }
            cx.notify();
        })
        .detach();
        cx.subscribe(&view, |shell, _, _: &CallMinimized, cx| {
            shell.call_visible = false;
            // Back to chats from a call window: the main window comes to the front.
            if shell.call_window.is_some() {
                cx.defer(crate::show_main_window);
            }
            cx.notify();
        })
        .detach();
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        // `PARLEY_DEBUG_CALL_WINDOW=off|on` overrides the setting (private instances must not change Boss's).
        let separate = match std::env::var("PARLEY_DEBUG_CALL_WINDOW").as_deref() {
            Ok("off") => false,
            Ok("on") => true,
            _ => self.settings.call_window,
        };
        if separate {
            self.call_window = crate::call_window::open(view.clone(), cx.entity().downgrade(), self.settings.call_window_bounds, cx);
        }
        self.call = Some(view);
        self.call_visible = self.call_window.is_none();
        log::info!(target: "join", "call screen opened in {} ms", opened.elapsed().as_millis());
        cx.notify();
    }

    /// The dev meeting (`PARLEY_DEBUG_OPEN=call:dev` / `prejoin:dev`) through [`Self::join_meeting`].
    fn join_dev_meeting(&mut self, title: SharedString, source: &str, prejoin: bool, cx: &mut Context<Self>) {
        match self.backend().and_then(|b| crate::call::dev_meeting(&b)) {
            Some(m) => self.join_meeting(m, title, source, prejoin, cx),
            None => self.notify_error("No dev test meeting (run probe call dev-meeting-restore)", cx),
        }
    }

    /// Every in-app join goes through here and logs what asked for it (`source`), with our own
    /// frames of the call stack in debug builds. `prejoin`: the pre-join screen first (Join
    /// buttons, meeting links); without it the call starts at once, unmuted with the camera off (`call:dev`).
    fn join_meeting(&mut self, m: teams_core::calling::MeetingRef, title: SharedString, source: &str, prejoin: bool, cx: &mut Context<Self>) {
        log::info!("call: join requested by {source}");
        #[cfg(debug_assertions)]
        {
            let trace = std::backtrace::Backtrace::force_capture().to_string();
            let frames: Vec<&str> = trace.lines().map(str::trim).filter(|l| l.contains("parley::")).take(8).collect();
            log::info!("call: join stack: {}", frames.join(" < "));
        }
        if prejoin && self.call.is_none() {
            self.open_prejoin(m, title, cx);
        } else {
            self.start_call(CallTarget::Meeting(m), title, JoinOptions::default(), cx);
        }
    }

    fn open_prejoin(&mut self, meeting: teams_core::calling::MeetingRef, title: SharedString, cx: &mut Context<Self>) {
        if self.prejoin.is_some() {
            return;
        }
        if let Some(b) = self.backend() {
            b.prepare_call();
        }
        let settings = self.settings.clone();
        let view = cx.new(|cx| PreJoinView::new(title.clone(), settings, cx));
        cx.subscribe(&view, |shell, _, e: &PreJoinSettings, cx| {
            let new = e.0.clone();
            shell.update_settings(cx, |s| *s = new);
        })
        .detach();
        cx.subscribe(&view, move |shell, _, e: &JoinNow, cx| {
            if let Some((_, m)) = shell.prejoin.take() {
                shell.start_call(CallTarget::Meeting(m), title.clone(), e.0, cx);
            }
        })
        .detach();
        cx.subscribe(&view, |shell, _, _: &PreJoinCancelled, cx| {
            if let Some(b) = shell.backend() {
                b.unprepare_call();
            }
            shell.prejoin = None;
            cx.notify();
        })
        .detach();
        self.prejoin = Some((view, meeting));
        cx.notify();
    }

    fn set_window_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.window_active = active;
        // A call in its own window follows that window instead.
        if let Some(call) = self.call.clone().filter(|_| self.call_window.is_none()) {
            call.update(cx, |call, cx| call.set_window_active(active, cx));
        }
        let Some(view) = self.conversation.clone() else { return };
        view.update(cx, |view, _| view.set_window_active(active));
        // Back in front: the open chat is being read again.
        let conv = view.read(cx).conv().to_string();
        if active && let Some(row) = self.chats.iter_mut().find(|r| r.id == conv && r.unread) {
            row.unread = false;
            self.rebuild_list();
            self.update_badge();
            cx.notify();
        }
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
        backend.exit_on_signal();
        // Re-render the open conversation whenever a downloaded image arrives, and free the GPU
        // textures of images the cache evicted to make room.
        let images = backend.images();
        cx.spawn(async move |this, cx| {
            while image_rx.recv().await.is_some() {
                while image_rx.try_recv().is_ok() {}
                let alive = this.update(cx, |shell, cx| {
                    images.take_released().into_iter().for_each(|img| cx.drop_image(img, None));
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
        crate::self_view::apply_effects(&crate::self_view::debug_effects().unwrap_or_else(|| self.settings.camera_effects.clone()));
        // `PARLEY_DEBUG_ZOOM=<percent>` overrides the saved zoom (screenshots).
        let zoom = std::env::var("PARLEY_DEBUG_ZOOM").ok().and_then(|z| z.parse().ok()).unwrap_or(self.settings.zoom);
        Zoom(zoom).apply(cx);
        self.apply_look(cx);
        self.settings.message_layout.apply(cx);
        // `PARLEY_DEBUG_ANIMATIONS=on|off` overrides it (screenshots, without touching saved settings).
        let animations = match std::env::var("PARLEY_DEBUG_ANIMATIONS").as_deref() {
            Ok("on") => true,
            Ok("off") => false,
            _ => self.settings.animations,
        };
        cx.set_global(crate::settings::Animations(animations));
        if !self.settings.show_resource_bar {
            self.stats = None;
        }
        self.state = State::Ready(backend.clone());
        if let Some(data) = backend.cached_sidebar() {
            self.set_data(data, &backend.me);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SPLASH_MAX).await;
            let _ = this.update(cx, |shell, cx| {
                if !shell.loaded {
                    shell.loaded = true;
                    cx.notify();
                }
            });
        })
        .detach();
        let mut events = backend.start_realtime();
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                if this.update(cx, |shell, cx| shell.on_event(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        // Auto-away: report idle/active to the presence service when it changes, until signed out.
        let idle_backend = backend.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(IDLE_CHECK_EVERY).await;
                let idle = platform::idle_seconds() >= IDLE_AFTER_SECS;
                let alive = this.update(cx, |shell, _| {
                    if !shell.backend().is_some_and(|b| Arc::ptr_eq(&b, &idle_backend)) {
                        return false;
                    }
                    if shell.idle != idle {
                        shell.idle = idle;
                        idle_backend.report_idle(idle);
                    }
                    true
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        // Dev aid: `PARLEY_DEBUG_NOTIFY=1` posts the newest cached message from someone else as a
        // real banner (a click opens it); `=<conversation id>` takes it from that chat.
        if let Ok(which) = std::env::var("PARLEY_DEBUG_NOTIFY") {
            let found = self.chats.iter().filter(|r| which == "1" || r.id == which).find_map(|r| {
                let m = backend.cached_window(&r.id, 30).into_iter().rev().find(|m| {
                    !m.sender_mri().ends_with(&backend.me) && !m.is_deleted() && m.message_type == "RichText/Html"
                })?;
                Some((r.clone(), m))
            });
            match found {
                // Later, so it isn't queued behind banners other apps show at launch.
                Some((row, m)) => cx
                    .spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(8)).await;
                        let _ = this.update(cx, |shell, cx| shell.notify_message(&row, &m, cx));
                    })
                    .detach(),
                None => log::warn!("PARLEY_DEBUG_NOTIFY: no cached message from someone else"),
            }
        }
        self.state = State::Ready(backend);
        // Dev aid for screenshots without Accessibility access: real input events through gpui,
        // e.g. `PARLEY_DEBUG_CLICKS="wait:12;move:400,300;right:400,300;key:escape"` (points from the
        // window's top-left, as the content runs under the transparent title bar; steps are 1.5 s apart after sign-in;
        // `press:x,y` clicks without moving the pointer there first; `drag:x1,y1,x2,y2` selects text;
        // `scroll:x,y,dy` scrolls by dy points, positive up; `file:x,y,path[|path…]` drags files in
        // from Finder and holds them there, `release:x,y` drops them; `drop:x,y,path[|path…]` drops them 0.2 s
        // later: a frame must mark the target hovered, and a real pointer move in a longer gap moves it away).
        if let Ok(spec) = std::env::var("PARLEY_DEBUG_CLICKS") {
            let spec: &'static str = spec.leak(); // `Keystroke::parse` wants 'static; read once
            cx.spawn(async move |_, cx| {
                for step in spec.split(';').map(str::trim) {
                    let (kind, arg) = step.split_once(':').unwrap_or((step, ""));
                    let point = arg.split_once(',').and_then(|(x, y)| Some(gpui::point(px(x.parse().ok()?), px(y.parse().ok()?))));
                    let wait = if kind == "wait" { arg.parse().unwrap_or(1.) } else { 1.5 };
                    cx.background_executor().timer(Duration::from_secs_f32(wait)).await;
                    let inputs: Vec<gpui::PlatformInput> = match (kind, point) {
                        ("move", Some(position)) => vec![gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, ..Default::default() })],
                        ("left" | "right", Some(position)) => {
                            let button = if kind == "left" { gpui::MouseButton::Left } else { gpui::MouseButton::Right };
                            vec![
                                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, ..Default::default() }),
                                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position, click_count: 1, ..Default::default() }),
                                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position, click_count: 1, ..Default::default() }),
                            ]
                        }
                        // Down and up with no pointer move, like gpui's accessibility press.
                        ("press", Some(position)) => vec![
                            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button: gpui::MouseButton::Left, position, click_count: 1, ..Default::default() }),
                            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button: gpui::MouseButton::Left, position, click_count: 1, ..Default::default() }),
                        ],
                        ("drag", _) => match arg.split(',').map(|v| v.parse().map(px)).collect::<Result<Vec<_>, _>>().as_deref() {
                            Ok(&[x1, y1, x2, y2]) => {
                                let (from, to, button) = (gpui::point(x1, y1), gpui::point(x2, y2), gpui::MouseButton::Left);
                                vec![
                                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: from, ..Default::default() }),
                                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position: from, click_count: 1, ..Default::default() }),
                                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: to, pressed_button: Some(button), ..Default::default() }),
                                    gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position: to, click_count: 1, ..Default::default() }),
                                ]
                            }
                            _ => Vec::new(),
                        },
                        ("scroll", _) => match arg.split(',').map(|v| v.parse().map(px)).collect::<Result<Vec<_>, _>>().as_deref() {
                            Ok(&[x, y, dy]) => vec![gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                                position: gpui::point(x, y),
                                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), dy)),
                                ..Default::default()
                            })],
                            _ => Vec::new(),
                        },
                        ("file" | "drop", _) => match arg.splitn(3, ',').collect::<Vec<_>>().as_slice() {
                            [x, y, paths] => match (x.parse(), y.parse()) {
                                (Ok(x), Ok(y)) => {
                                    let position = gpui::point(px(x), px(y));
                                    let paths = gpui::ExternalPaths(paths.split('|').map(Into::into).collect());
                                    vec![gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Entered { position, paths })]
                                }
                                _ => Vec::new(),
                            },
                            _ => Vec::new(),
                        },
                        ("release", Some(position)) => vec![
                            gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Pending { position }),
                            gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Submit { position }),
                        ],
                        ("key", _) => gpui::Keystroke::parse(arg)
                            .map(|keystroke| vec![gpui::PlatformInput::KeyDown(gpui::KeyDownEvent { keystroke, is_held: false, prefer_character_input: false })])
                            .unwrap_or_default(),
                        _ => Vec::new(),
                    };
                    let dispatch = |inputs: Vec<gpui::PlatformInput>, cx: &mut gpui::AsyncApp| {
                        let _ = cx.update(|cx| {
                            let Some(window) = crate::main_window(cx) else { return };
                            let _ = window.update(cx, |_, window, cx| {
                                for input in inputs {
                                    window.dispatch_event(input, cx);
                                }
                            });
                        });
                    };
                    dispatch(inputs, cx);
                    let drop_at = arg.splitn(3, ',').map(|v| v.parse().map(px)).take(2).collect::<Result<Vec<_>, _>>();
                    if let ("drop", Ok(&[x, y])) = (kind, drop_at.as_deref()) {
                        let position = gpui::point(x, y);
                        cx.background_executor().timer(Duration::from_millis(200)).await;
                        dispatch(vec![gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Submit { position })], cx);
                    }
                }
            })
            .detach();
        }
        // Dev aid for screenshots/tests: open the n-th chat, a conversation id, `tab:<name>`,
        // `tab:saved`, `jump:<query>` (first message hit), `suggest:<query>` (results + dropdown), `activity:<n>`
        // or `link:<Teams deep link>` (as if clicked in a message).
        if let Ok(target) = std::env::var("PARLEY_DEBUG_OPEN") {
            let tab = match target.as_str() {
                "tab:activity" => Some(Tab::Activity),
                "tab:teams" => Some(Tab::Chat),
                "tab:calendar" => Some(Tab::Calendar),
                "tab:calls" => Some(Tab::Calls),
                "tab:join" => {
                    self.debug_join = true;
                    None
                }
                "tab:settings" => {
                    cx.defer(crate::settings_window::open);
                    None
                }
                "tab:saved" => {
                    self.open_saved(cx);
                    None
                }
                _ => None,
            };
            if let Some(tab) = tab {
                self.tab = tab;
            }
            if let Some(f) = target.strip_prefix("filter:") {
                self.filter = match f {
                    "unread" => Filter::Unread,
                    "channels" => Filter::Channels,
                    "chats" => Filter::Chats,
                    "meetings" => Filter::Meetings,
                    _ => Filter::All,
                };
                self.rebuild_list();
            } else if let Some(q) = target.strip_prefix("search:") {
                self.run_search(q.to_string(), cx);
            } else if let Some(q) = target.strip_prefix("suggest:") {
                // Results page with the suggestions dropdown open over it (z-order check).
                self.run_search(q.to_string(), cx);
                if let Some(b) = self.backend() {
                    let task = b.suggest(q.to_string());
                    cx.spawn(async move |this, cx| {
                        let hits = task.await.ok().and_then(|r| r.ok()).unwrap_or_default();
                        let _ = this.update(cx, |shell, cx| {
                            shell.suggestions_open = !hits.is_empty();
                            shell.suggestions = hits;
                            cx.notify();
                        });
                    })
                    .detach();
                }
            } else if let Some(what) = target.strip_prefix("call:") {
                // `call:echo` (test call) or `call:dev` (the dev meeting); left after 60 s,
                // so a killed screenshot instance never leaves a call behind. `call:dev:<n>`:
                // n calls in a row, each after 90 s idle (memory checks across calls in one process).
                // `call:dev:close`: the call window is closed after 40 s, as with its red button.
                let close = what.ends_with(":close");
                let (what, cycles) = what.split_once(':').map_or((what, 1), |(w, n)| (w, n.parse().unwrap_or(1).clamp(1, 5)));
                let what = what.to_string();
                cx.spawn(async move |this, cx| {
                    for _ in 0..cycles {
                        if cycles > 1 {
                            cx.background_executor().timer(Duration::from_secs(90)).await;
                        }
                        let joined = this.update(cx, |shell, cx| {
                            if what == "dev" {
                                shell.join_dev_meeting(crate::call::DEV_MEETING_TITLE.into(), "PARLEY_DEBUG_OPEN=call:dev", false, cx);
                            } else {
                                shell.start_call(CallTarget::EchoTest, "Test call".into(), JoinOptions::default(), cx);
                            }
                        });
                        if joined.is_err() {
                            break;
                        }
                        if close {
                            cx.background_executor().timer(Duration::from_secs(40)).await;
                            let _ = this.update(cx, |shell, cx| {
                                if let Some(w) = shell.call_window {
                                    let _ = w.update(cx, |_, window, _| crate::platform::perform_close(window));
                                }
                            });
                        }
                        cx.background_executor().timer(Duration::from_secs(60)).await;
                        let _ = this.update(cx, |shell, cx| {
                            if let Some(c) = &shell.call {
                                c.update(cx, |c, _| c.leave_blocking());
                            }
                        });
                    }
                })
                .detach();
            } else if let Some(what) = target.strip_prefix("prejoin:dev") {
                // The dev meeting's pre-join screen. `prejoin:dev:join`: camera on and mic off
                // there, Join now after 8 s, left after 60 s (the choices carried into the call).
                self.join_dev_meeting(crate::call::DEV_MEETING_TITLE.into(), "PARLEY_DEBUG_OPEN=prejoin:dev", true, cx);
                if what == ":join" {
                    if let Some((p, _)) = &self.prejoin {
                        p.update(cx, |p, cx| {
                            p.toggle_camera(cx);
                            p.toggle_mic(cx);
                        });
                    }
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(8)).await;
                        let _ = this.update(cx, |shell, cx| {
                            if let Some((p, _)) = shell.prejoin.clone() {
                                p.update(cx, |p, cx| p.join_now(cx));
                            }
                        });
                        cx.background_executor().timer(Duration::from_secs(60)).await;
                        let _ = this.update(cx, |shell, cx| {
                            if let Some(c) = &shell.call {
                                c.update(cx, |c, _| c.leave_blocking());
                            }
                        });
                    })
                    .detach();
                }
            } else if let Some(q) = target.strip_prefix("jump:") {
                self.debug_jump = true;
                self.run_search(q.to_string(), cx);
            } else if let Some(id) = target.strip_prefix("files:") {
                // A channel's Files tab, `info:<channel id>` its info, `teaminfo:<team id>`, `tab:join`.
                let title = self.data.as_ref().and_then(|d| d.sidebar.channel(id)).map_or(id.to_string(), |(_, c)| c.display_name.clone());
                self.open(id.to_string(), title.into(), cx);
                self.show_channel_files(true, cx);
            } else if let Some(id) = target.strip_prefix("info:") {
                let title = self.data.as_ref().and_then(|d| d.sidebar.channel(id)).map_or(id.to_string(), |(_, c)| c.display_name.clone());
                self.open(id.to_string(), title.into(), cx);
                self.toggle_channel_info(cx);
            } else if let Some(id) = target.strip_prefix("teaminfo:") {
                self.show_team_info(id, cx);
            } else if let Some(name) = target.strip_prefix("expand:") {
                // Expands the teams whose name contains `name`, under the Channels filter (Teams tree screenshots).
                let ids: Vec<String> = self.data.iter().flat_map(|d| &d.sidebar.teams).filter(|t| t.display_name.contains(name)).map(|t| t.id.clone()).collect();
                self.expanded_teams.extend(ids);
                self.filter = Filter::Channels;
                self.rebuild_list();
                if let Some(ix) = self.list_items.iter().position(|i| matches!(i, Item::Header { key, .. } if key == chat_list::TEAMS_KEY)) {
                    self.chat_list.scroll_to(gpui::ListOffset { item_ix: ix, offset_in_item: px(0.) });
                }
            } else if let Some(url) = target.strip_prefix("link:") {
                self.open_link(url, cx);
            } else if let Some(n) = target.strip_prefix("activity:") {
                // Opens the n-th cached Activity item's source without marking it read.
                self.tab = Tab::Activity;
                if let Some(b) = self.backend() {
                    self.set_activities(&b.cached_window(activity::FEED, 100));
                }
                if let Some(a) = n.parse::<usize>().ok().and_then(|n| self.activities.get(n)).cloned() {
                    self.open_activity_source(&a, cx);
                }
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
        self.load_calls(cx);
    }

    fn load_calls(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        let view = cx.new(|cx| CallsView::new(backend, cx));
        cx.subscribe(&view, |shell, _, e: &OpenConversation, cx| {
            shell.tab = Tab::Chat;
            shell.open(e.id.clone(), e.title.clone(), cx);
        })
        .detach();
        cx.subscribe(&view, |shell, _, e: &OpenChatWith, cx| shell.open_chat_with(&e.0, cx)).detach();
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        if self.tab == Tab::Calls {
            view.update(cx, |v, cx| v.mark_seen(cx));
        }
        self.calls = Some(view);
    }

    /// Activity feed: cache first, then the server.
    fn load_activity(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        self.activity_read_before = self.activity_read_before.max(backend.cached_activity_read_before());
        self.set_activities(&backend.cached_window(activity::FEED, 100));
        let task = backend.sync_messages(activity::FEED.to_string(), 100);
        let read_before = backend.activity_read_before();
        cx.spawn(async move |this, cx| {
            if let Ok(Some(ms)) = read_before.await {
                let _ = this.update(cx, |shell, _| shell.activity_read_before = shell.activity_read_before.max(ms));
            }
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
        for a in &mut list {
            a.is_read |= a.at_ms < self.activity_read_before;
        }
        list.sort_by(|a, b| b.at_ms.cmp(&a.at_ms));
        self.activities = list;
        self.rebuild_activity();
    }

    fn rebuild_activity(&mut self) {
        let q = self.activity_query.to_lowercase();
        self.activity_items = self
            .activities
            .iter()
            .enumerate()
            .filter(|(_, a)| match self.activity_filter {
                ActivityFilter::All => true,
                ActivityFilter::Unread => !a.is_read,
                ActivityFilter::Mentions => matches!(a.kind, Kind::Mention | Kind::GroupMention),
                ActivityFilter::TagMentions => a.kind == Kind::TagMention,
            })
            .filter(|(_, a)| {
                q.is_empty()
                    || [&a.actor, &a.summary, &a.preview].iter().any(|t| t.to_lowercase().contains(&q))
                    || a.location.as_ref().is_some_and(|l| l.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
        self.activity_list.reset(self.activity_items.len());
    }

    fn mark_all_activity_read(&mut self, cx: &mut Context<Self>) {
        self.activity_read_before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        for a in &mut self.activities {
            a.is_read = true;
        }
        if let Some(b) = self.backend() {
            b.mark_activity_read();
        }
        self.rebuild_activity();
        cx.notify();
    }

    fn toggle_activity_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.activity_search.take().is_some() {
            self.activity_query.clear();
            self.rebuild_activity();
        } else {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter activity"));
            input.update(cx, |i, cx| i.focus(window, cx));
            cx.subscribe_in(&input, window, |shell, input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    shell.activity_query = input.read(cx).value().trim().to_string();
                    shell.rebuild_activity();
                    cx.notify();
                }
            })
            .detach();
            self.activity_search = Some(input);
        }
        cx.notify();
    }

    /// "Team › Channel" or "Chat with …", like Teams.
    fn activity_location(&self, a: &Activity) -> Option<String> {
        let thread = a.thread_id.as_deref()?;
        if let Some((team, channel)) = self.data.as_ref().and_then(|d| d.sidebar.channel(thread)) {
            return Some(format!("{} › {}", team.display_name, channel.display_name));
        }
        if let Some(row) = self.chats.iter().find(|r| r.id == thread) {
            return Some(if row.kind == RowKind::Meeting { row.name.to_string() } else { format!("Chat with {}", row.name) });
        }
        a.location.clone()
    }

    fn open_activity(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(a) = self.activities.get(ix) else { return };
        if !a.is_read {
            if let Some(b) = self.backend() {
                b.mark_activity_item_read(a.id.clone());
            }
        }
        let Some(a) = self.activities.get_mut(ix) else { return };
        a.is_read = true;
        let a = a.clone();
        if self.activity_filter == ActivityFilter::Unread {
            self.rebuild_activity();
        }
        self.open_activity_source(&a, cx);
    }

    /// Opens an Activity item's chat or channel at its message.
    fn open_activity_source(&mut self, a: &Activity, cx: &mut Context<Self>) {
        let Some(thread) = a.thread_id.clone() else { return };
        let fallback = a.location.clone().unwrap_or_else(|| a.actor.clone());
        let title = self.thread_title(&thread).unwrap_or_else(|| fallback.into());
        self.open(thread.clone(), title, cx);
        if let Some(id) = a.message_id.clone() {
            self.jump_to(&thread, id, None, cx);
        }
    }

    /// A banner was clicked: its chat or channel, scrolled to the message it was about.
    fn notification_clicked(&mut self, conv: String, cx: &mut Context<Self>) {
        log::debug!("notification clicked: {conv}");
        self.search = None;
        if conv == teams_core::calls::CALL_LOGS {
            self.tab = Tab::Calls;
            return cx.notify();
        }
        self.tab = Tab::Chat;
        let title = self.thread_title(&conv).unwrap_or_default();
        self.open(conv.clone(), title, cx);
        if let Some(id) = self.notified.remove(&conv) {
            self.jump_to(&conv, id, None, cx);
        }
        cx.notify();
    }

    /// Posts a banner for `message` in `conv` from `sender`, unless Do not disturb is on or the
    /// conversation is open in the front window (callers check mute and settings).
    fn post_notice(&mut self, conv: &str, message: &str, sender: (Option<&str>, &str), lines: [String; 3], cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        let dnd = self.my_presence.as_ref().is_some_and(|(a, _)| *a == Availability::DoNotDisturb);
        let looking = self.window_active && self.conversation.as_ref().is_some_and(|c| c.read(cx).conv() == conv);
        if dnd || looking || !self.settings.notifications {
            return log::debug!("notification for {conv} held back (do not disturb {dnd}, open {looking}, on {})", self.settings.notifications);
        }
        let (mri, name) = sender;
        let picture = mri.and_then(|m| backend.avatar_file(m, name));
        match message {
            "" => self.notified.remove(conv),
            id => self.notified.insert(conv.to_string(), id.to_string()),
        };
        let image = picture.or_else(|| crate::notify::initials_png(name));
        let [title, subtitle, body] = lines;
        crate::notify::post(crate::notify::Notice { conv: conv.into(), title, subtitle, body, image }, cx);
    }

    /// A chat message's banner, laid out like Teams': a 1:1 chat as the sender and the text, a
    /// group chat or meeting as its name and "First name: text".
    fn notify_message(&mut self, row: &ChatRow, message: &teams_core::chat::Message, cx: &mut Context<Self>) {
        let sender = message.display_name.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| row.name.to_string());
        let names = self.data.as_ref().map(|d| &d.names);
        let text = crate::notify::message_text(message, &|mri| names.and_then(|n| n.get(mri).cloned()));
        let (title, body) = crate::notify::chat_lines(row.partner.is_none().then_some(row.name.as_ref()), &sender, &text);
        self.post_notice(&row.id, &message.id, (Some(message.sender_mri()), &sender), [title, String::new(), body], cx);
    }

    /// Activity feed items that Teams shows as banners by default: reactions to our messages,
    /// missed calls, and in channels @mentions, replies in threads we're in and followed posts
    /// (chat messages, mentions included, already got their own banner).
    fn notify_activity(&mut self, message: &teams_core::chat::Message, cx: &mut Context<Self>) {
        let Some(a) = Activity::from_message(message) else { return };
        let Some(backend) = self.backend() else { return };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let (Some(thread), false) = (a.thread_id.clone(), a.is_read || now - a.at_ms > 120_000) else { return };
        if a.actor_mri.as_deref().is_some_and(|m| m.ends_with(&backend.me)) {
            return;
        }
        let chat = self.chats.iter().find(|r| r.id == thread && r.kind != RowKind::Channel);
        let mention = matches!(a.kind, Kind::Mention | Kind::GroupMention | Kind::TagMention);
        let wanted = match a.kind {
            Kind::Reaction(_) | Kind::Call => true,
            Kind::Mention | Kind::GroupMention | Kind::TagMention | Kind::Reply | Kind::Post => chat.is_none(),
            Kind::Meeting | Kind::Other => false,
        };
        if !wanted || chat.is_some_and(|r| r.muted) || (self.settings.notify_mentions_only && !mention && a.kind != Kind::Call) {
            return;
        }
        let title = crate::notify::activity_title(&a.kind, &a.actor, &a.summary);
        let body = if a.kind == Kind::Call { "Missed call".to_string() } else { a.preview.clone() };
        // Teams: "Team > Channel", or "Chat with …" for reactions in chats.
        let subtitle = if a.kind == Kind::Call { String::new() } else { self.activity_location(&a).unwrap_or_default().replace(" › ", " > ") };
        // Missed calls open the Calls page.
        let (thread, id) = if a.kind == Kind::Call { (teams_core::calls::CALL_LOGS.to_string(), String::new()) } else { (thread, a.message_id.clone().unwrap_or_default()) };
        self.post_notice(&thread, &id, (a.actor_mri.as_deref(), &a.actor), [title, subtitle, body], cx);
    }

    /// A chat's title or "Team › Channel"; `None` for a conversation we don't have.
    fn thread_title(&self, thread: &str) -> Option<SharedString> {
        self
            .chats
            .iter()
            .find(|r| r.id == thread)
            .map(|r| r.title.clone())
            .or_else(|| {
                let data = self.data.as_ref()?;
                data.sidebar.channel(thread).map(|(t, c)| SharedString::from(format!("{} › {}", t.display_name, c.display_name)))
            })
    }

    /// A Teams deep link from a message: its chat or channel (at the message) in-app; the browser
    /// for one we don't have.
    fn open_link(&mut self, url: &str, cx: &mut Context<Self>) {
        let target = crate::links::target(url);
        let title = target.as_ref().and_then(|t| self.thread_title(&t.conv));
        let (Some(target), Some(title)) = (target, title) else {
            if teams_core::richtext::is_safe_link(url) {
                cx.open_url(url);
            }
            return;
        };
        self.search = None;
        self.tab = Tab::Chat;
        self.open(target.conv.clone(), title, cx);
        if let Some(id) = target.message {
            self.jump_to(&target.conv, id, None, cx);
        }
    }

    fn render_activity(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme::Palette { selection, on_selection, .. } = theme::palette(cx);
        let theme = cx.theme();
        let chips = chip_row().children(
            [(ActivityFilter::Unread, "Unread"), (ActivityFilter::Mentions, "@Mentions"), (ActivityFilter::TagMentions, "Tag mentions")]
                .into_iter()
                .map(|(f, label)| {
                    chip(label, self.activity_filter == f, selection, on_selection, theme)
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.activity_filter = if shell.activity_filter == f { ActivityFilter::All } else { f };
                            shell.rebuild_activity();
                            cx.notify();
                        }))
                }),
        );
        let empty = self.activity_items.is_empty().then(|| {
            div().px(theme::PANE_KEYLINE).py(SPACE_3).text_sm().text_color(theme.muted_foreground).child("Nothing here.")
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(self.activity_search.clone().map(|i| div().px(theme::PANE_KEYLINE).pt(SPACE_3).child(Input::new(&i))))
            .child(chips)
            .children(empty)
            .child(
                list(self.activity_list.clone(), cx.processor(|shell, ix: usize, _, cx| shell.render_activity_row(ix, cx)))
                    .flex_1(),
            )
    }

    fn render_activity_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(&i) = self.activity_items.get(ix) else { return div().into_any_element() };
        let Some(a) = self.activities.get(i) else { return div().into_any_element() };
        let theme = cx.theme();
        let badge = match &a.kind {
            Kind::Mention | Kind::GroupMention | Kind::TagMention => Some("@".to_string()),
            Kind::Reaction(key) => Some(teams_core::chat::reaction_emoji(key)),
            Kind::Reply => Some("↩".into()),
            Kind::Post => Some("✎".into()),
            Kind::Meeting => Some("📅".into()),
            Kind::Call => Some("📞".into()),
            Kind::Other => None,
        };
        // Avatar-sized (not row-tall), so the kind badge sits on the avatar's corner.
        let avatar = div().relative().flex_none().h(rems(theme::AVATAR_MD)).child(crate::avatar::sized(self.avatar_for(a.actor_mri.as_deref(), &a.actor), theme::AVATAR_MD)).children(badge.map(|b| {
            div()
                .absolute()
                .bottom(px(-2.))
                .right(px(-4.))
                .size(rems(1.125))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .text_size(rems(0.625))
                .child(b)
        }));
        let title = format!("{} {}", a.actor, a.summary);
        div()
            .px(theme::PILL_INSET)
            .child(
                div()
                    .id(("activity", ix))
                    .w_full()
                    .pr(LIST_PAD)
                    .py(SPACE_3)
                    .rounded(px(8.))
                    .flex()
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.list_hover))
                    // The dot centred on the avatar's (32 px) middle.
                    .child(dot_gutter((!a.is_read).then(|| unread_dot(theme))).h(rems(theme::AVATAR_MD)))
                    .child(avatar)
                    .child(
                        div()
                            .ml(SPACE_3)
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(SPACE_HALF)
                            .child(
                                div()
                                    .flex()
                                    .gap(SPACE_2)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_sm()
                                            .line_clamp(2)
                                            .when(!a.is_read, |d| d.font_weight(FontWeight::SEMIBOLD))
                                            .child(title),
                                    )
                                    .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(format_time(a.at_ms))),
                            )
                            .children((!a.preview.is_empty()).then(|| {
                                div().w_full().truncate().text_xs().text_color(theme.muted_foreground).child(a.preview.clone())
                            }))
                            .children(self.activity_location(a).map(|l| {
                                div().w_full().truncate().text_xs().text_color(theme.muted_foreground).child(l)
                            })),
                    )
                    .on_click(cx.listener(move |shell, _, _, cx| shell.open_activity(i, cx))),
            )
            .into_any_element()
    }

    fn ensure_search_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(i) = &self.search_input {
            return i.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search people, chats and channels"));
        cx.subscribe_in(&input, window, |shell, input, event: &InputEvent, _window, cx| {
            if let InputEvent::Change = event {
                let q = input.read(cx).value().trim().to_string();
                shell.set_list_query(q, cx);
            }
        })
        .detach();
        self.search_input = Some(input.clone());
        input
    }

    fn ensure_top_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(i) = &self.top_search {
            return i.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        cx.subscribe_in(&input, window, |shell, input, event: &InputEvent, _, cx| match event {
            InputEvent::PressEnter { .. } => {
                let q = input.read(cx).value().trim().to_string();
                shell.suggestions_open = false;
                shell.run_search(q, cx);
            }
            InputEvent::Change => {
                let q = input.read(cx).value().trim().to_string();
                shell.suggest(q, cx);
            }
            InputEvent::Focus => {
                shell.suggestions_open = !shell.suggestions.is_empty();
                cx.notify();
            }
            _ => {}
        })
        .detach();
        self.top_search = Some(input.clone());
        input
    }

    /// Suggestions dropdown: top message hits after a short pause.
    fn suggest(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        if query.chars().count() < 2 {
            self.suggestions.clear();
            self.suggestions_open = false;
            cx.notify();
            return;
        }
        let current = self.top_search.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            let still = this
                .update(cx, |_, cx| current.as_ref().is_some_and(|i| i.read(cx).value().trim() == query))
                .unwrap_or(false);
            if !still {
                return;
            }
            let hits = backend.suggest(query.clone()).await.ok().and_then(|r| r.ok()).unwrap_or_default();
            let _ = this.update(cx, |shell, cx| {
                if shell.top_search.as_ref().is_some_and(|i| i.read(cx).value().trim() == query) {
                    shell.suggestions_open = !hits.is_empty();
                    shell.suggestions = hits;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn run_search(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        if query.is_empty() {
            self.search = None;
            cx.notify();
            return;
        }
        let tab = self.search.as_ref().map(|s| s.tab).unwrap_or(SearchTab::All);
        self.search = Some(SearchResults { query: query.clone(), tab, loading: true, results: Results::default(), error: None });
        let task = backend.search(query.clone());
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |shell, cx| {
                if let Some(s) = shell.search.as_mut().filter(|s| s.query == query) {
                    s.loading = false;
                    match result {
                        Ok(results) => s.results = results,
                        Err(e) => s.error = Some(e.into()),
                    }
                }
                if std::mem::take(&mut shell.debug_jump)
                    && let Some(m) = shell.search.as_ref().and_then(|s| s.results.messages.first()).cloned()
                {
                    shell.open_message_hit(m.conversation_id, m.location, m.message_id, query.clone(), cx);
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn open_message_hit(&mut self, conv: String, fallback: String, message: String, query: String, cx: &mut Context<Self>) {
        let title = self.chats.iter().find(|r| r.id == conv).map(|r| r.title.clone()).unwrap_or(fallback.into());
        self.search = None;
        self.suggestions_open = false;
        self.tab = Tab::Chat;
        self.open(conv.clone(), title, cx);
        self.jump_to(&conv, message, Some(query), cx);
    }

    /// Scrolls the open conversation `conv` to message `id` (search hits mark `query` in it).
    fn jump_to(&mut self, conv: &str, id: String, query: Option<String>, cx: &mut Context<Self>) {
        if let Some(view) = self.conversation.as_ref().filter(|c| c.read(cx).conv() == conv) {
            view.update(cx, |v, cx| v.jump_to(id, query, cx));
        }
    }

    /// Chats and channels by title (forward targets, Saved locations): the list's order, then
    /// channels that aren't in it.
    fn conversation_titles(&self) -> Vec<(String, SharedString)> {
        let mut out: Vec<(String, SharedString)> = self.chats.iter().map(|r| (r.id.clone(), r.title.clone())).collect();
        let teams = self.data.iter().flat_map(|d| &d.sidebar.teams);
        for (team, channel) in teams.flat_map(|t| t.channels.iter().map(move |c| (t, c))) {
            if !out.iter().any(|(id, _)| *id == channel.id) {
                out.push((channel.id.clone(), format!("{} › {}", team.display_name, channel.display_name).into()));
            }
        }
        out
    }

    fn open_saved(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        let mut titles: HashMap<_, _> = self.conversation_titles().into_iter().collect();
        titles.entry("48:notes".to_string()).or_insert_with(|| format!("{} (You)", backend.my_name).into());
        let view = cx.new(|cx| SavedView::new(backend, titles, cx));
        cx.subscribe(&view, |shell, _, e: &OpenSaved, cx| {
            let title = if e.title.is_empty() { shell.thread_title(&e.conv).unwrap_or_default() } else { e.title.clone() };
            shell.tab = Tab::Chat;
            shell.open(e.conv.clone(), title, cx);
            shell.jump_to(&e.conv, e.id.clone(), None, cx);
        })
        .detach();
        self.search = None;
        self.tab = Tab::Chat; // Calendar and Calls take the whole main area.
        self.join_page = None;
        self.saved = Some(view);
        cx.notify();
    }

    /// The dialog for a pending "Forward" (made here: its inputs need the window).
    fn forward_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<ForwardDialog>> {
        if let Some(message) = self.forward_request.take()
            && let Some(backend) = self.backend()
        {
            let targets = self.conversation_titles();
            let dialog = cx.new(|cx| ForwardDialog::new(backend, message, targets, window, cx));
            cx.subscribe(&dialog, |shell, _, e: &Forwarded, cx| {
                shell.forward = None;
                shell.notify_info(format!("Forwarded to {}", e.0), cx);
                cx.notify();
            })
            .detach();
            cx.subscribe(&dialog, |shell, _, _: &ForwardClosed, cx| {
                shell.forward = None;
                cx.notify();
            })
            .detach();
            self.forward = Some(dialog);
        }
        self.forward.clone()
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        self.set_list_query(String::new(), cx);
        if let Some(i) = &self.search_input {
            i.update(cx, |i, cx| i.set_value("", window, cx));
        }
        cx.notify();
    }

    fn render_search_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let Some(s) = &self.search else { return div().id("search-page") };
        let (max_people, max_messages, max_files) = s.tab.limits();
        let header = |t: &'static str| div().w_full().max_w(rems(56.25)).flex_none().pt(SPACE_6).pb(SPACE_3).text_base().font_weight(FontWeight::SEMIBOLD).child(t);
        let card = |id: SharedString| {
            div()
                .id(id)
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
                .overflow_hidden()
        };
        let tabs = div().flex().gap(SPACE_2).pb(SPACE_2).children(SearchTab::ALL.into_iter().map(|(tab, label)| {
            let active = s.tab == tab;
            div()
                .id(label)
                .px(SPACE_3)
                .py(SPACE_1)
                .rounded_full()
                .border_1()
                .border_color(if active { theme.primary } else { theme.border })
                .when(active, |d| d.bg(theme.primary.opacity(0.15)).text_color(theme.primary))
                .text_sm()
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |shell, _, _, cx| {
                    if let Some(s) = shell.search.as_mut() {
                        s.tab = tab;
                    }
                    cx.notify();
                }))
        }));
        let mut col = div()
            .id("search-page")
            .size_full()
            .overflow_y_scroll()
            .px(SPACE_8)
            .py(SPACE_6)
            .flex()
            .flex_col()
            .items_center()
            .child(div().w_full().max_w(rems(56.25)).text_xl().font_weight(FontWeight::BOLD).pb(SPACE_3).child(format!("Results for \"{}\"", s.query)))
            .child(div().w_full().max_w(rems(56.25)).child(tabs));
        if s.loading {
            col = col.child(div().py(SPACE_2).text_sm().text_color(theme.muted_foreground).child("Searching…"));
        }
        if let Some(e) = &s.error {
            col = col.child(div().py(SPACE_2).text_xs().text_color(theme.danger).child(e.clone()));
        }
        let r = &s.results;
        if max_people > 0 && !r.people.is_empty() {
            col = col.child(header("People"));
            for (i, p) in r.people.iter().take(max_people).enumerate() {
                let mri = p.mri.clone();
                col = col.child(
                    card(format!("sp-{i}").into())
                        .flex()
                        .items_center()
                        .gap(SPACE_3)
                        .child(crate::avatar::sized(self.avatar_for(Some(&p.mri), &p.name), theme::AVATAR_MD))
                        .child(div().flex().flex_col().child(div().text_sm().child(p.name.clone())).child(
                            div().text_xs().text_color(theme.muted_foreground).child(p.email.clone()),
                        ))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.search = None;
                            shell.open_chat_with(&mri, cx)
                        })),
                );
            }
        }
        if max_messages > 0 && !r.messages.is_empty() {
            col = col.child(header("Messages"));
            for (i, m) in r.messages.iter().take(max_messages).enumerate() {
                let (conv, fallback, id, query) = (m.conversation_id.clone(), m.location.clone(), m.message_id.clone(), s.query.clone());
                let location = self.chats.iter().find(|x| x.id == m.conversation_id).map(|x| x.title.to_string()).unwrap_or(m.location.clone());
                let when = chrono::DateTime::parse_from_rfc3339(&m.sent).map(|t| format_time(t.timestamp_millis())).unwrap_or_default();
                col = col.child(
                    card(format!("sm-{i}").into())
                        .flex()
                        .flex_col()
                        .gap(SPACE_3)
                        .child(div().w_full().pb(SPACE_2).border_b_1().border_color(theme.border).text_xs().text_color(theme.muted_foreground).truncate().child(location))
                        .child(
                            div()
                                .flex()
                                .gap(SPACE_3)
                                .child(crate::avatar::sized(self.avatar_for(m.sender_mri.as_deref(), &m.sender), theme::AVATAR_MD))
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
                                                .child(div().font_weight(FontWeight::SEMIBOLD).child(m.sender.clone()))
                                                .child(div().text_color(theme.muted_foreground).child(when)),
                                        )
                                        .child(div().w_full().text_sm().line_clamp(3).child(highlighted(
                                            &m.preview,
                                            &if m.highlights.is_empty() { crate::search::term_ranges(&m.preview, &s.query) } else { m.highlights.clone() },
                                        ))),
                                ),
                        )
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.open_message_hit(conv.clone(), fallback.clone(), id.clone(), query.clone(), cx)
                        })),
                );
            }
        }
        if max_files > 0 && !r.files.is_empty() {
            col = col.child(header("Files"));
            for (i, f) in r.files.iter().take(max_files).enumerate() {
                let url = f.url.clone();
                let when = chrono::DateTime::parse_from_rfc3339(&f.modified).map(|t| format_time(t.timestamp_millis())).unwrap_or_default();
                col = col.child(
                    card(format!("sf-{i}").into())
                        .flex()
                        .flex_col()
                        .gap(SPACE_1)
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(format!("📄 {}", f.name)))
                        .child(div().w_full().text_xs().text_color(theme.muted_foreground).truncate().child(crate::search::file_location(&f.url, &f.location)))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(format!("Modified by {} · {when}", f.modified_by)))
                        .children((!f.summary.is_empty()).then(|| div().w_full().text_sm().line_clamp(2).child(f.summary.clone())))
                        .on_click(move |_, _, cx| {
                            if teams_core::richtext::is_safe_link(&url) {
                                cx.open_url(&url);
                            }
                        }),
                );
            }
        }
        let empty = r.people.is_empty() && r.messages.is_empty() && r.files.is_empty();
        if !s.loading && s.error.is_none() && empty {
            col = col.child(div().py(SPACE_4).text_sm().text_color(theme.muted_foreground).child("No results."));
        }
        col
    }

    fn render_top_bar(&self, input: Entity<InputState>, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        // Deferred so it paints above the panes laid out after the top bar (search page,
        // conversation); occlude so they get no hover or clicks through it.
        let dropdown = (self.suggestions_open && !self.suggestions.is_empty()).then(|| {
            deferred(
                div()
                    .id("suggestions")
                    .occlude()
                    .on_mouse_down_out(cx.listener(|shell, _, _, cx| {
                        shell.suggestions_open = false;
                        cx.notify();
                    }))
                    .absolute()
                    .top(rems(2.25))
                    .left(rems(-12.))
                    .right_0()
                    .py(SPACE_2)
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .child(div().px(SPACE_4).pt(SPACE_1).pb(SPACE_2).text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child("Recent messages"))
                    .children(self.suggestions.iter().enumerate().map(|(i, m)| {
                        let (conv, fallback, id) = (m.conversation_id.clone(), m.location.clone(), m.message_id.clone());
                        let when = chrono::DateTime::parse_from_rfc3339(&m.sent).map(|t| format_time(t.timestamp_millis())).unwrap_or_default();
                        let location = self.chats.iter().find(|x| x.id == m.conversation_id).map(|x| x.title.to_string()).unwrap_or(m.location.clone());
                        let text = format!("{}: {}", m.sender.split_whitespace().next().unwrap_or(""), m.preview);
                        let offset = text.len() - m.preview.len();
                        let query = self.top_search.as_ref().map(|i| i.read(cx).value().to_string()).unwrap_or_default();
                        let base = if m.highlights.is_empty() { crate::search::term_ranges(&m.preview, &query) } else { m.highlights.clone() };
                        let ranges: Vec<_> = base.iter().map(|r| r.start + offset..r.end + offset).collect();
                        div()
                            .id(("suggestion", i))
                            .px(SPACE_4)
                            .py(SPACE_2)
                            .flex()
                            .gap(SPACE_3)
                            .cursor_pointer()
                            .hover(|d| d.bg(theme.list_hover))
                            .child(crate::avatar::sized(self.avatar_for(m.sender_mri.as_deref(), &m.sender), theme::AVATAR_MD))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(SPACE_1)
                                    .child(div().w_full().text_sm().line_clamp(2).child(highlighted(&text, &ranges)))
                                    .child(div().w_full().text_xs().truncate().text_color(theme.muted_foreground).child(location)),
                            )
                            .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(when))
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.open_message_hit(conv.clone(), fallback.clone(), id.clone(), query.clone(), cx)
                            }))
                    }))
                    .child(
                        div()
                            .mt(SPACE_1)
                            .pt(SPACE_2)
                            .border_t_1()
                            .border_color(theme.border)
                            .flex()
                            .justify_center()
                            .text_sm()
                            .text_color(theme.primary)
                            .child("Press Enter to view all results"),
                    )
            )
            .with_priority(1)
        });
        // search-fields.md: the toolbar's trailing search field.
        div().flex_none().pr(theme::PANE_KEYLINE).child(
                div()
                    .relative()
                    .w(rems(17.))
                    .on_key_down(cx.listener(|shell, ev: &gpui::KeyDownEvent, window, cx| {
                        if ev.keystroke.key == "escape" {
                            shell.suggestions_open = false;
                            shell.search = None;
                            if let Some(i) = &shell.top_search {
                                i.update(cx, |i, cx| i.set_value("", window, cx));
                            }
                            cx.notify();
                        }
                    }))
                    .child(Input::new(&input).small().prefix(Icon::new(IconName::Search).size_4().text_color(theme.muted_foreground)))
                    .children(dropdown),
            )
    }

    fn manage_chat(&mut self, conv: String, section: Option<(Option<String>, Option<String>)>, op: Option<ChatOp>, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        let folders = self.data.as_ref().and_then(|d| d.sidebar.conversation_folders.clone());
        let left = matches!(&op, Some(ChatOp::Member(mri, false)) if mri.ends_with(&backend.me));
        let task = backend.manage_chat(conv.clone(), section, op, folders);
        let seq = self.sidebar_results.issue();
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |shell, cx| {
                match result {
                    Ok(data) => {
                        if let Some(b) = shell.backend().filter(|_| shell.sidebar_results.accept(seq)) {
                            shell.set_data(data, &b.me);
                        }
                        if left && shell.selected(cx).as_deref() == Some(conv.as_str()) {
                            shell.conversation = None;
                        }
                        shell.update_conversation_subtitle(cx);
                    }
                    Err(e) => shell.notify_error(format!("Could not update chat: {e}"), cx),
                }
                cx.notify();
            })
        })
        .detach();
    }

    fn set_channel_notifications(
        &mut self,
        team: String,
        channel: String,
        settings: teams_core::notifications::ChannelNotifications,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend() else { return };
        let task = backend.set_channel_notifications(team, channel, settings);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |shell, cx| {
                match result {
                    Ok(()) => shell.notify_info("Channel notifications updated", cx),
                    Err(e) => shell.notify_error(format!("Could not update notifications: {e}"), cx),
                }
                cx.notify();
            });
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
                    shell.notify_error(format!("Could not mark chat: {e}"), cx);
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
            cx.subscribe(&view, |shell, _, e: &JoinMeeting, cx| shell.join_meeting(e.meeting.clone(), e.title.clone(), &e.source, true, cx)).detach();
            self.calendar = Some(view);
        }
        self.calendar.clone()
    }

    fn row_avatar(&self, row: &ChatRow) -> Avatar {
        picture_avatar(self.backend().as_deref(), &row.id, &row.name, row.partner.as_deref(), &row.picture)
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
            UiEvent::Message { conv, message, new } if conv == activity::FEED => {
                self.set_activities(&backend.cached_window(activity::FEED, 100));
                if new {
                    self.notify_activity(&message, cx);
                }
            }
            UiEvent::Message { conv, .. } if conv == teams_core::calls::CALL_LOGS => {
                if let Some(calls) = &self.calls {
                    calls.update(cx, |v, cx| v.reload(cx));
                }
            }
            UiEvent::Message { conv, message, new } => {
                if let Some(call) = self.call.clone() {
                    call.update(cx, |call, cx| call.chat_message(&conv, &message, new, cx));
                }
                let open = self.conversation.as_ref().filter(|c| c.read(cx).conv() == conv).cloned();
                if let Some(view) = &open {
                    view.update(cx, |view, cx| view.reload(cx));
                }
                let mine = message.sender_mri().ends_with(&backend.me);
                match self.chats.iter().position(|r| r.id == conv) {
                    // A reaction, edit or delete: the chat keeps its place, preview and read state.
                    Some(_) if !new => {}
                    Some(ix) => {
                        let mut row = self.chats.remove(ix);
                        let real = !message.is_deleted() && !message.message_type.starts_with("ThreadActivity");
                        if !message.is_deleted() {
                            let names = self.data.as_ref().map(|d| &d.names);
                            row.preview = message_preview(&message, &|mri| names.and_then(|n| n.get(mri).cloned())).into();
                            row.time = format_time(message.arrival_ms()).into();
                        }
                        let looking = open.is_some() && self.window_active;
                        row.unread |= !looking && !mine;
                        let mentioned = message
                            .properties
                            .get("mentions")
                            .is_some_and(|m| m.to_string().contains(&backend.me));
                        let wanted = !self.settings.notify_mentions_only || row.partner.is_some() || mentioned;
                        if real && !mine && !row.muted && wanted {
                            self.notify_message(&row, &message, cx);
                        }
                        // Favorites keep their place; other chats move to the top of "Chats".
                        let at = if row.favorite { ix } else { self.chats.iter().take_while(|r| r.favorite).count() };
                        self.chats.insert(at, row);
                        self.rebuild_list();
                    }
                    // Unknown conversation: a new chat. Channels live in the Teams tab and
                    // `48:*` pseudo-conversations (notes, saved…) aren't chats.
                    None if new && !self.is_channel(&conv) && !conv.starts_with("48:") => self.sync(cx),
                    None => {}
                }
            }
            UiEvent::Typing { conv, who } => {
                if let Some(view) = self.conversation.as_ref().filter(|c| c.read(cx).conv() == conv) {
                    view.update(cx, |view, cx| view.set_typing(who, cx));
                }
            }
            UiEvent::Horizon { conv } => {
                if let Some(view) = self.conversation.as_ref().filter(|c| c.read(cx).conv() == conv) {
                    view.update(cx, |view, cx| view.load_horizons(cx));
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
            UiEvent::SignedOut(reason) => {
                self.conversation = None;
                self.status = None;
                self.state = State::SignedOut { busy: false, error: Some(format!("Your sign-in has expired ({reason}). Please sign in again.").into()) };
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

    fn update_settings(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) {
        let effects = self.settings.camera_effects.clone();
        f(&mut self.settings);
        if self.settings.camera_effects != effects {
            crate::self_view::apply_effects(&self.settings.camera_effects);
        }
        if let Some(backend) = self.backend() {
            backend.save_settings(&self.settings);
        }
        // The call's Mic and Camera menus show them too.
        if let Some(call) = &self.call {
            let settings = self.settings.clone();
            call.update(cx, |call, _| {
                call.handle.audio.mute_cue.store(settings.mute_sound, std::sync::atomic::Ordering::Relaxed);
                call.settings = settings
            });
        }
        cx.notify();
    }

    /// Saves the change and applies it to the running call, if any.
    fn set_audio_processing(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) {
        self.update_settings(cx, f);
        if let Some(call) = &self.call {
            call.read(cx).handle.set_processing(self.settings.audio_processing());
        }
    }

    fn set_show_resource_bar(&mut self, show: bool, cx: &mut Context<Self>) {
        self.settings.show_resource_bar = show;
        if let Some(backend) = self.backend() {
            backend.save_settings(&self.settings);
        }
        self.stats = show.then(|| cx.new(StatsView::new));
        cx.notify();
    }

    /// The accent and backdrop globals from the settings, then the theme, in every window.
    /// `PARLEY_DEBUG_BACKDROP=plain|tinted|gradient` overrides the saved backdrop (screenshots).
    fn apply_look(&self, cx: &mut Context<Self>) {
        let backdrop = std::env::var("PARLEY_DEBUG_BACKDROP").ok().and_then(|n| Backdrop::ALL.into_iter().find(|b| format!("{b:?}").eq_ignore_ascii_case(&n)));
        cx.set_global(self.settings.accent);
        cx.set_global(backdrop.unwrap_or(self.settings.backdrop));
        theme::apply(self.settings.theme, None, cx);
        cx.refresh_windows();
    }

    fn set_theme(&mut self, pref: ThemePref, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme = pref;
        if let Some(backend) = self.backend() {
            backend.save_settings(&self.settings);
        }
        theme::apply(pref, Some(window), cx);
        cx.notify();
    }

    /// The settings window's content (`settings_window`): the device lists load on first show.
    pub fn settings_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // Listing (never opening) the devices can take seconds the first time (CoreAudio's first
        // use, camera discovery), so it runs off the UI thread; the section says "Loading…" meanwhile.
        if self.audio_devices.is_none() && !self.devices_loading {
            self.devices_loading = true;
            let list = cx.background_spawn(async {
                let t = std::time::Instant::now();
                let (inputs, outputs) = (teams_media::audio::input_devices(), teams_media::audio::output_devices());
                log::info!("settings: audio devices listed in {:?}", t.elapsed());
                let cameras = {
                    let t = std::time::Instant::now();
                    let cameras = teams_media::webcam::devices().into_iter().map(|d| DeviceInfo { id: d.id, name: d.name, is_default: false }).collect();
                    log::info!("settings: cameras listed in {:?}", t.elapsed());
                    cameras
                };
                (inputs, outputs, cameras)
            });
            cx.spawn(async move |this, cx| {
                let (inputs, outputs, cameras) = list.await;
                let _ = this.update(cx, |shell, cx| {
                    shell.audio_devices = Some((inputs, outputs));
                    shell.cameras = cameras;
                    shell.devices_loading = false;
                    cx.notify();
                });
            })
            .detach();
        }
        self.render_settings(cx).into_any_element()
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let section = |title: &'static str| div().pt(SPACE_4).pb(SPACE_2).text_sm().font_weight(FontWeight::SEMIBOLD).child(title);
        let setting = |label: &'static str, help: &'static str, control: AnyElement, theme: &gpui_component::Theme| {
            div()
                .py(SPACE_2)
                .flex()
                .items_center()
                .justify_between()
                .gap(SPACE_4)
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex_1().min_w_0().flex().flex_col().child(div().text_sm().child(label)).child(
                    div().text_xs().text_color(theme.muted_foreground).child(help),
                ))
                .child(div().flex_none().child(control))
        };
        div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .px(SPACE_8)
            .pt(SPACE_2)
            .pb(SPACE_8)
            .flex()
            .flex_col()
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
                "Animations",
                "Slide new messages in and scroll smoothly. macOS Reduce Motion still applies.",
                Switch::new("animations")
                    .checked(self.settings.animations)
                    .on_change(cx.listener(|shell, checked: &bool, _, cx| {
                        shell.update_settings(cx, |s| s.animations = *checked);
                        cx.set_global(crate::settings::Animations(*checked));
                    }))
                    .into_any_element(),
                theme,
            ))
            .child(setting(
                "Theme",
                "System follows macOS light/dark mode.",
                div()
                    .flex()
                    .gap(SPACE_1)
                    .children([ThemePref::System, ThemePref::Light, ThemePref::Dark].into_iter().map(|pref| {
                        let active = self.settings.theme == pref;
                        div()
                            .id(SharedString::from(format!("theme-{pref:?}")))
                            .px(SPACE_3)
                            .py(SPACE_1)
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
            .child(setting(
                "Accent colour",
                self.settings.accent.label(),
                {
                    // System Settings' row of colour dots; the picked one has a dot in its middle.
                    let dark = theme.is_dark();
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_2)
                        .children(Accent::ALL.into_iter().map(|accent| {
                            let picked = self.settings.accent == accent;
                            div()
                                .id(SharedString::from(format!("accent-{accent:?}")))
                                .size(SPACE_5)
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(theme::swatch(accent, dark))
                                .border_1()
                                .border_color(gpui::black().opacity(0.12))
                                .cursor_pointer()
                                .when(picked, |d| d.child(div().size(SPACE_2).rounded_full().bg(gpui::white())))
                                .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(accent.label()).build(window, cx))
                                .on_click(cx.listener(move |shell, _, _, cx| {
                                    shell.update_settings(cx, |s| s.accent = accent);
                                    shell.apply_look(cx);
                                }))
                        }))
                        .into_any_element()
                },
                theme,
            ))
            .child(setting(
                "Background",
                "A wash of the accent on the sidebar and toolbar.",
                div()
                    .flex()
                    .gap(SPACE_1)
                    .children(Backdrop::ALL.into_iter().map(|backdrop| {
                        let active = self.settings.backdrop == backdrop;
                        div()
                            .id(SharedString::from(format!("backdrop-{backdrop:?}")))
                            .px(SPACE_3)
                            .py(SPACE_1)
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if active { theme.primary } else { theme.border })
                            .text_sm()
                            .cursor_pointer()
                            .when(active, |d| d.text_color(theme.primary))
                            .child(format!("{backdrop:?}"))
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.update_settings(cx, |s| s.backdrop = backdrop);
                                shell.apply_look(cx);
                            }))
                    }))
                    .into_any_element(),
                theme,
            ))
            .child(setting(
                "Message layout",
                "Teams lines up every message on the left; Bubbles puts yours on the right.",
                div()
                    .flex()
                    .gap(SPACE_1)
                    .children([(MessageLayout::Teams, "Teams"), (MessageLayout::Bubbles, "Bubbles")].into_iter().map(|(layout, label)| {
                        let active = self.settings.message_layout == layout;
                        div()
                            .id(SharedString::from(format!("layout-{label}")))
                            .px(SPACE_3)
                            .py(SPACE_1)
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if active { theme.primary } else { theme.border })
                            .text_sm()
                            .cursor_pointer()
                            .when(active, |d| d.text_color(theme.primary))
                            .child(label)
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.update_settings(cx, |s| s.message_layout = layout);
                                layout.apply(cx);
                            }))
                    }))
                    .into_any_element(),
                theme,
            ))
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
            .child(section("Notifications"))
            .child(setting(
                "Desktop notifications",
                "Show a banner for new messages when you're not looking at the chat.",
                Switch::new("notify")
                    .checked(self.settings.notifications)
                    .on_change(cx.listener(|shell, v: &bool, _, cx| shell.update_settings(cx, |s| s.notifications = *v)))
                    .into_any_element(),
                theme,
            ))
            .child(setting(
                "Only @mentions and 1:1 chats",
                "Group chats and channels stay quiet unless you're mentioned.",
                Switch::new("notify-mentions")
                    .checked(self.settings.notify_mentions_only)
                    .on_change(cx.listener(|shell, v: &bool, _, cx| shell.update_settings(cx, |s| s.notify_mentions_only = *v)))
                    .into_any_element(),
                theme,
            ))
            .child(section("Devices"))
            .when(self.audio_devices.is_none(), |d| d.child(div().py(SPACE_2).text_sm().text_color(theme.muted_foreground).child("Loading…")))
            .children(self.audio_devices.as_ref().map(|(inputs, outputs)| {
                let shell = cx.entity().downgrade();
                // A Teams-style dropdown: the current device, the list on click.
                let picker = |kind: &'static str, list: &[DeviceInfo], current: Option<&String>| {
                    let mut choices = vec![(None, "System default".to_string())];
                    choices.extend(list.iter().map(|d| (Some(d.id.clone()), d.name.clone())));
                    let label = choices.iter().find(|(id, _)| id.as_ref() == current).map_or("System default".to_string(), |(_, n)| n.clone());
                    let (shell, current) = (shell.clone(), current.cloned());
                    Button::new(kind).outline().small().label(label).dropdown_caret(true).dropdown_menu_with_anchor(gpui::Anchor::TopRight, move |mut menu, _, _| {
                        for (id, name) in choices.clone() {
                            let (shell, checked) = (shell.clone(), id == current);
                            menu = menu.item(PopupMenuItem::new(name).checked(checked).on_click(move |_, _, cx| {
                                let id = id.clone();
                                if let Some(s) = shell.upgrade() {
                                    s.update(cx, |s, cx| {
                                        s.update_settings(cx, |st| match kind {
                                            "mic" => st.mic_device = id,
                                            "speaker" => st.speaker_device = id,
                                            _ => st.camera_device = id,
                                        })
                                    });
                                }
                            }));
                        }
                        menu
                    })
                    .into_any_element()
                };
                div()
                    .child(setting("Microphone", "Used from the next call on.", picker("mic", inputs, self.settings.mic_device.as_ref()), theme))
                    .child(setting("Speaker", "Used from the next call on.", picker("speaker", outputs, self.settings.speaker_device.as_ref()), theme))
                    .child(setting("Camera", "Used from the next call on.", picker("camera", &self.cameras, self.settings.camera_device.as_ref()), theme))
            }))
            .child(setting(
                "Echo cancellation",
                "Lets you use speakers without the others hearing an echo.",
                Switch::new("echo-cancellation")
                    .checked(self.settings.echo_cancellation)
                    .on_change(cx.listener(|shell, v: &bool, _, cx| shell.set_audio_processing(cx, |s| s.echo_cancellation = *v)))
                    .into_any_element(),
                theme,
            ))
            .child(setting(
                "Call sounds",
                "A short sound when you join or leave a call and when you mute or unmute your microphone. Only you hear it.",
                Switch::new("mute-sound")
                    .checked(self.settings.mute_sound)
                    .on_change(cx.listener(|shell, v: &bool, _, cx| shell.update_settings(cx, |s| s.mute_sound = *v)))
                    .into_any_element(),
                theme,
            ))
            .child(setting(
                "Noise suppression",
                "Reduces background noise from your microphone.",
                Switch::new("noise-suppression")
                    .checked(self.settings.noise_suppression)
                    .on_change(cx.listener(|shell, v: &bool, _, cx| shell.set_audio_processing(cx, |s| s.noise_suppression = *v)))
                    .into_any_element(),
                theme,
            ))
            .child(setting(
                "Test call",
                "Call the Teams echo bot: record a short message and hear it played back.",
                Button::new("test-call")
                    .label("Make a test call")
                    .small()
                    .disabled(self.call.is_some())
                    .on_click(cx.listener(|shell, _, _, cx| shell.start_call(CallTarget::EchoTest, "Test call".into(), JoinOptions::default(), cx)))
                    .into_any_element(),
                theme,
            ))
            .child(setting(
                "Open meetings in a separate window",
                "Calls get a window of their own, next to your chats. Used from the next call on.",
                Switch::new("call-window")
                    .checked(self.settings.call_window)
                    .on_change(cx.listener(|shell, v: &bool, _, cx| shell.update_settings(cx, |s| s.call_window = *v)))
                    .into_any_element(),
                theme,
            ))
            .child(section("Screen sharing"))
            .child({
                let shell = cx.entity().downgrade();
                // A dropdown of fixed choices; `set` stores the picked index.
                let choice = |id: &'static str, labels: Vec<&'static str>, current: usize, set: fn(&mut Settings, usize)| {
                    let shell = shell.clone();
                    Button::new(id).outline().small().label(labels[current]).dropdown_caret(true).dropdown_menu_with_anchor(gpui::Anchor::TopRight, move |mut menu, _, _| {
                        for (i, label) in labels.iter().enumerate() {
                            let shell = shell.clone();
                            menu = menu.item(PopupMenuItem::new(*label).checked(i == current).on_click(move |_, _, cx| {
                                if let Some(s) = shell.upgrade() {
                                    s.update(cx, |s, cx| s.update_settings(cx, |st| set(st, i)));
                                }
                            }));
                        }
                        menu
                    })
                    .into_any_element()
                };
                let (res, fps) = (self.settings.share_resolution, self.settings.share_frame_rate);
                div()
                    .child(setting(
                        "Resolution",
                        "Auto shares like Teams, at most 1080p. Used from the next call on.",
                        choice(
                            "share-res",
                            ShareResolution::ALL.map(ShareResolution::label).to_vec(),
                            ShareResolution::ALL.iter().position(|r| *r == res).unwrap_or(0),
                            |st, i| st.share_resolution = ShareResolution::ALL[i],
                        ),
                        theme,
                    ))
                    .child(setting(
                        "Frame rate",
                        "The most per second; still pages and documents go at 15 or less. Used from the next call on.",
                        choice(
                            "share-fps",
                            ShareFrameRate::ALL.map(ShareFrameRate::label).to_vec(),
                            ShareFrameRate::ALL.iter().position(|f| *f == fps).unwrap_or(0),
                            |st, i| st.share_frame_rate = ShareFrameRate::ALL[i],
                        ),
                        theme,
                    ))
                    .children(self.settings.share_beyond_teams().then(|| div().py(SPACE_2).text_xs().text_color(theme.danger).child(SHARE_BEYOND_TEAMS_HINT)))
            })
    }

    /// Error in the status bar: stays until closed, can be copied, and is logged.
    fn notify_error(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        log::error!("{text}");
        self.status = Some(text);
        self.status_is_error = true;
        cx.notify();
    }

    /// Informational status: disappears after a few seconds.
    fn notify_info(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        self.status = Some(text.clone());
        self.status_is_error = false;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |shell, cx| {
                if shell.status.as_ref() == Some(&text) && !shell.status_is_error {
                    shell.status = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(text) = self.status.clone() else { return div().into_any_element() };
        let theme = cx.theme();
        let copy_text = text.to_string();
        let button = |id: &'static str, label: &'static str| {
            div().id(id).px(SPACE_1).rounded(px(3.)).cursor_pointer().hover(|d| d.bg(theme.list_hover)).child(label)
        };
        div()
            .flex()
            .items_center()
            .gap(SPACE_2)
            .min_w_0()
            .when(self.status_is_error, |d| d.text_color(theme.danger))
            .child(div().min_w_0().truncate().child(text))
            .child(button("status-copy", "Copy").on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_text.clone()))))
            .child(button("status-close", "✕").on_click(cx.listener(|shell, _, _, cx| {
                shell.status = None;
                cx.notify();
            })))
            .into_any_element()
    }

    fn update_badge(&self) {
        platform::set_badge(self.unread_count());
    }

    /// Unread chats that aren't muted (dock badge, menu bar icon).
    fn unread_count(&self) -> usize {
        self.chats.iter().filter(|r| r.unread && !r.muted).count()
    }

    /// The header's avatar (with the presence dot in 1:1 chats, like Teams) and the other person's status after the title.
    fn update_conversation_subtitle(&self, cx: &mut Context<Self>) {
        let Some(view) = &self.conversation else { return };
        let conv = view.read(cx).conv().to_string();
        let id = conv.clone();
        let row = self.chats.iter().find(|r| r.id == conv);
        let presence = row.and_then(|r| r.partner.as_ref()).and_then(|p| self.presence.get(p)).cloned();
        let subtitle = presence.as_ref().map(|(a, activity)| status_text(*a, activity));
        // Channels outside the chat list sections have no row: their team's picture.
        let source = row.map(|r| (r.name.clone(), r.partner.clone(), r.picture.clone())).or_else(|| {
            let (team, _) = self.data.as_ref()?.sidebar.channel(&conv)?;
            Some((team.display_name.clone().into(), None, RowPicture::Team(team.group_id()?.to_string())))
        });
        let avatar = source.map(|(name, partner, picture)| {
            let backend = self.backend();
            Rc::new(move |_: &Window| {
                let avatar = crate::avatar::sized(picture_avatar(backend.as_deref(), &conv, &name, partner.as_deref(), &picture), theme::AVATAR_MD);
                let dot = presence.as_ref().map(|(a, activity)| presence_dot(*a, activity).absolute().bottom_0().right_0());
                div().relative().flex_none().child(avatar).children(dot).into_any_element()
            }) as Rc<dyn Fn(&Window) -> AnyElement>
        });
        // Header chat management: the row's menu, and rename/people for group chats.
        let chat = self.data.as_ref().and_then(|d| d.sidebar.chats.iter().find(|c| c.id == id));
        let group = chat.is_some_and(|c| c.chat_type == "chat" && !c.is_one_on_one);
        let roster = chat.zip(self.data.as_ref()).map(|(c, d)| {
            let mut people: Vec<(String, SharedString)> = c
                .members
                .iter()
                .filter(|m| m.mri.starts_with("8:"))
                .map(|m| (m.mri.clone(), d.names.get(&m.mri).cloned().unwrap_or_else(|| "Unknown".into()).into()))
                .collect();
            people.sort_by_key(|(_, n)| n.to_lowercase());
            people
        });
        let menu = (!id.starts_with("48:")).then(|| {
            let (section, muted, unread, hidden) = row.map(|r| (r.section.clone(), r.muted, r.unread, r.hidden)).unwrap_or_default();
            let is_chat = !self.is_channel(&id);
            let menu = self.row_menu(id.clone(), section, is_chat && muted, is_chat && unread, hidden, self.conv_link(&id), cx);
            Rc::new(menu) as crate::chat_manage::MenuFn
        });
        let manage = view.read(cx).manage();
        let title = row.map(|r| r.title.clone());
        view.update(cx, |view, cx| {
            view.set_avatar(avatar);
            if let Some(title) = title {
                view.set_title(title, cx);
            }
            view.set_subtitle(subtitle.map(Into::into), cx)
        });
        if let Some(manage) = manage {
            manage.update(cx, |m, cx| m.set(menu, group, roster.unwrap_or_default(), cx));
        }
    }

    /// "Copy link" target of a chat or channel.
    fn conv_link(&self, conv: &str) -> String {
        match self.data.as_ref().and_then(|d| d.sidebar.channel(conv)) {
            Some((team, channel)) => crate::links::channel(conv, &channel.display_name, team.group_id(), self.tenant().as_deref()),
            None => crate::links::chat(conv, self.tenant().as_deref()),
        }
    }

    pub fn set_status(&mut self, status: Option<Availability>, cx: &mut Context<Self>) {
        self.status_menu_open = false;
        let Some(backend) = self.backend() else { return };
        let task = backend.set_status(status);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |shell, cx| {
                match result {
                    Ok(p) => shell.my_presence = Some(p),
                    Err(e) => shell.notify_error(format!("Could not set status: {e}"), cx),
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
        let seq = self.sidebar_results.issue();
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(SyncError::from).and_then(|r| r);
            this.update(cx, |shell, cx| {
                shell.syncing = false;
                match result {
                    Ok(data) => {
                        shell.sync_retries = 0;
                        if shell.sidebar_results.accept(seq) {
                            shell.set_data(data, &backend.me);
                        }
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
                    // Network blips (after sleep, a network change): retry quietly with backoff
                    // under "Offline, reconnecting…"; a success or a newer failure ends the chain.
                    Err(e) if e.transient => {
                        shell.loaded = true;
                        let attempt = shell.sync_retries;
                        shell.sync_retries += 1;
                        let delay = sync_retry_delay(attempt);
                        log::warn!("sync failed ({e}), retry {} in {delay:?}", attempt + 1);
                        shell.status = Some("Offline, reconnecting…".into());
                        shell.status_is_error = false;
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(delay).await;
                            let _ = this.update(cx, |shell, cx| {
                                if shell.sync_retries == attempt + 1 {
                                    shell.sync(cx);
                                }
                            });
                        })
                        .detach();
                    }
                    Err(e) => {
                        shell.loaded = true;
                        shell.notify_error(format!("Couldn't refresh your chats: {e}"), cx)
                    }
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
        self.loaded = true;
        let my_name = self.backend().map(|b| b.my_name.clone()).unwrap_or_default();
        // Listed with the chats but not in CSA's `chats`: notes to self (a private feed) and the
        // dev meeting (a Meet now, never in CSA; its time comes from the message cache).
        // CSA lists `48:notes` twice in `privateFeeds` (live, 2026-11-23): the first one is kept.
        let mut extra: Vec<Chat> = data
            .sidebar
            .private_feeds
            .iter()
            .find(|f| f.id == "48:notes")
            .map(|f| Chat { title: Some(format!("{my_name} (You)")), is_read: true, ..f.clone() })
            .into_iter()
            .collect();
        if let Some(b) = self.backend() {
            if let Some(id) = crate::call::dev_meeting(&b).map(|m| m.thread_id).filter(|id| !data.sidebar.chats.iter().any(|c| &c.id == id)) {
                let last = b.cached_window(&id, 1).pop().map(|m| LastMessage {
                    id: m.id,
                    message_type: m.message_type,
                    content: m.content,
                    original_arrival_time: m.arrival_time.or(m.compose_time),
                    ..Default::default()
                });
                let title = Some(crate::call::DEV_MEETING_TITLE.to_string());
                extra.push(Chat { id, title, chat_type: "meeting".into(), is_read: true, last_message: last, ..Default::default() });
            }
        }
        let by_id: HashMap<&str, &Chat> = data.sidebar.chats.iter().chain(&extra).map(|c| (c.id.as_str(), c)).collect();
        let mut rows = Vec::new();
        let mut pinned = HashSet::new();
        let mut sections = Vec::new();
        let folders = data.sidebar.conversation_folders.as_ref().map(|f| f.conversation_folders.clone()).unwrap_or_default();
        // User sections: Favorites and custom folders (system folders are dynamic).
        let user_folders =
            folders.iter().filter(|f| !f.is_deleted && !matches!(f.folder_type.as_str(), "RecentChats" | "TeamsAndChannels"));
        for folder in user_folders {
        sections.push(Section { id: folder.id.clone(), name: folder.name.clone() });
        // Collapsed state is synced with Teams.
        if folder.is_expanded == Some(false) {
            self.collapsed.insert(folder.id.clone());
        } else {
            self.collapsed.remove(&folder.id);
        }
        for item in &folder.conversation_folder_items {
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
                    hidden: false,
                    partner: None,
                    favorite: true,
                    section: None,
                    kind: RowKind::Notes,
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
                    hidden: false,
                    partner: None,
                    favorite: true,
                    section: None,
                    kind: RowKind::Channel,
                    picture: team.group_id().map(|g| RowPicture::Team(g.to_string())).unwrap_or(RowPicture::Initials),
                })
            };
            if let Some(mut row) = row {
                row.section = Some(folder.id.clone());
                pinned.insert(row.id.clone());
                rows.push(row);
            }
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
            .filter(|c| show_hidden || ((!c.hidden || c.is_one_on_one) && !c.hidden_by_me()))
            .collect();
        // The extra rows have no `id`-carrying message when uncached; they still show, sorted last.
        recent.extend(extra.iter().filter(|c| !pinned.contains(&c.id)));
        sort_by_recency(&mut recent);
        rows.extend(recent.into_iter().map(|c| chat_row(c, &data, me, false)));
        // Notes to self shows my own picture and presence, like Teams.
        if let Some(row) = rows.iter_mut().find(|r| r.id == "48:notes") {
            row.partner = extra.first().and_then(|n| n.members.first()).map(|m| m.mri.clone());
        }
        self.chats = rows;
        self.sections = sections;
        self.team_view = data
            .sidebar
            .teams
            .iter()
            .filter(|t| !t.is_archived)
            .map(|t| {
                let mut channels: Vec<_> = t.channels.iter().filter(|c| c.is_shown()).collect();
                channels.sort_by_key(|c| (!c.is_general, c.display_name.to_lowercase()));
                (t.id.clone(), channels.into_iter().map(|c| c.id.clone()).collect())
            })
            .collect();
        self.data = Some(data);
        self.rebuild_list();
        self.update_badge();
    }

    fn rebuild_list(&mut self) {
        let Some(data) = &self.data else { return };
        let rows: Vec<chat_list::RowInfo> = self
            .chats
            .iter()
            .map(|r| chat_list::RowInfo { name: &r.name, kind: r.kind, unread: r.unread, section: r.section.as_deref() })
            .collect();
        let teams: Vec<chat_list::TeamInfo> = self
            .team_view
            .iter()
            .filter_map(|(team_id, channel_ids)| {
                let team = data.sidebar.teams.iter().find(|t| &t.id == team_id)?;
                let channels = channel_ids
                    .iter()
                    .filter_map(|id| team.channels.iter().find(|c| &c.id == id).map(|c| c.display_name.as_str()))
                    .collect();
                Some(chat_list::TeamInfo { name: &team.display_name, channels })
            })
            .collect();
        let expanded: HashSet<usize> =
            self.team_view.iter().enumerate().filter(|(_, (id, _))| self.expanded_teams.contains(id)).map(|(i, _)| i).collect();
        let items = chat_list::build(&chat_list::Input {
            rows: &rows,
            sections: &self.sections,
            teams: &teams,
            filter: self.filter,
            query: Some(self.list_query.as_str()).filter(|q| !q.is_empty()),
            collapsed: &self.collapsed,
            expanded_teams: &expanded,
        });
        let scroll = self.chat_list.logical_scroll_top();
        self.chat_list.reset(items.len());
        self.chat_list.scroll_to(scroll);
        self.list_items = items;
    }

    fn toggle_section(&mut self, key: String, cx: &mut Context<Self>) {
        let expanded = self.collapsed.remove(&key);
        if !expanded {
            self.collapsed.insert(key.clone());
        }
        self.rebuild_list();
        cx.notify();
        // User sections sync their state with Teams; the server's answer (merged, no full
        // resync) keeps the folder version current for the next change.
        if self.sections.iter().any(|s| s.id == key) {
            self.folder_op(FolderOp::Expand { folder: key, expanded }, cx);
        }
    }

    /// Channels (and teams) as listed in the sidebar; before the first sidebar, by id format.
    fn is_channel(&self, conv: &str) -> bool {
        match &self.data {
            Some(d) => d.sidebar.is_channel(conv),
            None => conv.ends_with("@thread.tacv2") || conv.ends_with("@thread.skype"),
        }
    }

    fn tenant(&self) -> Option<String> {
        self.backend().map(|b| b.tenant.clone())
    }

    fn folders(&self) -> Option<teams_core::csa::ConversationFolders> {
        self.data.as_ref()?.sidebar.conversation_folders.clone()
    }

    fn folder_op(&mut self, op: FolderOp, cx: &mut Context<Self>) {
        let (Some(backend), Some(folders)) = (self.backend(), self.folders()) else { return };
        let task = backend.folder_op(op, folders);
        let seq = self.sidebar_results.issue();
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |shell, cx| {
                match result {
                    Ok(data) => {
                        if let Some(b) = shell.backend().filter(|_| shell.sidebar_results.accept(seq)) {
                            shell.set_data(data, &b.me);
                        }
                    }
                    Err(e) => shell.notify_error(format!("Could not update sections: {e}"), cx),
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// Drop of a dragged row onto row `target` (or a section header when `target` is None).
    fn drop_row(&mut self, dragged: &DraggedRow, target_section: Option<String>, target: Option<String>, cx: &mut Context<Self>) {
        if dragged.section == target_section {
            // Reorder inside a user section ("Chats" is ordered by recency).
            // A drop on the section's own header moves the item to the end.
            let Some(folder) = target_section else { return };
            if target.as_deref() == Some(dragged.conv.as_str()) {
                return;
            }
            // The server wants every item of the section, including ones the list doesn't show.
            let Some(mut order) = self.folders().and_then(|f| {
                let items = &f.live().find(|f| f.id == folder)?.conversation_folder_items;
                Some(items.iter().map(|i| i.conversation_id.clone()).collect::<Vec<_>>())
            }) else {
                return;
            };
            reorder(&mut order, &dragged.conv, target.as_deref());
            // Instant local feedback (a section's rows are contiguous); the server confirms with a resync.
            let at = self.chats.iter().position(|r| r.section.as_deref() == Some(folder.as_str())).unwrap_or(0);
            let (mut in_folder, mut rows): (Vec<ChatRow>, Vec<ChatRow>) =
                std::mem::take(&mut self.chats).into_iter().partition(|r| r.section.as_deref() == Some(folder.as_str()));
            in_folder.sort_by_key(|r| order.iter().position(|c| *c == r.id).unwrap_or(usize::MAX));
            let at = at.min(rows.len());
            rows.splice(at..at, in_folder);
            self.chats = rows;
            self.rebuild_list();
            self.folder_op(FolderOp::Reorder { folder, order }, cx);
        } else {
            self.folder_op(FolderOp::Move { conv: dragged.conv.clone(), from: dragged.section.clone(), to: target_section }, cx);
        }
        cx.notify();
    }

    fn start_section_edit(&mut self, folder: Option<String>, current: &str, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = if folder.is_some() { "Section name" } else { "New section name" };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        input.update(cx, |i, cx| {
            i.set_value(current.to_string(), window, cx);
            i.focus(window, cx);
        });
        cx.subscribe_in(&input, window, |shell, input, event: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = event {
                let name = input.read(cx).value().trim().to_string();
                if let Some((folder, _)) = shell.section_edit.take()
                    && !name.is_empty()
                {
                    shell.folder_op(
                        match folder {
                            Some(folder) => FolderOp::Rename { folder, name },
                            None => FolderOp::Add(name),
                        },
                        cx,
                    );
                }
                cx.notify();
            }
        })
        .detach();
        self.section_edit = Some((folder, input));
        cx.notify();
    }

    /// Posts (`false`) or Files (`true`) for the open channel.
    fn show_channel_files(&mut self, files: bool, cx: &mut Context<Self>) {
        let (Some(backend), Some(view)) = (self.backend(), self.conversation.clone()) else { return };
        let conv = view.read(cx).conv().to_string();
        let ids = self.data.as_ref().and_then(|d| d.sidebar.channel(&conv)).and_then(|(t, c)| Some((t.group_id()?.to_string(), c.id.clone())));
        self.channel_files = match (files, ids) {
            (true, Some((group, channel))) => Some(cx.new(|cx| FilesView::new(backend, group, channel, cx))),
            _ => None,
        };
        let body = self.channel_files.clone().map(gpui::AnyView::from);
        view.update(cx, |v, cx| v.set_body(body, cx));
        cx.notify();
    }

    fn show_info(&mut self, subject: Option<InfoSubject>, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        self.info_panel = subject.map(|subject| {
            let panel = cx.new(|cx| InfoPanel::new(backend, subject, cx));
            cx.subscribe(&panel, |shell, _, _: &CloseInfo, cx| shell.show_info(None, cx)).detach();
            panel
        });
        cx.notify();
    }

    /// Opens or closes the open channel's info (the header's ⓘ).
    fn toggle_channel_info(&mut self, cx: &mut Context<Self>) {
        let Some(conv) = self.conversation.as_ref().map(|v| v.read(cx).conv().to_string()) else { return };
        if self.info_panel.as_ref().is_some_and(|p| p.read(cx).is_about(&conv)) {
            return self.show_info(None, cx);
        }
        let subject = self.data.as_ref().and_then(|d| d.sidebar.channel(&conv)).map(|(team, channel)| InfoSubject::Channel { team: team.clone(), channel_id: channel.id.clone() });
        self.show_info(subject, cx);
    }

    fn show_team_info(&mut self, team_id: &str, cx: &mut Context<Self>) {
        let Some(team) = self.data.as_ref().and_then(|d| d.sidebar.teams.iter().find(|t| t.id == team_id)).cloned() else { return };
        // The panel sits beside a conversation: open the team's General channel if none is.
        self.join_page = None;
        self.saved = None;
        if self.conversation.is_none() {
            self.open(team.id.clone(), team.display_name.clone().into(), cx);
        }
        self.show_info(Some(InfoSubject::Team(team)), cx);
    }

    fn open_join_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        let page = cx.new(|cx| JoinTeamsPage::new(backend, window, cx));
        cx.subscribe(&page, |shell, _, _: &TeamJoined, cx| shell.sync(cx)).detach();
        self.join_page = Some(page);
        self.saved = None;
        self.tab = Tab::Chat;
        self.search = None;
        cx.notify();
    }

    /// Teams' "Leave team" after a confirmation. Built from the official client's bundle; not run live.
    fn confirm_leave_team(&mut self, team_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        let Some(team) = self.data.as_ref().and_then(|d| d.sidebar.teams.iter().find(|t| t.id == team_id)).cloned() else { return };
        let Some(group) = team.group_id().map(str::to_string) else { return };
        let detail = "You'll no longer have access to its channels, posts and files.";
        let answer = window.prompt(PromptLevel::Warning, &format!("Leave the team \"{}\"?", team.display_name), Some(detail), &["Leave", "Cancel"], cx);
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let (id, me) = (team.id.clone(), format!("8:orgid:{}", backend.me));
            let result = backend.call(move |s| async move { teams_core::teams::leave(&s, &id, &group, &me).await }).await;
            let _ = this.update(cx, |shell, cx| match result.map_err(|e| e.to_string()).and_then(|r| r) {
                Ok(()) => {
                    shell.notify_info(format!("You left {}.", team.display_name), cx);
                    shell.sync(cx);
                }
                Err(e) => shell.notify_error(format!("Couldn't leave {}: {e}", team.display_name), cx),
            });
        })
        .detach();
    }

    fn toggle_team(&mut self, team: usize, cx: &mut Context<Self>) {
        let Some((id, _)) = self.team_view.get(team) else { return };
        if !self.expanded_teams.remove(id) {
            self.expanded_teams.insert(id.clone());
        }
        self.rebuild_list();
        cx.notify();
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = if self.filter == filter { Filter::All } else { filter };
        self.rebuild_list();
        cx.notify();
    }

    /// List search box: filters chats/channels by name; people after a short pause.
    fn set_list_query(&mut self, query: String, cx: &mut Context<Self>) {
        if query == self.list_query {
            return;
        }
        self.list_query = query.clone();
        self.list_people.clear();
        self.rebuild_list();
        cx.notify();
        let Some(backend) = self.backend() else { return };
        if query.trim().chars().count() < 2 {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            let still_current = this.update(cx, |shell, _| shell.list_query == query).unwrap_or(false);
            if !still_current {
                return;
            }
            let task = backend.search_people(query.clone());
            let people = task.await.ok().and_then(|r| r.ok()).unwrap_or_default();
            let _ = this.update(cx, |shell, cx| {
                if shell.list_query == query {
                    shell.list_people = people;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        self.state = State::SignedOut { busy: true, error: None };
        // The webview needs its own main thread/event loop, so sign-in runs as `parley --login`.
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

    /// Asks first: signing in again means the whole sign-in, MFA included.
    pub fn confirm_sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Ready(_)) {
            return;
        }
        let detail = "You'll need to sign in again, MFA included.";
        let answer = window.prompt(PromptLevel::Warning, &format!("Sign out of {}?", crate::APP_NAME), Some(detail), &["Sign out", "Cancel"], cx);
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |shell, cx| shell.sign_out(cx));
            }
        })
        .detach();
    }

    /// Leaves the call, stops the backend, deletes the session and the local data, and starts
    /// over on the welcome screen (same process; the settings are kept).
    fn sign_out(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend() else { return };
        self.leave_call_blocking(cx);
        let result = backend.sign_out(&self.settings);
        let window_active = self.window_active;
        *self = Self::new(cx);
        self.window_active = window_active;
        if let Err(e) = result {
            let text: SharedString = format!("Sign out failed: {e}").into();
            match &mut self.state {
                // The Keychain item went, the files didn't: still signed out.
                State::SignedOut { error, .. } => *error = Some(text),
                State::Ready(_) => self.notify_error(text, cx),
            }
        }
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
        self.saved = None;
        let members = self.members(&conv);
        let (groups, team) = self.data.as_ref().map(|d| crate::composer::group_mentions(&d.sidebar, &conv)).unwrap_or_default();
        let (active, is_channel) = (self.window_active, self.is_channel(&conv));
        let join_url = self.data.as_ref().and_then(|d| d.sidebar.chats.iter().find(|c| c.id == conv)).and_then(|c| {
            c.meeting_information.as_ref().and_then(|m| m.meeting_join_url.clone())
        });
        let join = crate::call::meeting_join(&conv, join_url.as_deref(), crate::call::dev_meeting(&backend), &backend.tenant);
        let names = self.data.as_ref().and_then(|d| d.sidebar.channel(&conv)).map(|(team, channel)| crate::links::ChannelNames {
            group_id: team.group_id().map(Into::into),
            team: team.display_name.clone(),
            channel: channel.display_name.clone(),
        });
        let manage = cx.new(|_| crate::chat_manage::ChatManage::new(backend.clone()));
        let target = conv.clone();
        cx.subscribe(&manage, move |shell, _, e: &crate::chat_manage::ChatCmd, cx| shell.manage_chat(target.clone(), None, Some(e.0.clone()), cx))
            .detach();
        let view = cx.new(|cx| {
            let mut view = ConversationView::new(backend, conv, title, members, is_channel, active, cx);
            view.set_join(join);
            view.set_groups(groups, team);
            view.set_channel_names(names);
            view.set_manage(manage);
            view
        });
        cx.subscribe(&view, |shell, _, event: &OpenChatWith, cx| shell.open_chat_with(&event.0, cx)).detach();
        cx.subscribe(&view, |shell, _, e: &JoinMeeting, cx| shell.join_meeting(e.meeting.clone(), e.title.clone(), &e.source, true, cx)).detach();
        cx.subscribe(&view, |shell, _, e: &OpenLink, cx| shell.open_link(&e.0, cx)).detach();
        cx.subscribe(&view, |shell, _, _: &JumpMissed, cx| {
            shell.notify_info("Couldn't find that message in the history; showing the latest messages.", cx)
        })
        .detach();
        cx.subscribe(&view, |shell, _, e: &ForwardMessage, cx| {
            shell.forward_request = Some(e.0.clone());
            cx.notify();
        })
        .detach();
        cx.subscribe(&view, |shell, _, e: &MarkedUnread, cx| {
            if let Some(row) = shell.chats.iter_mut().find(|r| r.id == e.0) {
                row.unread = true;
            }
            shell.update_badge();
            cx.notify();
        })
        .detach();
        if is_channel {
            let (shell, conv) = (cx.entity().downgrade(), view.read(cx).conv().to_string());
            view.update(cx, |v, _| v.set_header_extra(Some(Rc::new(move |_, cx| channel_header(&shell, &conv, cx)))));
        }
        self.channel_files = None;
        self.info_panel = None;
        self.join_page = None;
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
                self.notify_info("No existing chat with this person yet; starting new chats is coming.", cx);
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
            .gap(SPACE_4)
            .child(
                gpui::img(Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, include_bytes!("../assets/parley-logo.svg").to_vec())))
                    .size(rems(7.5)),
            )
            .child(div().text_2xl().font_weight(FontWeight::SEMIBOLD).child(format!("Welcome to {}", crate::APP_NAME)))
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

    /// The sidebar (Mail-like): the sections as rows with a count, then the signed-in person with
    /// their status and the Settings gear. It paints only a translucent wash over the window's blur.
    fn render_sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme::palette(cx);
        // sidebars.md › Desktop: a narrow window folds the sidebar to its icons.
        let compact = window.viewport_size().width < px(1000.);
        let activity_unread = self.activities.iter().filter(|a| !a.is_read).count();
        let missed_calls = self.calls.as_ref().map_or(0, |c| c.read(cx).unseen_missed());
        let item = |tab: Tab, icon: Icon, label: &'static str, cx: &mut Context<Self>| {
            let active = self.tab == tab && self.search.is_none() && self.saved.is_none();
            let theme = cx.theme();
            let count = match tab {
                Tab::Activity => activity_unread,
                Tab::Calls => missed_calls,
                _ => 0,
            };
            div()
                .id(label)
                .relative()
                .flex_none()
                .h(SPACE_8)
                .mx(theme::PILL_INSET)
                .px(SPACE_3)
                .flex()
                .items_center()
                .when(compact, |d| d.justify_center())
                .gap(SPACE_2)
                .rounded(px(6.))
                .text_sm()
                .cursor_pointer()
                .when(active, |d| d.bg(palette.selection).text_color(palette.on_selection))
                .when(!active, |d| d.hover(|d| d.bg(theme.list_hover)))
                .child(icon.size_4().text_color(if active { palette.on_selection } else { theme.primary }))
                .when(!compact, |d| d.child(div().flex_1().child(label)))
                .when(compact, |d| d.tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(label).build(window, cx)))
                .when(count > 0 && compact, |d| d.child(div().absolute().top(px(3.)).right(px(3.)).child(unread_dot(theme))))
                .when(count > 0 && !compact, |d| {
                    // Mail's sidebar count: secondary text, white on the selection.
                    d.child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(if active { palette.on_selection } else { theme.muted_foreground }).child(count.to_string()))
                })
                .on_click(cx.listener(move |shell, _, _, cx| shell.show_tab(tab, cx)))
        };
        let theme = cx.theme();
        let me_name = self.backend().map(|b| b.my_name.clone()).unwrap_or_default();
        let (my_a, my_activity) = self.my_presence.clone().unwrap_or_default();
        let me_button = div()
            .id("me")
            .flex_1()
            .min_w_0()
            .h(rems(2.75))
            .px(SPACE_3)
            .flex()
            .items_center()
            .gap(SPACE_2)
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|d| d.bg(theme.list_hover))
            .child(presence_halo(crate::avatar::sized(self.avatar_for(self.backend().map(|b| format!("8:orgid:{}", b.me)).as_deref(), &me_name), theme::AVATAR_SM), Some((my_a, &my_activity))))
            .when(!compact, |d| d.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(me_name.to_string()))
                    .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(status_text(my_a, &my_activity))),
            ))
            .on_click(cx.listener(|shell, _, _, cx| {
                shell.status_menu_open = !shell.status_menu_open;
                cx.notify();
            }));
        div()
            .w(rems(if compact { SIDEBAR_COMPACT_W } else { SIDEBAR_W }))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(palette.sidebar)
            .border_r_1()
            .border_color(theme.border)
            // The traffic lights' row: the first item starts 12 pt under the lights (they don't zoom).
            .child(drag_area().h(px(crate::TRAFFIC_LIGHTS.y + 14. + 12.)).flex_none())
            .child(item(Tab::Activity, Icon::new(IconName::Bell), "Activity", cx))
            .child(item(Tab::Chat, Icon::new(IconName::MessagesSquare), "Chat", cx))
            .child(item(Tab::Calendar, Icon::new(IconName::Calendar), "Calendar", cx))
            .child(item(Tab::Calls, Icon::empty().path("icons/phone.svg"), "Calls", cx))
            .child(drag_area().flex_1())
            .child(
                div()
                    .mx(theme::PILL_INSET)
                    .mb(theme::PILL_INSET)
                    .flex()
                    .when(compact, |d| d.flex_col())
                    .items_center()
                    .gap(SPACE_1)
                    .child(me_button)
                    .child(Button::new("settings").ghost().small().icon(IconName::Settings).tooltip("Settings (⌘,)").on_click(|_, _, cx| cx.defer(crate::settings_window::open))),
            )
    }

    /// A section from the sidebar or the View menu (⌘1–⌘4).
    fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.saved = None;
        self.search = None;
        if tab == Tab::Calls
            && let Some(calls) = &self.calls
        {
            calls.update(cx, |v, cx| v.mark_seen(cx));
        }
        cx.notify();
    }

    fn render_list_pane(&self, search: Option<Entity<InputState>>, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.tab {
            Tab::Chat => self.render_chats(cx).into_any_element(),
            Tab::Activity => self.render_activity(cx).into_any_element(),
            Tab::Calendar | Tab::Calls => div()
                .p(SPACE_4)
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Coming soon (M7).")
                .into_any_element(),
        };
        let theme = cx.theme();
        div()
            .w(rems(LIST_W))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::palette(cx).list_pane)
            .border_r_1()
            .border_color(theme.border)
            .children(search.filter(|_| self.tab == Tab::Chat).map(|input| {
                div()
                    .px(theme::PANE_KEYLINE)
                    .pt(SPACE_3)
                    .on_key_down(cx.listener(|shell, ev: &gpui::KeyDownEvent, window, cx| {
                        if ev.keystroke.key == "escape" {
                            shell.clear_search(window, cx);
                        }
                    }))
                    .child(Input::new(&input))
            }))
            .when(self.tab == Tab::Chat, |d| d.child(self.render_filter_chips(cx)))
            .children(self.section_edit.as_ref().filter(|_| self.tab == Tab::Chat).map(|(_, input)| {
                div()
                    .px(theme::PANE_KEYLINE)
                    .pb(SPACE_2)
                    .on_key_down(cx.listener(|shell, ev: &gpui::KeyDownEvent, _, cx| {
                        if ev.keystroke.key == "escape" {
                            shell.section_edit = None;
                            cx.notify();
                        }
                    }))
                    .child(Input::new(input))
            }))
            .when(self.tab == Tab::Chat && !self.list_people.is_empty(), |d| d.child(self.render_list_people(cx)))
            .child(div().flex_1().min_h_0().child(body))
    }

    /// The toolbar's part over the list pane: the section's title and its actions.
    fn list_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let title = match self.tab {
            Tab::Activity => "Activity",
            Tab::Chat => "Chat",
            Tab::Calendar => "Calendar",
            Tab::Calls => "Calls",
        };
        let title = if self.search.is_some() { "Search" } else if self.saved.is_some() { "Saved" } else { title };
        div()
            .w(rems(LIST_W))
            .flex_none()
            .h_full()
            .pl(theme::PANE_KEYLINE)
            .pr(theme::PANE_KEYLINE - SPACE_1)
            .flex()
            .items_center()
            .justify_between()
            .child(drag_area().flex_1().h_full().flex().items_center().text_base().font_weight(FontWeight::BOLD).child(title))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_2)
                    .children(self.syncing.then(|| div().text_xs().text_color(theme.muted_foreground).child("Syncing…")))
                    .when(self.tab == Tab::Activity, |d| {
                        let shell = cx.entity().downgrade();
                        d.child(
                            Button::new("activity-search")
                                .ghost()
                                .small()
                                .icon(IconName::Search)
                                .tooltip("Filter activity")
                                .on_click(cx.listener(|shell, _, window, cx| shell.toggle_activity_search(window, cx))),
                        )
                        .child(Button::new("activity-more").ghost().small().icon(IconName::Ellipsis).dropdown_menu_with_anchor(
                            gpui::Anchor::TopRight,
                            move |menu, _, _| {
                                let s1 = shell.clone();
                                menu.item(PopupMenuItem::new("Mark all as read").on_click(move |_, _, cx| {
                                    if let Some(s) = s1.upgrade() {
                                        s.update(cx, |s, cx| s.mark_all_activity_read(cx));
                                    }
                                }))
                                .item(PopupMenuItem::new("Notification settings").on_click(|_, _, cx| cx.defer(crate::settings_window::open)))
                            },
                        ))
                    })
                    .when(self.tab == Tab::Chat, |d| {
                        d.child(
                            Button::new("new-section")
                                .ghost()
                                .small()
                                .icon(IconName::FolderPlus)
                                .tooltip("New section")
                                .on_click(cx.listener(|shell, _, window, cx| shell.start_section_edit(None, "", window, cx))),
                        )
                    }),
            )
    }

    fn render_chats(&self, cx: &mut Context<Self>) -> impl IntoElement {
        list(
            self.chat_list.clone(),
            cx.processor(|shell, ix: usize, _window, cx| {
                let selected = shell.selected(cx);
                match shell.list_items.get(ix).cloned() {
                    Some(Item::Header { key, label, collapsed }) => shell.render_section_header(ix, key, label, collapsed, cx),
                    Some(Item::Row(row)) => shell.render_chat_row(row, selected.as_deref(), cx),
                    Some(Item::Team { team, expanded }) => shell.render_team_item(team, expanded, cx),
                    Some(Item::Channel { team, channel }) => shell.render_channel_item(team, channel, selected.as_deref(), cx),
                    None => div().into_any_element(),
                }
            }),
        )
        .size_full()
    }

    /// Right-click menu for a chat or channel row: sections, mute, unread, copy link.
    fn row_menu(
        &self,
        conv: String,
        section: Option<String>,
        muted: bool,
        unread: bool,
        hidden: bool,
        link: String,
        cx: &mut Context<Self>,
    ) -> impl Fn(gpui_component::menu::PopupMenu, &mut Window, &mut Context<gpui_component::menu::PopupMenu>) -> gpui_component::menu::PopupMenu + 'static {
        let shell = cx.entity().downgrade();
        let favorites = self.data.as_ref().and_then(|d| d.sidebar.favorites_folder()).map(|f| f.id.clone());
        let sections: Vec<Section> = self.sections.iter().filter(|s| Some(&s.id) != favorites.as_ref()).cloned().collect();
        let is_chat = !self.is_channel(&conv) && !conv.starts_with("48:");
        let channel_team = self.data.as_ref().and_then(|d| d.sidebar.channel(&conv)).map(|(t, _)| t.id.clone());
        move |mut menu, _, _| {
            let action = |label: String, f: Box<dyn Fn(&mut Shell, &mut Context<Shell>)>| {
                let shell = shell.clone();
                PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    if let Some(s) = shell.upgrade() {
                        s.update(cx, |s, cx| f(s, cx));
                    }
                })
            };
            // Pin = Teams' Favorites section, at the top of the list.
            if let Some(fav) = favorites.clone() {
                let pinned = section.as_deref() == Some(fav.as_str());
                let (c, from) = (conv.clone(), section.clone());
                let (from, to) = if pinned { (Some(fav), None) } else { (from, Some(fav)) };
                menu = menu.item(action(
                    (if pinned { "Unpin" } else { "Pin" }).into(),
                    Box::new(move |s, cx| s.folder_op(FolderOp::Move { conv: c.clone(), from: from.clone(), to: to.clone() }, cx)),
                ));
            }
            for target in &sections {
                if section.as_deref() == Some(target.id.as_str()) {
                    continue;
                }
                let (c, from, to) = (conv.clone(), section.clone(), target.id.clone());
                menu = menu.item(action(
                    format!("Move to {}", target.name),
                    Box::new(move |s, cx| s.folder_op(FolderOp::Move { conv: c.clone(), from: from.clone(), to: Some(to.clone()) }, cx)),
                ));
            }
            if section.is_some() && section != favorites {
                let (c, from) = (conv.clone(), section.clone());
                let label = if is_chat { "Move to Chats" } else { "Remove from section" };
                menu = menu.item(action(label.into(), Box::new(move |s, cx| s.folder_op(FolderOp::Move { conv: c.clone(), from: from.clone(), to: None }, cx))));
            }
            menu = menu.separator();
            if is_chat {
                let (c1, c2) = (conv.clone(), conv.clone());
                menu = menu
                    .item(action(
                        (if muted { "Unmute" } else { "Mute" }).into(),
                        Box::new(move |s, cx| s.manage_chat(c1.clone(), None, Some(ChatOp::Mute(!muted)), cx)),
                    ))
                    .item(action(
                        (if unread { "Mark as read" } else { "Mark as unread" }).into(),
                        Box::new(move |s, cx| s.set_unread(c2.clone(), !unread, cx)),
                    ));
                let c3 = conv.clone();
                menu = menu.item(action(
                    (if hidden { "Unhide" } else { "Hide" }).into(),
                    Box::new(move |s, cx| s.manage_chat(c3.clone(), None, Some(ChatOp::Hide(!hidden)), cx)),
                ));
            }
            if let Some(team) = channel_team.clone() {
                use teams_core::notifications::{ChannelNotifications, Delivery};
                menu = menu.separator().label("Notifications");
                let presets = [
                    ("All new posts", ChannelNotifications { all_new_posts: Delivery::BannerAndFeed, include_replies: true, channel_mentions: Delivery::BannerAndFeed }),
                    ("New posts in feed only", ChannelNotifications { all_new_posts: Delivery::Feed, include_replies: false, channel_mentions: Delivery::BannerAndFeed }),
                    ("Mentions only (default)", ChannelNotifications::default()),
                    ("Off", ChannelNotifications { all_new_posts: Delivery::Off, include_replies: false, channel_mentions: Delivery::Off }),
                ];
                for (label, preset) in presets {
                    let (t, c) = (team.clone(), conv.clone());
                    menu = menu.item(action(label.into(), Box::new(move |s, cx| s.set_channel_notifications(t.clone(), c.clone(), preset.clone(), cx))));
                }
            }
            let link = link.clone();
            menu.item(PopupMenuItem::new("Copy link").on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(link.clone()))))
        }
    }

    fn render_filter_chips(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme::Palette { selection, on_selection, .. } = theme::palette(cx);
        let theme = cx.theme();
        chip_row().children(Filter::CHIPS.into_iter().map(|(filter, label)| {
            chip(label, self.filter == filter, selection, on_selection, theme).on_click(cx.listener(move |shell, _, _, cx| shell.set_filter(filter, cx)))
        }))
    }

    fn render_list_people(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .pb(SPACE_1)
            .child(div().px(theme::PANE_KEYLINE).pb(SPACE_1).text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child("People"))
            .children(self.list_people.iter().enumerate().map(|(i, p)| {
                let mri = p.mri.clone();
                div()
                    .id(("list-person", i))
                    .mx(theme::PILL_INSET)
                    .px(LIST_PAD)
                    .py(SPACE_1)
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap(SPACE_2)
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.list_hover))
                    .child(crate::avatar::sized(self.avatar_for(Some(&p.mri), &p.name), theme::AVATAR_MD))
                    .child(div().flex().flex_col().min_w_0().child(div().text_sm().truncate().child(p.name.clone())).child(
                        div().text_xs().truncate().text_color(theme.muted_foreground).child(p.email.clone()),
                    ))
                    .on_click(cx.listener(move |shell, _, _, cx| shell.open_chat_with(&mri, cx)))
            }))
    }

    fn render_section_header(&self, ix: usize, key: String, label: String, collapsed: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let is_user_section = self.sections.iter().any(|s| s.id == key);
        // Dropping on a section header moves the row into it ("Chats" = out of any section).
        let drop_section = if is_user_section { Some(key.clone()) } else { None };
        let droppable = is_user_section || key == chat_list::CHATS_KEY;
        let header = div()
            .id(("section", ix))
            .px(theme::PANE_KEYLINE)
            .pt(SPACE_4)
            .pb(SPACE_1)
            .flex()
            .items_center()
            .gap(SPACE_1)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .child(Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).size_3())
            .child(label.clone())
            .on_click(cx.listener({
                let key = key.clone();
                move |shell, _, _, cx| shell.toggle_section(key.clone(), cx)
            }))
            .when(droppable, |d| {
                d.drag_over::<DraggedRow>(|style, _, _, cx| style.bg(cx.theme().list_hover)).on_drop(cx.listener(
                    move |shell, dragged: &DraggedRow, _, cx| shell.drop_row(dragged, drop_section.clone(), None, cx),
                ))
            });
        if key == chat_list::TEAMS_KEY {
            let join = Button::new("join-team").ghost().xsmall().icon(IconName::Plus).tooltip("Join a team").on_click(cx.listener(|shell, _, window, cx| {
                cx.stop_propagation();
                shell.open_join_page(window, cx)
            }));
            return header.child(div().flex_1()).child(join).into_any_element();
        }
        if !is_user_section {
            return header.into_any_element();
        }
        let shell = cx.entity().downgrade();
        header
            .context_menu(move |menu, _, _| {
                let (s1, s2, k1, k2, l) = (shell.clone(), shell.clone(), key.clone(), key.clone(), label.clone());
                menu.item(PopupMenuItem::new("Rename section").on_click(move |_, window, cx| {
                    if let Some(s) = s1.upgrade() {
                        s.update(cx, |s, cx| s.start_section_edit(Some(k1.clone()), &l, window, cx));
                    }
                }))
                .item(PopupMenuItem::new("Delete section").on_click(move |_, _, cx| {
                    if let Some(s) = s2.upgrade() {
                        s.update(cx, |s, cx| s.folder_op(FolderOp::Delete(k2.clone()), cx));
                    }
                }))
            })
            .into_any_element()
    }

    fn render_team_item(&self, t: usize, expanded: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let Some(team) = self.team_view.get(t).and_then(|(id, _)| self.data.as_ref()?.sidebar.teams.iter().find(|x| &x.id == id)) else {
            return div().into_any_element();
        };
        let avatar = {
            let a = crate::avatar::sized(Avatar::new().name(avatar_name(&team.display_name)), theme::AVATAR_SM);
            match (self.backend(), team.group_id()) {
                (Some(b), Some(g)) => match b.team_avatar(g, &team.display_name) {
                    Some(img) => a.src(gpui::ImageSource::Image(img)),
                    None => a,
                },
                _ => a,
            }
        };
        div()
            .px(theme::PILL_INSET)
            .child(
                div()
                    .id(("team", t))
                    .h(SPACE_8)
                    .px(LIST_PAD)
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap(SPACE_2)
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.list_hover))
                    .child(Icon::new(if expanded { IconName::ChevronDown } else { IconName::ChevronRight }).size_4())
                    .child(avatar)
                    .child(div().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(team.display_name.clone()))
                    .on_click(cx.listener(move |shell, _, _, cx| shell.toggle_team(t, cx)))
                    .context_menu({
                        let (shell, id) = (cx.entity().downgrade(), team.id.clone());
                        move |menu, _, _| {
                            let (s1, s2, i1, i2) = (shell.clone(), shell.clone(), id.clone(), id.clone());
                            menu.item(PopupMenuItem::new("Team info").icon(IconName::Info).on_click(move |_, _, cx| {
                                if let Some(s) = s1.upgrade() {
                                    s.update(cx, |s, cx| s.show_team_info(&i1, cx));
                                }
                            }))
                            .item(PopupMenuItem::new("Leave team").icon(IconName::LogOut).on_click(move |_, window, cx| {
                                if let Some(s) = s2.upgrade() {
                                    s.update(cx, |s, cx| s.confirm_leave_team(&i2, window, cx));
                                }
                            }))
                        }
                    }),
            )
            .into_any_element()
    }

    fn render_channel_item(&self, t: usize, c: usize, selected: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let found = self.team_view.get(t).and_then(|(team_id, channels)| {
            let team = self.data.as_ref()?.sidebar.teams.iter().find(|x| &x.id == team_id)?;
            let channel = team.channels.iter().find(|x| Some(&x.id) == channels.get(c))?;
            Some((team, channel))
        });
        let Some((team, channel)) = found else { return div().into_any_element() };
        let (id, title) = (channel.id.clone(), SharedString::from(format!("{} › {}", team.display_name, channel.display_name)));
        let is_selected = selected == Some(channel.id.as_str());
        let unread = self.chats.iter().any(|r| r.id == channel.id && r.unread);
        let palette = theme::palette(cx);
        let secondary = if is_selected { palette.on_selection } else { theme.muted_foreground };
        let row = div()
            .id(SharedString::from(format!("channel-{}", channel.id)))
            .h(SPACE_8)
            .pr(LIST_PAD)
            .rounded(px(6.))
            .flex()
            .items_center()
            .text_sm()
            .cursor_pointer()
            .when(is_selected, |d| d.bg(palette.selection).text_color(palette.on_selection))
            .when(!is_selected, |d| d.hover(|d| d.bg(theme.list_hover)))
            .child(dot_gutter(unread.then(|| unread_dot(theme).when(is_selected, |d| d.bg(palette.on_selection)))))
            // Under the team's avatar: chevron (16) + gap (8) past the keyline.
            .child(div().ml(SPACE_6).min_w_0().truncate().when(unread, |d| d.font_weight(FontWeight::BOLD)).child(channel.display_name.clone()))
            .children(crate::team_pages::kind_icon(channel.kind()).map(|i| i.size_3().ml(SPACE_1).flex_none().text_color(secondary)))
            .child(div().flex_1())
            .on_click(cx.listener({
                let (id, title) = (id.clone(), title.clone());
                move |shell, _, _, cx| shell.open(id.clone(), title.clone(), cx)
            }));
        let link = crate::links::channel(&channel.id, &channel.display_name, team.group_id(), self.tenant().as_deref());
        let section = self.chats.iter().find(|r| r.id == channel.id).and_then(|r| r.section.clone());
        let dragged = DraggedRow { conv: channel.id.clone(), section: section.clone(), name: channel.display_name.clone().into() };
        let menu = self.row_menu(id, section, false, false, false, link, cx);
        let row = row.on_drag(dragged, |d, _, _, cx| cx.new(|_| DragPreview(d.name.clone())));
        div().px(theme::PILL_INSET).child(row.context_menu(menu)).into_any_element()
    }

    fn render_chat_row(&self, ix: usize, selected: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let row = &self.chats[ix];
        let theme = cx.theme();
        let is_selected = selected == Some(row.id.as_str());
        let (id, name) = (row.id.clone(), row.title.clone());
        // Muted chats keep their unread state, but quietly: no tint, bold or dot (like Teams).
        let loud = row.unread && !row.muted;
        let palette = theme::palette(cx);
        // Mail's selection: an accent fill, its text white.
        let (fg, secondary) = if is_selected { (palette.on_selection, palette.on_selection) } else { (theme.foreground, theme.muted_foreground) };
        let presence = row.partner.as_ref().and_then(|p| self.presence.get(p)).map(|(a, activity)| (*a, activity.as_str()));
        let item = div()
            .id(ix)
            .size_full()
            .pr(LIST_PAD)
            .rounded(px(8.))
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(fg)
            .when(is_selected, |d| d.bg(palette.selection))
            .when(!is_selected, |d| d.hover(|d| d.bg(theme.list_hover)))
            // Mail: the unread dot sits in a leading gutter.
            .child(dot_gutter(loud.then(|| unread_dot(theme).when(is_selected, |d| d.bg(palette.on_selection)))))
            .child(presence_halo(crate::avatar::sized(self.row_avatar(row), theme::AVATAR_MD), presence))
            .child(
                div()
                    .ml(SPACE_3)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .gap(SPACE_2)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(if loud { FontWeight::BOLD } else { FontWeight::SEMIBOLD })
                                    .child(row.name.clone()),
                            )
                            .when(row.muted && row.kind != RowKind::Notes, |d| {
                                d.child(Icon::new(Lucide::BellOff).size_3().flex_none().text_color(secondary))
                            })
                            .child(div().flex_none().text_xs().text_color(secondary).child(row.time.clone())),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .text_color(if loud { fg } else { secondary })
                            .child(row.preview.clone()),
                    ),
            )
            .on_click(cx.listener(move |shell, _, _, cx| shell.open(id.clone(), name.clone(), cx)));
        let link = self.conv_link(&row.id);
        let is_chat = matches!(row.kind, RowKind::Chat | RowKind::Meeting);
        let menu = self.row_menu(row.id.clone(), row.section.clone(), is_chat && row.muted, is_chat && row.unread, row.hidden, link, cx);
        let dragged = DraggedRow { conv: row.id.clone(), section: row.section.clone(), name: row.name.clone() };
        let (target_section, target) = (row.section.clone(), row.id.clone());
        let item = item
            .on_drag(dragged, |d, _, _, cx| cx.new(|_| DragPreview(d.name.clone())))
            .drag_over::<DraggedRow>(|style, _, _, cx| style.border_t_2().border_color(cx.theme().primary))
            .on_drop(cx.listener(move |shell, dragged: &DraggedRow, _, cx| {
                shell.drop_row(dragged, target_section.clone(), Some(target.clone()), cx)
            }))
            .context_menu(menu);
        div().w_full().h(rems(CHAT_ROW_HEIGHT)).px(theme::PILL_INSET).child(item).into_any_element()
    }

    fn render_status_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let current = self.my_presence.as_ref().map(|(a, _)| *a);
        let entry = |id: SharedString, dot: Availability, label: &'static str, active: bool, theme: &gpui_component::Theme| {
            div()
                .id(id)
                .px(SPACE_3)
                .py(SPACE_1)
                .flex()
                .items_center()
                .gap(SPACE_2)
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
            .bottom(rems(3.5))
            .left(rems(0.75))
            .w(rems(13.75))
            .py(SPACE_1)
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
        menu.child(div().h(px(1.)).my(SPACE_1).bg(theme.border)).child(
            div()
                .id("status-reset")
                .px(SPACE_3)
                .py(SPACE_1)
                .text_sm()
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover))
                .child("Reset status")
                .on_click(cx.listener(|shell, _, _, cx| shell.set_status(None, cx))),
        )
        .child(div().h(px(1.)).my(SPACE_1).bg(theme.border))
        .child(
            div()
                .id("saved")
                .px(SPACE_3)
                .py(SPACE_1)
                .flex()
                .items_center()
                .gap(SPACE_2)
                .text_sm()
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover))
                .child(Icon::new(gpui_kit_assets::IconName::Bookmark).size_4())
                .child("Saved")
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.status_menu_open = false;
                    shell.open_saved(cx);
                })),
        )
        .child(div().h(px(1.)).my(SPACE_1).bg(theme.border))
        .child(
            div()
                .id("sign-out")
                .px(SPACE_3)
                .py(SPACE_1)
                .text_sm()
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover))
                .child("Sign out")
                .on_click(cx.listener(|shell, _, window, cx| {
                    shell.status_menu_open = false;
                    shell.confirm_sign_out(window, cx);
                })),
        )
    }

}

/// A channel's header extras, like Teams: the lock/shared icon, Posts and Files tabs, and
/// Channel info at the right.
/// Drawn inside the conversation's render, so it must not read the conversation view itself.
fn channel_header(shell: &gpui::WeakEntity<Shell>, conv: &str, cx: &mut App) -> AnyElement {
    let Some(entity) = shell.upgrade() else { return div().into_any_element() };
    let s = entity.read(cx);
    let kind = s.data.as_ref().and_then(|d| d.sidebar.channel(conv)).map(|(_, c)| c.kind());
    let (files, info) = (s.channel_files.is_some(), s.info_panel.as_ref().is_some_and(|p| p.read(cx).is_about(conv)));
    let theme = cx.theme();
    let tab = |id: &'static str, label: &'static str, active: bool, files: bool| {
        let shell = shell.clone();
        div()
            .id(id)
            .h_full()
            .px(SPACE_2)
            .flex()
            .items_center()
            .text_sm()
            .cursor_pointer()
            .border_b_2()
            .border_color(if active { theme.primary } else { gpui::transparent_black() })
            .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
            .when(!active, |d| d.text_color(theme.muted_foreground).hover(|d| d.text_color(theme.foreground)))
            .child(label)
            .on_click(move |_, _, cx| {
                if let Some(s) = shell.upgrade() {
                    s.update(cx, |s, cx| s.show_channel_files(files, cx));
                }
            })
    };
    let info_button = {
        let shell = shell.clone();
        Button::new("channel-info").ghost().small().icon(IconName::Info).tooltip("Channel info").selected(info).on_click(move |_, _, cx| {
            if let Some(s) = shell.upgrade() {
                s.update(cx, |s, cx| s.toggle_channel_info(cx));
            }
        })
    };
    div()
        .flex_1()
        .h_full()
        .flex()
        .items_center()
        .gap(SPACE_1)
        .children(kind.and_then(crate::team_pages::kind_icon).map(|i| i.size_4().flex_none().text_color(theme.muted_foreground)))
        .child(div().w_2())
        .child(tab("channel-posts", "Posts", !files, false))
        .child(tab("channel-files", "Files", files, true))
        .child(div().flex_1())
        .child(info_button)
        .into_any_element()
}

fn chat_row(c: &Chat, data: &SidebarData, me: &str, favorite: bool) -> ChatRow {
    let name: SharedString = chat_name(c, data, me).into();
    ChatRow {
        id: c.id.clone(),
        title: name.clone(),
        name,
        preview: c
            .last_message
            .as_ref()
            .map(|m| {
                let m = Message { message_type: m.message_type.clone(), content: m.content.clone(), ..Default::default() };
                message_preview(&m, &|mri| data.names.get(mri).cloned())
            })
            .unwrap_or_default()
            .into(),
        time: chrono::DateTime::parse_from_rfc3339(last_activity(c))
            .map(|t| format_time(t.timestamp_millis()))
            .unwrap_or_default()
            .into(),
        unread: !c.is_read,
        muted: c.is_muted,
        hidden: c.hidden_by_me(),
        partner: one_on_one_partner(c, me).map(str::to_string),
        favorite,
        section: None,
        kind: if c.chat_type == "meeting" { RowKind::Meeting } else { RowKind::Chat },
        picture: if c.chat_type == "chat" && one_on_one_partner(c, me).is_none() {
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

/// Search text with the matched terms in bold (Substrate's hit ranges).
fn highlighted(text: &str, ranges: &[std::ops::Range<usize>]) -> gpui::StyledText {
    let style = gpui::HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() };
    let valid = ranges.iter().filter(|r| r.end <= text.len() && text.is_char_boundary(r.start) && text.is_char_boundary(r.end));
    gpui::StyledText::new(text.to_string()).with_highlights(valid.map(|r| (r.clone(), style)).collect::<Vec<_>>())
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

/// The avatar a chat list row (and the conversation header) shows.
fn picture_avatar(backend: Option<&Backend>, conv: &str, name: &str, partner: Option<&str>, picture: &RowPicture) -> Avatar {
    let Some(backend) = backend else { return Avatar::new().name(avatar_name(name)) };
    let image = match picture {
        _ if partner.is_some() => return crate::avatar::person(backend, partner, name),
        RowPicture::Group(members) => backend.group_avatar(conv, members.clone()),
        RowPicture::Team(group) => backend.team_avatar(group, name),
        RowPicture::Initials => None,
    };
    let avatar = Avatar::new().name(avatar_name(name));
    match image {
        Some(img) => avatar.src(gpui::ImageSource::Image(img)),
        None => avatar,
    }
}

/// Unread rows: an accent dot in the row's leading gutter (Mail).
fn unread_dot(theme: &gpui_component::Theme) -> Div {
    div().flex_none().size(SPACE_2).rounded_full().bg(theme.primary)
}

/// A list row's padding inside its pill: pill inset + this = the pane keyline.
const LIST_PAD: gpui::Rems = SPACE_4;

/// The leading gutter of a list row's pill, from its edge to the keyline; the unread dot sits in it.
fn dot_gutter(dot: Option<Div>) -> Div {
    div().w(LIST_PAD).flex_none().flex().items_center().justify_center().children(dot)
}

/// The filter chips' row: on the pane keyline, 12 pt under the toolbar's divider.
fn chip_row() -> Div {
    div().px(theme::PANE_KEYLINE).pt(SPACE_3).pb(SPACE_2).flex().flex_wrap().gap(SPACE_2)
}

/// A capsule filter toggle: the active one filled with the accent (white text, 5.4:1).
fn chip(label: &'static str, active: bool, selection: Hsla, on_selection: Hsla, theme: &gpui_component::Theme) -> gpui::Stateful<Div> {
    div()
        .id(label)
        .h(SPACE_6)
        .px(SPACE_2)
        .flex()
        .items_center()
        .rounded_full()
        .when(active, |d| d.bg(selection).text_color(on_selection))
        .when(!active, |d| d.bg(theme.secondary).hover(|d| d.bg(theme.secondary_hover)))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .child(label)
}

/// A full-window page's bare toolbar strip: the traffic lights' row, the title centred, draggable.
pub fn title_strip(title: SharedString, cx: &App) -> gpui::Stateful<Div> {
    drag_area()
        .h(px(crate::TOOLBAR_H))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(title)
}

/// Empty toolbar space that moves the window, and zooms it on a double click (the title bar's
/// job: the window's title bar is transparent, the app draws the toolbar row).
pub fn drag_area() -> gpui::Stateful<Div> {
    div().id("drag-area").on_mouse_down(gpui::MouseButton::Left, |ev, window, _| {
        if ev.click_count >= 2 {
            window.titlebar_double_click();
        } else {
            window.start_window_move();
        }
    })
}

/// The signature presence halo: a 1.5 px ring in the presence colour, 1.5 px off the avatar. Offline
/// (or unknown) draws no ring, so "reachable or not" reads by shape, the colour adds which state.
pub fn presence_halo(avatar: impl IntoElement, presence: Option<(Availability, &str)>) -> Div {
    let ring = presence.filter(|(a, _)| !matches!(a, Availability::Offline | Availability::PresenceUnknown)).map(|(a, act)| presence_color(a, act));
    div()
        .flex_none()
        .p(px(1.5))
        .rounded_full()
        .border(px(1.5))
        .border_color(ring.unwrap_or(gpui::transparent_black()))
        .child(avatar)
}

fn presence_dot(a: Availability, activity: &str) -> Div {
    div().size(rems(0.625)).rounded_full().border_1().border_color(gpui::white()).bg(presence_color(a, activity))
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

/// Wait before quiet sidebar retry `attempt` (from 0): 2, 5, 15, 30 s, then every minute.
fn sync_retry_delay(attempt: u32) -> Duration {
    Duration::from_secs([2, 5, 15, 30].get(attempt as usize).copied().unwrap_or(60))
}

/// "Chats" order: newest message first; a chat with no (or an unparsable) message time goes last.
fn sort_by_recency(chats: &mut [&Chat]) {
    let ms = |c: &Chat| chrono::DateTime::parse_from_rfc3339(last_activity(c)).map(|t| t.timestamp_millis()).unwrap_or(i64::MIN);
    chats.sort_by_key(|c| std::cmp::Reverse(ms(c)));
}

/// Members other than me, leaving out apps and bots (`28:`, e.g. Jira) unless only bots are left.
fn others<'a>(c: &'a Chat, me: &str) -> Vec<&'a str> {
    let others: Vec<&str> = c.members.iter().map(|m| m.mri.as_str()).filter(|m| !m.ends_with(me)).collect();
    let people: Vec<&str> = others.iter().copied().filter(|m| !m.starts_with("28:")).collect();
    if people.is_empty() { others } else { people }
}

/// The other person of a 1:1 chat; a chat with one other person plus apps counts as 1:1.
fn one_on_one_partner<'a>(c: &'a Chat, me: &str) -> Option<&'a str> {
    let others = others(c, me);
    let one_person = c.chat_type == "chat" && others.len() == 1 && c.members.iter().filter(|m| !m.mri.ends_with(me)).count() > 1;
    (c.is_one_on_one || one_person).then(|| others.first().copied()).flatten()
}

/// Title, or the other members' names for untitled chats (like Teams does).
fn chat_name(c: &Chat, data: &SidebarData, me: &str) -> String {
    if let Some(t) = c.title.as_deref().filter(|t| !t.is_empty()) {
        return t.to_string();
    }
    let names: Vec<&str> = others(c, me).into_iter().filter_map(|m| data.names.get(m).map(String::as_str)).collect();
    if names.is_empty() { "Unnamed chat".into() } else { names.join(", ") }
}

/// The chat list's one line for a message, as the conversation shows it: system events
/// and recordings as their notice text, cards (a body with no text of its own, such as a
/// Workflows post's empty `InputExtension` span) as their text: title, then summary.
pub(crate) fn message_preview(m: &Message, name: &dyn Fn(&str) -> Option<String>) -> String {
    match richtext::display(m, name) {
        Display::Html(html) => match preview(&html) {
            text if text.is_empty() => cards::cards(m).first().map(cards::plain_text).map(|t| preview(&t)).unwrap_or_default(),
            text => text,
        },
        Display::Notice(text) => text,
        Display::Deleted => "This message has been deleted.".into(),
    }
}

/// One-line plain-text preview of a message's HTML.
fn preview(html: &str) -> String {
    let mut out = String::with_capacity(html.len().min(200));
    let mut tag: Option<String> = None;
    for c in html.chars() {
        match (c, &mut tag) {
            ('<', _) => tag = Some(String::new()),
            ('>', Some(t)) => {
                // Block tags separate words; inline ones (a mention's link, bold) don't: "Hi Ann, …".
                let name: String = t.trim_start_matches('/').chars().take_while(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
                if !matches!(name.as_str(), "a" | "b" | "i" | "u" | "s" | "em" | "strong" | "span" | "code" | "strike" | "del" | "sub" | "sup") {
                    out.push(' ');
                }
                tag = None;
            }
            (_, Some(t)) => t.push(c),
            (_, None) => out.push(c),
        }
        if out.len() > 200 {
            break;
        }
    }
    let out = out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(self.state, State::Ready(_)) && !self.loaded {
            return render_splash(cx);
        }
        if std::mem::take(&mut self.debug_join) {
            self.open_join_page(window, cx);
        }
        let search = matches!(self.state, State::Ready(_)).then(|| self.ensure_search_input(window, cx));
        let top_search = matches!(self.state, State::Ready(_)).then(|| self.ensure_top_search(window, cx));
        let search_page = self.search.is_some();
        let saved_page = self.saved.clone().filter(|_| !search_page);
        let forward = self.forward_dialog(window, cx);
        let calendar = (self.tab == Tab::Calendar && matches!(self.state, State::Ready(_))).then(|| self.calendar_view(cx)).flatten();
        let calls = self.calls.clone().filter(|_| self.tab == Tab::Calls);
        let call_screen = self.call.clone().filter(|_| self.call_visible);
        // Teams' call window: the meeting's name in the title (the toolbar strip shows it too).
        // Linux: the window manager's title bar shows it, so it is never empty there.
        let none = if cfg!(target_os = "linux") { crate::APP_NAME } else { "" };
        let window_title = call_screen.as_ref().map(|c| c.read(cx).title()).unwrap_or_else(|| none.into());
        window.set_window_title(&window_title);
        let prejoin = self.prejoin.as_ref().map(|(p, _)| p.clone());
        let palette = theme::palette(cx);
        let popped_out = self.call_window.is_some();
        let call_bar = self.call.clone().filter(|_| !self.call_visible).map(|call| {
            let c = call.read(cx);
            // A call in its own window: Mute and Leave right here too.
            let actions = popped_out.then(|| {
                let action = |id: &'static str, label: &'static str| {
                    div().id(id).px(SPACE_2).rounded(px(4.)).font_weight(FontWeight::SEMIBOLD).cursor_pointer().hover(|d| d.bg(gpui::white().opacity(0.18))).child(label)
                };
                let mute = call.clone();
                let leave = call.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_1)
                    .child(action("call-bar-mute", if c.muted() { "Unmute" } else { "Mute" }).on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        mute.update(cx, |c, cx| c.toggle_mute(cx));
                    }))
                    .child(action("call-bar-leave", "Leave").bg(rgb(crate::call::LEAVE)).text_color(gpui::white()).on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        leave.update(cx, |c, cx| c.leave(cx));
                    }))
            });
            div()
                .id("call-return")
                .flex()
                .items_center()
                .justify_between()
                .px(SPACE_4)
                .py(SPACE_1)
                .bg(palette.selection)
                .text_color(palette.on_selection)
                .text_sm()
                .cursor_pointer()
                .child(format!("{} · {}", c.title(), c.timer()))
                .child(div().flex().items_center().gap(SPACE_3).child(div().font_weight(FontWeight::SEMIBOLD).child(if popped_out { "Show call" } else { "Return to call" })).children(actions))
                .on_click(cx.listener(|shell, _, _, cx| {
                    if !shell.show_call_window(cx) {
                        shell.call_visible = true;
                    }
                    cx.notify();
                }))
        });
        // Full-window pages (signed out, pre-join, the call) get a bare toolbar strip: the traffic
        // lights' row, the window's title centred, draggable.
        let strip = title_strip;
        let full_page = |title: SharedString, page: AnyElement, cx: &App| {
            div().size_full().flex().flex_col().bg(cx.theme().background).child(strip(title, cx)).child(div().flex_1().min_h_0().child(page)).into_any_element()
        };
        let list_visible = calendar.is_none() && calls.is_none();
        let main = match &self.state {
            State::SignedOut { busy, error } => {
                let page = self.render_signed_out(*busy, error.clone(), cx);
                full_page("".into(), page, cx)
            }
            // The call screen covers it all: drawing only it keeps video frames (up to 30 a
            // second per tile) from re-rendering the chat list and conversation under it.
            State::Ready(_) if call_screen.is_some() => {
                let page = div().size_full().children(call_screen.clone()).into_any_element();
                // The call's own dark stage: the strip is dark too.
                div().size_full().flex().flex_col().bg(gpui::rgb(0x1c1c1e)).text_color(gpui::white()).child(strip(window_title.clone(), cx).text_color(gpui::rgb(0xaeaeb2))).child(div().flex_1().min_h_0().child(page)).into_any_element()
            }
            State::Ready(_) if prejoin.is_some() => {
                let page = div().size_full().children(prejoin).into_any_element();
                full_page("".into(), page, cx)
            }
            State::Ready(_) => {
                let theme = cx.theme();
                let toolbar = div()
                    .h(px(crate::TOOLBAR_H))
                    .flex_none()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme::palette(cx).toolbar)
                    .child(self.list_toolbar(cx))
                    .child(drag_area().flex_1().h_full())
                    .children(top_search.map(|input| self.render_top_bar(input, cx).into_any_element()));
                let muted = cx.theme().muted_foreground;
                let content = div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(list_visible, |d| d.child(self.render_list_pane(search.clone(), cx)))
                    .when(search_page, |d| d.child(div().flex_1().min_w_0().h_full().child(self.render_search_page(cx))))
                    .when_some(saved_page.clone(), |d, v| d.child(div().flex_1().min_w_0().h_full().child(v)))
                    .when_some(calendar.clone().filter(|_| !search_page), |d, c| d.child(div().flex_1().min_w_0().h_full().child(c)))
                    .when_some(calls.clone().filter(|_| !search_page), |d, c| d.child(div().flex_1().min_w_0().h_full().child(c)))
                    .when(list_visible && !search_page && saved_page.is_none() && self.join_page.is_some(), |d| {
                        d.child(div().flex_1().min_w_0().h_full().children(self.join_page.clone()))
                    })
                    .when(list_visible && !search_page && saved_page.is_none() && self.join_page.is_none(), |d| {
                        d.child(div().flex_1().min_w_0().h_full().flex().child(div().flex_1().min_w_0().h_full().children(self.conversation.clone()).when(
                            self.conversation.is_none(),
                            // Inside the flex_1 child: as its sibling, the empty child took the width and pushed the text right.
                            |d| d.flex().items_center().justify_center().text_color(muted).child("Select a chat to start reading."),
                        )).children(self.info_panel.clone()))
                    });
                div()
                    .relative()
                    .flex()
                    .size_full()
                    .child(self.render_sidebar(window, cx))
                    .child(div().flex_1().min_w_0().h_full().flex().flex_col().bg(cx.theme().background).child(toolbar).children(call_bar).child(content))
                    .when(self.status_menu_open, |d| d.child(self.render_status_menu(cx)))
                    .children(forward)
                    .into_any_element()
            }
        };
        let status_el = self.render_status(cx);
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .size_full()
            .text_color(theme.foreground)
            .on_action(cx.listener(|shell, _: &crate::ShowActivity, _, cx| shell.show_tab(Tab::Activity, cx)))
            .on_action(cx.listener(|shell, _: &crate::ShowChat, _, cx| shell.show_tab(Tab::Chat, cx)))
            .on_action(cx.listener(|shell, _: &crate::ShowCalendar, _, cx| shell.show_tab(Tab::Calendar, cx)))
            .on_action(cx.listener(|shell, _: &crate::ShowCalls, _, cx| shell.show_tab(Tab::Calls, cx)))
            .on_action(cx.listener(|shell, _: &crate::NewSection, window, cx| {
                shell.show_tab(Tab::Chat, cx);
                shell.start_section_edit(None, "", window, cx);
            }))
            .on_action(cx.listener(|shell, _: &crate::FocusSearch, window, cx| {
                if let Some(i) = &shell.top_search {
                    i.update(cx, |i, cx| i.focus(window, cx));
                }
            }))
            .child(div().flex_1().min_h_0().child(main))
            // Status bar: shown for the resource monitor, or while there's a status message.
            .when(self.stats.is_some() || self.status.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .justify_between()
                        .px(SPACE_3)
                        .py(SPACE_1)
                        .border_t_1()
                        .border_color(theme.border)
                        .bg(theme.background)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(status_el)
                        .children(self.stats.clone()),
                )
            })
            .into_any_element()
    }
}

/// Moves `dragged` to where it was dropped: before `target` when moving up, after it when
/// moving down (so it can go down one place or become last), at the end when `None`.
fn reorder(order: &mut Vec<String>, dragged: &str, target: Option<&str>) {
    let Some(from) = order.iter().position(|c| c == dragged) else { return };
    let to = target.and_then(|t| order.iter().position(|c| c == t));
    let item = order.remove(from);
    let at = match to {
        Some(to) if to > from => to, // the target shifted up by one: this is just after it
        Some(to) => to,
        None => order.len(),
    };
    order.insert(at, item);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chat's last message can be a system event (seen live as raw "<eventtime> <mri>…").
    #[test]
    fn previews_match_the_conversation() {
        let m = |t: &str, content: &str| Message { message_type: t.into(), content: content.into(), ..Default::default() };
        let names = |mri: &str| (mri == "8:orgid:aaaa").then(|| "Ann Lee".to_string());
        let added = "<addmember><eventtime>1</eventtime><initiator>8:orgid:aaaa</initiator><target>8:orgid:bbbb</target></addmember>";
        assert_eq!(message_preview(&m("ThreadActivity/AddMember", added), &names), "Ann Lee added Someone to the chat.");
        assert_eq!(message_preview(&m("RichText/Media_CallRecording", "<URIObject>x</URIObject>"), &names), "Meeting recording available");
        assert_eq!(message_preview(&m("RichText/Html", "<p>hi&nbsp;<b>there</b></p>"), &names), "hi there");
        // A Workflows card in a chat (live shape, 2026-11-19): no text in the body, the card in `properties`.
        let mut card = m("RichText/Html", r#"<span itemid="0d99" itemscope="" itemtype="http://schema.skype.com/InputExtension"><span itemprop="cardId"></span></span>"#);
        let adaptive = r#"[{"contentType":"application/vnd.microsoft.card.adaptive","content":{"type":"AdaptiveCard","body":[{"type":"TextBlock","text":"Disk almost full"},{"type":"TextBlock","text":"worker-3 at 93 %"}]}}]"#;
        card.properties = serde_json::json!({ "cards": adaptive });
        assert_eq!(message_preview(&card, &names), "Disk almost full worker-3 at 93 %");
    }

    #[test]
    fn drag_can_move_down_one_and_to_the_end() {
        let run = |dragged: &str, target: Option<&str>| {
            let mut order: Vec<String> = ["A", "B", "C"].map(String::from).to_vec();
            reorder(&mut order, dragged, target);
            order.join("")
        };
        assert_eq!(run("A", Some("B")), "BAC", "down one");
        assert_eq!(run("A", Some("C")), "BCA", "to the end");
        assert_eq!(run("C", Some("A")), "CAB", "up");
        assert_eq!(run("B", Some("A")), "BAC", "up one");
        assert_eq!(run("A", None), "BCA", "dropped on the section header");
    }

    fn chat(one_on_one: bool, members: &[&str]) -> Chat {
        let members = members.iter().map(|m| teams_core::csa::Member { mri: m.to_string(), role: None }).collect();
        Chat { chat_type: "chat".into(), is_one_on_one: one_on_one, members, ..Default::default() }
    }

    /// An app installed into a chat (Jira) stays out of its name and doesn't make it a group.
    #[test]
    fn bots_stay_out_of_chat_names_and_one_on_one() {
        let names = [("8:orgid:me", "Me"), ("8:orgid:jan", "Jan Winter"), ("8:orgid:karim", "Karim Barth"), ("28:jira", "Jira")];
        let data = SidebarData { sidebar: Default::default(), names: names.map(|(m, n)| (m.to_string(), n.to_string())).into() };
        let me = "orgid:me";
        let with_jira = chat(true, &["28:jira", "8:orgid:jan", "8:orgid:me"]);
        assert_eq!(chat_name(&with_jira, &data, me), "Jan Winter");
        assert_eq!(one_on_one_partner(&with_jira, me), Some("8:orgid:jan"));
        let thread = chat(false, &["28:jira", "8:orgid:me", "8:orgid:karim"]);
        assert_eq!(chat_name(&thread, &data, me), "Karim Barth");
        assert_eq!(one_on_one_partner(&thread, me), Some("8:orgid:karim"), "one person plus an app is a 1:1");
        let group = chat(false, &["8:orgid:me", "8:orgid:jan", "8:orgid:karim", "28:jira"]);
        assert_eq!(chat_name(&group, &data, me), "Jan Winter, Karim Barth");
        assert_eq!(one_on_one_partner(&group, me), None);
        let bot_only = chat(true, &["8:orgid:me", "28:jira"]);
        assert_eq!(chat_name(&bot_only, &data, me), "Jira");
        assert_eq!(one_on_one_partner(&bot_only, me), Some("28:jira"));
        let alone = chat(false, &["8:orgid:me", "8:orgid:jan"]);
        assert_eq!(one_on_one_partner(&alone, me), None, "a group everyone else left stays a group");
    }

    /// A push-triggered resync started before a drag lands after it: its result is dropped.
    /// A chat without a message time (the dev meeting before its messages are cached) or with
    /// another time format must not jump to the top.
    #[test]
    fn chats_sort_by_last_message_time() {
        let at = |id: &str, time: Option<&str>| Chat {
            id: id.into(),
            last_message: time.map(|t| LastMessage { id: "1".into(), original_arrival_time: Some(t.into()), ..Default::default() }),
            ..Default::default()
        };
        let (none, old, new, odd) = (
            at("none", None),
            at("old", Some("2026-11-19T17:26:31.9030000Z")),
            at("new", Some("2026-11-23T15:01:00.123Z")),
            at("odd", Some("lastupdated")),
        );
        let mut list = vec![&none, &odd, &old, &new];
        sort_by_recency(&mut list);
        assert_eq!(list.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["new", "old", "none", "odd"]);
    }

    #[test]
    fn sync_retries_back_off() {
        let secs: Vec<u64> = (0..7).map(|a| sync_retry_delay(a).as_secs()).collect();
        assert_eq!(secs, [2, 5, 15, 30, 60, 60, 60]);
    }

    #[test]
    fn late_sidebar_results_are_dropped() {
        let mut latest = Latest::default();
        let resync = latest.issue();
        let drag = latest.issue();
        assert!(latest.accept(drag));
        assert!(!latest.accept(resync));
        let next = latest.issue();
        assert!(latest.accept(next));
    }
}
