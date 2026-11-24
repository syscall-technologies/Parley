//! The in-call screen (M11): Teams' dark meeting stage with the title and timer, a tile per
//! participant (ours rings while we talk, or shows our camera), the participants list, Mute,
//! Camera, Share (M12) and Leave. Video in (§16): cameras on their tiles and a share on the
//! main stage (`video_tile`).
//! Raise hand and reactions (`hands`), the meeting chat in the side panel (`chat`).
//! The call itself runs in `Backend::start_call`; this view only shows its updates.

mod bar;
mod chat;
mod hands;

pub use bar::CallSettings;

use crate::theme::{SPACE_HALF, SPACE_1, SPACE_2, SPACE_3, SPACE_4};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, Entity, EventEmitter, FontWeight, Hsla, SharedString, StyleRefinement, WeakEntity, Window, div, prelude::*, px, rgb};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use teams_core::calling::Participant;
use tokio::sync::mpsc;

use crate::backend::{Backend, CallHandle, CallUpdate};
use crate::prejoin::JoinOptions;
use crate::settings::Settings;
use crate::self_view::CameraState;
use crate::video_stage::VideoStage;
use crate::video_tile::Person;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use crate::platform::ShareOutline;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use crate::share_picker::{ShareCancelled, SharePicked, SharePicker};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use teams_media::screen::{self, Source};

/// The dev test meeting (the only one joined while testing, Boss's rule):
/// `calling::dev_meeting_file()` (`PARLEY_DEV_MEETING`, else the shared file written by
/// `probe call dev-meeting-restore`).
pub fn dev_meeting(backend: &Backend) -> Option<teams_core::calling::MeetingRef> {
    let path = teams_core::calling::dev_meeting_file();
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let field = |k: &str| v.get(k).and_then(|v| v.as_str()).map(str::to_string);
    Some(teams_core::calling::MeetingRef {
        thread_id: field("threadId")?,
        tenant_id: backend.tenant.clone(),
        organizer_id: backend.me.clone(),
        meeting_code: field("meetingCode"),
        passcode: field("passcode"),
    })
}

/// The dev meeting chat's topic (the dev meeting file has no title).
pub const DEV_MEETING_TITLE: &str = "msteams-rework dev meeting";

/// What a meeting's Join button does.
#[derive(Clone, Debug, PartialEq)]
pub enum MeetingJoin {
    /// Join in the app (pre-join screen first); the join link, if any, for "Join in browser".
    InApp(teams_core::calling::MeetingRef, Option<String>),
    /// No meeting we can build from the join link: open it in the browser.
    Browser(String),
}

/// Join for a conversation: only meeting chats (`19:meeting_…`) have one. The dev meeting and
/// every meeting whose join link gives a `MeetingRef` join in the app; any other join link opens
/// the browser. `tenant`: ours, for a link without one.
pub fn meeting_join(conv: &str, join_url: Option<&str>, dev: Option<teams_core::calling::MeetingRef>, tenant: &str) -> Option<MeetingJoin> {
    if !conv.starts_with("19:meeting_") {
        return None;
    }
    let url = join_url.filter(|u| teams_core::richtext::is_safe_link(u)).map(str::to_string);
    if let Some(m) = dev.filter(|m| m.thread_id == conv) {
        return Some(MeetingJoin::InApp(m, url));
    }
    let url = url?;
    Some(match teams_core::calling::meeting_from_join_url(&url, tenant) {
        Some(m) => MeetingJoin::InApp(m, Some(url)),
        None => MeetingJoin::Browser(url),
    })
}

/// How a Join button was pressed, for the join log; `None` for a press we don't take: a mouse
/// click without the pointer over the button. An accessibility press is delivered by gpui as a
/// synthetic mouse click at the button's centre with no pointer move, so it is refused too.
pub fn join_activation(event: &gpui::ClickEvent, pointer_over: bool) -> Option<&'static str> {
    match event {
        gpui::ClickEvent::Mouse(_) if pointer_over => Some("mouse click"),
        gpui::ClickEvent::Keyboard(_) => Some("keyboard (Enter/Space on the focused button)"),
        _ => None,
    }
}

// The meeting stage is dark in both themes (FaceTime, Teams).
pub const STAGE: u32 = 0x1c1c1e;
const TILE: u32 = 0x292929;
const TEXT: u32 = 0xffffff;
const MUTED_TEXT: u32 = 0xadadad;
const TALKING: u32 = 0x7f85f5;
pub const LEAVE: u32 = 0xc4314b;
const ERROR_STRIP: u32 = 0x3d1f24;
/// The Chat and People panels' width.
const PANEL_W: f32 = 380.;
#[cfg(any(target_os = "macos", target_os = "linux"))]
const SCREEN_RECORDING_SETTINGS: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

/// The call is over and its screen should go away.
pub struct CallClosed;

/// Back to the rest of the app while the call goes on.
pub struct CallMinimized;

/// The side panel: one at a time, as in Teams.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    None,
    People,
    Chat,
}

enum Phase {
    Connecting,
    InCall(Instant),
    Leaving,
    Ended(Option<String>),
}

pub struct CallView {
    backend: Arc<Backend>,
    pub handle: CallHandle,
    title: SharedString,
    me: String,
    phase: Phase,
    roster: Vec<Participant>,
    muted: bool,
    speaking: bool,
    /// We got connected (the join chime played): leaving then ends with the leave chime.
    joined: bool,
    audio_error: Option<String>,
    share_error: Option<String>,
    camera: CameraState,
    camera_error: Option<String>,
    /// The pre-join screen's camera choice: turned on once connected.
    camera_at_join: bool,
    /// Screen Recording is not granted: the status strip explains and links to Settings.
    share_permission_needed: bool,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    picker: Option<Entity<SharePicker>>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    sharing: Option<(Source, Option<ShareOutline>)>,
    /// Which receive line shows which source, and the audio sources talking now.
    pub lines: HashMap<u32, String>,
    talking: Vec<u32>,
    /// We wait in the meeting's lobby until someone lets us in (§20).
    in_lobby: bool,
    /// Organiser: how many waited in the lobby at the last roster (the sound plays when it
    /// grows) and when View was pressed (the banner comes back when it grows past that).
    lobby_count: usize,
    lobby_viewed: usize,
    admit_error: Option<String>,
    /// The tiles, redrawn on their own for each frame; the top bar and the participants list,
    /// cached between frames.
    stage: Entity<VideoStage>,
    top: Entity<Part>,
    panel: Entity<Part>,
    /// The Mic button's icon, filling with our voice (redrawn on its own).
    mic_level: Entity<bar::MicLevel>,
    side: Side,
    hands: hands::State,
    chat: chat::MeetingChat,
    /// The saved devices and audio processing, for the Mic and Camera menus (the shell keeps
    /// them in step: `CallSettings` both ways).
    pub settings: Settings,
    menus: bar::Menus,
    /// The meeting organiser's MRI ("Organizer" in People).
    pub organizer: Option<String>,
    /// People's "Type a name" filter, and "In this meeting" folded.
    people_filter: Option<Entity<InputState>>,
    in_meeting_folded: bool,
}

/// A piece of the call screen that `CallView` draws, as a view of its own so it can be cached:
/// it redraws when the call view changes, not for each video frame.
struct Part {
    call: WeakEntity<CallView>,
    render: fn(&mut CallView, &mut Window, &mut Context<CallView>) -> AnyElement,
}

impl Part {
    fn new(call: WeakEntity<CallView>, render: fn(&mut CallView, &mut Window, &mut Context<CallView>) -> AnyElement, cx: &mut Context<Self>) -> Self {
        if let Some(c) = call.upgrade() {
            cx.observe(&c, |_, _, cx| cx.notify()).detach();
        }
        Self { call, render }
    }
}

impl Render for Part {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let render = self.render;
        self.call.update(cx, |view, cx| render(view, window, cx)).unwrap_or_else(|_| div().into_any_element())
    }
}

impl EventEmitter<CallClosed> for CallView {}
impl EventEmitter<CallMinimized> for CallView {}
impl EventEmitter<CallSettings> for CallView {}

impl CallView {
    pub fn new(backend: Arc<Backend>, handle: CallHandle, mut updates: mpsc::UnboundedReceiver<CallUpdate>, title: SharedString, join: JoinOptions, settings: Settings, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            while let Some(u) = updates.recv().await {
                if this.update(cx, |view, cx| view.apply(u, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        // The timer.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        // The outline follows a shared window.
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let follow = |view: &mut Self, _: &mut Context<Self>| {
                    if let Some((_, Some(outline))) = &view.sharing {
                        outline.follow();
                    }
                };
                if this.update(cx, follow).is_err() {
                    break;
                }
            }
        })
        .detach();
        let this = cx.weak_entity();
        let stage = cx.new(|cx| VideoStage::new(this.clone(), backend.clone(), handle.video.clone(), handle.preview().clone(), cx));
        let top = cx.new(|cx| Part::new(this.clone(), Self::render_top, cx));
        let panel = cx.new(|cx| Part::new(this, Self::render_panel, cx));
        let mic_level = cx.new(|cx| bar::MicLevel::new(handle.audio.clone(), cx));
        Self {
            mic_level,
            me: format!("8:orgid:{}", backend.me),
            backend,
            handle,
            title,
            phase: Phase::Connecting,
            roster: Vec::new(),
            muted: join.muted,
            speaking: false,
            joined: false,
            audio_error: None,
            share_error: None,
            camera: CameraState::Off,
            camera_error: None,
            camera_at_join: join.camera,
            share_permission_needed: false,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            picker: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            sharing: None,
            lines: HashMap::new(),
            talking: Vec::new(),
            in_lobby: false,
            lobby_count: 0,
            lobby_viewed: 0,
            admit_error: None,
            stage,
            top,
            panel,
            side: Side::People,
            hands: Default::default(),
            chat: Default::default(),
            settings,
            menus: Default::default(),
            organizer: None,
            people_filter: None,
            in_meeting_folded: false,
        }
    }

    pub fn ended(&self) -> bool {
        matches!(self.phase, Phase::Ended(_))
    }

    /// "12:34" since we connected, for the call bar outside this screen too.
    pub fn timer(&self) -> SharedString {
        if self.in_lobby && !self.ended() {
            return "Waiting in the lobby".into();
        }
        match self.phase {
            Phase::InCall(at) => {
                let s = at.elapsed().as_secs();
                if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }.into()
            }
            Phase::Connecting => "Connecting…".into(),
            Phase::Leaving => "Leaving…".into(),
            Phase::Ended(_) => "Call ended".into(),
        }
    }

    pub fn title(&self) -> SharedString {
        self.title.clone()
    }

    /// Window close and quit: leave before the process can end.
    pub fn leave_blocking(&self) {
        if !self.ended() {
            self.handle.leave_blocking();
        }
    }

    fn apply(&mut self, u: CallUpdate, cx: &mut Context<Self>) {
        match u {
            CallUpdate::Connected => {
                if matches!(self.phase, Phase::Connecting) {
                    self.phase = Phase::InCall(Instant::now());
                    self.chime(true);
                    // The pre-join choice, or the dev aid for automated runs (CPU measurements).
                    if self.camera_at_join || std::env::var_os("PARLEY_DEBUG_CAMERA_ON").is_some() {
                        self.toggle_camera(cx);
                    }
                }
            }
            CallUpdate::Roster(r) => {
                self.roster = r;
                self.on_roster_hands();
                let waiting = self.waiting().len();
                if waiting > self.lobby_count {
                    crate::platform::alert_sound();
                }
                self.lobby_count = waiting;
                self.lobby_viewed = self.lobby_viewed.min(waiting);
            }
            CallUpdate::Lobby(waiting) => {
                // Teams' timer starts when we are let in.
                if self.in_lobby && !waiting && matches!(self.phase, Phase::InCall(_)) {
                    self.phase = Phase::InCall(Instant::now());
                }
                self.in_lobby = waiting;
            }
            CallUpdate::AdmitError(e) => self.admit_error = Some(e),
            CallUpdate::HandFailed => self.hands.mine.failed(),
            CallUpdate::Reaction(r) => return self.show_reaction(Some(r.mri), &r.name, cx),
            CallUpdate::Speaking(on) => self.speaking = on,
            CallUpdate::AudioError(e) => self.audio_error = Some(e),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            CallUpdate::Sharing(source) => {
                self.sharing = source.map(|s| {
                    let outline = ShareOutline::new(&s);
                    (s, outline)
                });
                if self.sharing.is_some() {
                    self.share_error = None;
                }
            }
            CallUpdate::ShareError(e) => self.share_error = Some(e),
            CallUpdate::Camera(on) => {
                self.camera = self.camera.confirmed(on);
                if on {
                    self.camera_error = None;
                } else {
                    self.clear_self_view(cx);
                }
            }
            CallUpdate::CameraError(e) => {
                self.camera = self.camera.confirmed(false);
                self.clear_self_view(cx);
                self.camera_error = Some(e);
            }
            // Only the stage redraws for a frame.
            CallUpdate::Frames => return self.stage.update(cx, |stage, cx| stage.frames(cx)),
            CallUpdate::VideoLines(lines) => self.lines = lines,
            CallUpdate::Talking(t) => self.talking = t,
            CallUpdate::Ended(reason) => {
                self.camera = CameraState::Off;
                self.clear_self_view(cx);
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                {
                    self.sharing = None;
                    self.picker = None;
                }
                let left = matches!(self.phase, Phase::Leaving);
                // Only a call we were in ends with a chime (not a failed join).
                if self.joined {
                    self.chime(false);
                }
                self.phase = Phase::Ended(reason.clone());
                self.speaking = false;
                // Our own leave closes at once; an error stays readable for a moment.
                let wait = if left && reason.is_none() { 0 } else { 4 };
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(wait)).await;
                    let _ = this.update(cx, |_, cx| cx.emit(CallClosed));
                })
                .detach();
            }
        }
        cx.notify();
    }

    /// The join or leave chime on our speaker, at its volume (Settings › Call sounds). The
    /// automated runs' tone or silence plays nothing.
    fn chime(&mut self, joined: bool) {
        self.joined = joined;
        if self.settings.mute_sound && std::env::var_os("PARLEY_DEBUG_CALL_AUDIO").is_none() {
            teams_media::audio::play_cue(teams_media::audio::call_chime(joined), self.settings.speaker_device.clone(), self.settings.speaker_volume);
        }
    }

    pub fn camera_on(&self) -> bool {
        self.camera.is_on()
    }

    fn clear_self_view(&mut self, cx: &mut Context<Self>) {
        self.stage.update(cx, |stage, cx| stage.self_view.clear(cx));
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        self.handle.set_muted(self.muted);
        cx.notify();
    }

    fn toggle_camera(&mut self, cx: &mut Context<Self>) {
        let (state, ask) = self.camera.press();
        self.camera = state;
        if let Some(on) = ask {
            if !on {
                self.clear_self_view(cx);
            }
            self.handle.set_camera(on);
        }
        cx.notify();
    }

    /// Camera, or Turn off in its on state (Teams' wording is "Camera" either way).
    fn camera_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let connected = matches!(self.phase, Phase::InCall(_));
        let icon = if self.camera == CameraState::Off { "icons/video-off.svg" } else { "icons/video.svg" };
        Self::bar_button("call-camera", icon, "Camera", connected)
            .when(connected, |d| d.on_click(cx.listener(|view, _, _, cx| view.toggle_camera(cx))))
            .when(!connected, |d| d.cursor_default())
            .into_any_element()
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if !self.ended() {
            self.phase = Phase::Leaving;
            self.camera = CameraState::Off;
            self.clear_self_view(cx);
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            {
                self.sharing = None;
                self.picker = None;
            }
            self.handle.leave();
            cx.notify();
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn open_share_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.share_permission_needed = !screen::has_permission() && !screen::request_permission();
        if !self.share_permission_needed {
            let picker = cx.new(|cx| SharePicker::new(window, cx));
            cx.subscribe(&picker, |view, _, e: &SharePicked, cx| {
                view.picker = None;
                view.handle.share(Some(e.0.clone()));
                cx.notify();
            })
            .detach();
            cx.subscribe(&picker, |view, _, _: &ShareCancelled, cx| {
                view.picker = None;
                cx.notify();
            })
            .detach();
            self.picker = Some(picker);
        }
        cx.notify();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn stop_sharing(&mut self, cx: &mut Context<Self>) {
        self.handle.share(None);
        cx.notify();
    }

    /// Share, or Stop sharing in red while we share.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn share_button(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.sharing.is_some() {
            // As tall as its neighbours, as wide as its label on one line.
            return Self::bar_button_unhovered("call-share", "icons/screen-share-off.svg", "Stop sharing", true)
                .w_auto()
                .px(SPACE_2)
                .whitespace_nowrap()
                .bg(rgb(LEAVE))
                .hover(|d| d.bg(rgb(LEAVE)).opacity(0.9))
                .on_click(cx.listener(|view, _, _, cx| view.stop_sharing(cx)))
                .into_any_element();
        }
        let connected = matches!(self.phase, Phase::InCall(_));
        Self::bar_button("call-share", "icons/screen-share.svg", "Share", connected)
            .when(connected, |d| d.on_click(cx.listener(|view, _, window, cx| view.open_share_picker(window, cx))))
            .when(!connected, |d| d.cursor_default())
            .into_any_element()
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn share_button(&self, _: &mut Context<Self>) -> AnyElement {
        div().into_any_element()
    }

    /// Teams' red bar over the stage while we share.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn sharing_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (source, _) = self.sharing.as_ref()?;
        Some(
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(SPACE_3)
                .px(SPACE_4)
                .py(SPACE_2)
                .bg(rgb(LEAVE))
                .text_sm()
                .child(Icon::empty().path("icons/screen-share.svg").small())
                .child(format!("You're sharing {}", source.title))
                .child(
                    div()
                        .id("share-banner-stop")
                        .px(SPACE_3)
                        .py(SPACE_HALF)
                        .rounded(px(4.))
                        .bg(rgb(TEXT))
                        .text_color(rgb(LEAVE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(|d| d.opacity(0.9))
                        .child("Stop sharing")
                        .on_click(cx.listener(|view, _, _, cx| view.stop_sharing(cx))),
                )
                .into_any_element(),
        )
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn sharing_banner(&self, _: &mut Context<Self>) -> Option<AnyElement> {
        None
    }

    /// Screen Recording is missing, or sharing failed.
    fn share_status(&self) -> Option<AnyElement> {
        let strip = || div().flex().items_center().gap(SPACE_3).px(SPACE_4).py(SPACE_1).bg(rgb(ERROR_STRIP)).text_sm();
        if self.share_permission_needed {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            return Some(
                strip()
                    .child(div().flex_1().child(
                        "Screen Recording permission is needed to share. Allow Parley in System Settings → Privacy & Security → Screen & System Audio Recording, then restart the app.",
                    ))
                    .child(
                        div()
                            .id("share-open-settings")
                            .flex_none()
                            .underline()
                            .cursor_pointer()
                            .child("Open System Settings")
                            .on_click(|_, _, cx| cx.open_url(SCREEN_RECORDING_SETTINGS)),
                    )
                    .into_any_element(),
            );
        }
        let error = self.share_error.as_ref().map(|e| format!("Sharing: {e}")).or_else(|| self.camera_error.as_ref().map(|e| format!("Camera: {e}")));
        error.map(|e| strip().child(e).into_any_element())
    }

    /// Others waiting in the lobby (our own devices wait as us).
    fn waiting(&self) -> Vec<&Participant> {
        teams_core::calling::lobby(&self.roster).into_iter().filter(|p| p.mri != self.me).collect()
    }

    fn admit(&mut self, who: Option<Vec<(String, String)>>, cx: &mut Context<Self>) {
        self.admit_error = None;
        self.handle.admit(who);
        cx.notify();
    }

    /// Organiser: "N people waiting in the lobby" with View, until View is pressed (it comes
    /// back when someone else arrives). An admit failure shows here too.
    fn lobby_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(e) = &self.admit_error {
            return Some(div().px(SPACE_4).py(SPACE_1).bg(rgb(ERROR_STRIP)).text_sm().child(format!("Couldn't admit: {e}")).into_any_element());
        }
        let waiting = self.waiting();
        if self.in_lobby || waiting.is_empty() || waiting.len() <= self.lobby_viewed {
            return None;
        }
        let text = match waiting.as_slice() {
            [one] => format!("{} is waiting in the lobby", one.name),
            many => format!("{} people waiting in the lobby", many.len()),
        };
        Some(
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(SPACE_3)
                .px(SPACE_4)
                .py(SPACE_2)
                .bg(rgb(TILE))
                .text_sm()
                .child(Icon::empty().path("icons/users.svg").small())
                .child(text)
                .child(
                    div()
                        .id("lobby-banner-view")
                        .px(SPACE_3)
                        .py(SPACE_HALF)
                        .rounded(px(4.))
                        .bg(rgb(TALKING))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(|d| d.opacity(0.9))
                        .child("View")
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.lobby_viewed = view.lobby_count;
                            if view.side != Side::People {
                                view.show_side(Side::People, cx);
                            }
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    /// Attendee: the stage while we wait in the lobby.
    fn lobby_wait(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(SPACE_3)
            .child(crate::avatar::person(&self.backend, Some(&self.me), &self.backend.my_name))
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Waiting for someone to let you in"))
            .child(div().text_sm().text_color(rgb(MUTED_TEXT)).child(format!("Hi, {}. Someone will let you in shortly.", self.backend.my_name)))
            .child(
                div()
                    .id("lobby-leave")
                    .mt(SPACE_2)
                    .px(SPACE_4)
                    .py(SPACE_2)
                    .rounded(px(4.))
                    .bg(rgb(LEAVE))
                    .hover(|d| d.opacity(0.9))
                    .cursor_pointer()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Leave")
                    .on_click(cx.listener(|view, _, _, cx| view.leave(cx))),
            )
            .into_any_element()
    }

    /// The People panel's lobby section: who waits, Admit each, Admit all.
    fn lobby_section(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let waiting: Vec<(String, String)> = self.waiting().iter().map(|p| (p.mri.clone(), p.name.clone())).collect();
        if waiting.is_empty() {
            return None;
        }
        let link = |id: SharedString| div().id(id).px(SPACE_2).py(SPACE_HALF).rounded(px(4.)).text_xs().font_weight(FontWeight::SEMIBOLD).cursor_pointer().hover(|d| d.bg(rgb(TILE)));
        let all = waiting.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_1)
                .pb(SPACE_2)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_xs().text_color(rgb(MUTED_TEXT)).child(format!("Waiting in lobby ({})", waiting.len())))
                        .child(link("lobby-admit-all".into()).child("Admit all").on_click(cx.listener(move |view, _, _, cx| {
                            // One person: the plain admit, as the web client does from its list.
                            let who = (all.len() == 1).then(|| all.clone());
                            view.admit(who, cx)
                        }))),
                )
                .children(waiting.into_iter().map(|(mri, name)| {
                    let who = vec![(mri.clone(), name.clone())];
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_2)
                        .py(SPACE_1)
                        .child(crate::avatar::person(&self.backend, Some(&mri), &name).small())
                        .child(div().flex_1().min_w_0().text_sm().truncate().child(name))
                        .child(link(format!("lobby-admit-{mri}").into()).bg(rgb(TALKING)).child("Admit").on_click(cx.listener(move |view, _, _, cx| view.admit(Some(who.clone()), cx))))
                }))
                .into_any_element(),
        )
    }

    /// Everyone in the call; ourselves first (we are listed before the roster has us). Our
    /// other devices in the call (other endpoints of our MRI) get their own tile.
    pub fn people(&self) -> Vec<Person> {
        let mut people = vec![Person { mri: self.me.clone(), name: self.backend.my_name.clone(), muted: self.muted, talking: self.speaking && !self.muted, camera: None, me: true }];
        let talking = |e: &teams_core::calling::Endpoint| e.audio.is_some_and(|a| self.talking.contains(&a));
        for p in self.roster.iter().filter(|p| p.endpoints.iter().any(|e| e.in_call)) {
            let name = if p.name.is_empty() && p.mri.starts_with("28:") { "Test call bot".to_string() } else { p.name.clone() };
            if p.mri == self.me {
                for e in p.endpoints.iter().filter(|e| e.in_call && e.id != self.handle.endpoint_id) {
                    let talking = talking(e);
                    people.push(Person { mri: p.mri.clone(), name: format!("{name} (other device)"), muted: e.muted == Some(true), talking, camera: e.video, me: false });
                }
                continue;
            }
            let muted = p.endpoints.iter().any(|e| e.muted == Some(true));
            let talking = p.endpoints.iter().any(talking);
            let camera = p.endpoints.iter().find_map(|e| e.video);
            people.push(Person { mri: p.mri.clone(), name, muted, talking, camera, me: false });
        }
        people
    }

    /// Someone else's share: who, and its `sourceId`.
    pub fn remote_share(&self, people: &[Person]) -> Option<(String, u32)> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let we_share = self.sharing.is_some();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let we_share = false;
        let (p, share) = teams_core::calling::presenter(&self.roster, &self.handle.endpoint_id, we_share)?;
        let name = if p.mri == self.me { people.iter().find(|q| q.mri == p.mri && !q.me).map_or(p.name.clone(), |q| q.name.clone()) } else { p.name.clone() };
        Some((name, share))
    }
}

impl CallView {
    /// The participants list (a cached `Part`): "Type a name", raised hands, the lobby and
    /// "In this meeting (N)", folding.
    fn render_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let filter = match &self.people_filter {
            Some(f) => f.clone(),
            None => {
                let f = cx.new(|cx| InputState::new(window, cx).placeholder("Type a name"));
                cx.subscribe(&f, |_, _, e: &InputEvent, cx| {
                    if let InputEvent::Change = e {
                        cx.notify();
                    }
                })
                .detach();
                self.people_filter = Some(f.clone());
                f
            }
        };
        let query = filter.read(cx).value().trim().to_lowercase();
        let people = self.people();
        let shown: Vec<&Person> = people.iter().filter(|p| query.is_empty() || p.name.to_lowercase().contains(&query)).collect();
        let raised = self.raised_names();
        let lobby = self.lobby_section(cx);
        let folded = self.in_meeting_folded;
        let theme = cx.theme();
        let (muted_fg, hover) = (theme.muted_foreground, theme.list_hover);
        let rows = shown.into_iter().map(|person| {
            let Person { mri, name, muted, talking, .. } = person;
            let organizer = self.organizer.as_deref() == Some(mri.as_str()) && !name.ends_with("(other device)");
            div()
                .flex()
                .items_center()
                .gap(SPACE_3)
                .h(px(48.))
                .child(
                    div()
                        .flex_none()
                        .rounded_full()
                        .border_2()
                        .border_color(if *talking { Hsla::from(rgb(TALKING)) } else { gpui::transparent_black() })
                        .child(crate::avatar::person(&self.backend, Some(mri), name).with_size(gpui_component::Size::Size(px(32.)))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(14.)).truncate().child(name.clone()))
                        .when(organizer, |d| d.child(div().text_size(px(12.)).text_color(muted_fg).child("Organizer"))),
                )
                .when(self.person_hand(person), |d| d.child("✋"))
                .child(Icon::empty().path(if *muted { "icons/mic-off.svg" } else { "icons/mic.svg" }).size(px(18.)).text_color(muted_fg))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .border_l_1()
            .border_color(theme.border)
            .child(self.panel_header("Participants", Side::People, cx))
            .child(
                div()
                    .id("call-people-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(SPACE_4)
                    .pb(SPACE_4)
                    .flex()
                    .flex_col()
                    .gap(SPACE_2)
                    .child(Input::new(&filter).suffix(Icon::empty().path("icons/search.svg").size(px(16.)).text_color(muted_fg)))
                    .when(!raised.is_empty(), |d| {
                        d.child(div().pt(SPACE_2).text_size(px(13.)).text_color(muted_fg).child(format!("Raised hands ({})", raised.len())))
                            .children(raised.iter().enumerate().map(|(i, name)| div().text_size(px(14.)).truncate().child(format!("{}. ✋ {name}", i + 1))))
                    })
                    .children(lobby)
                    .child(
                        div()
                            .id("call-in-meeting")
                            .flex()
                            .items_center()
                            .gap(SPACE_1)
                            .py(SPACE_1)
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(move |d| d.bg(hover))
                            .text_size(px(14.))
                            .child(Icon::empty().path(if folded { "icons/chevron-right.svg" } else { "icons/chevron-down.svg" }).size(px(16.)))
                            .child(format!("In this meeting ({})", people.len()))
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.in_meeting_folded = !view.in_meeting_folded;
                                cx.notify();
                            })),
                    )
                    .when(!folded, |d| d.children(rows)),
            )
            .into_any_element()
    }
}

impl Render for CallView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = match &self.phase {
            Phase::Ended(Some(reason)) => Some(format!("Call ended: {reason}")),
            _ => self.audio_error.as_ref().map(|e| format!("Audio: {e}")),
        };
        let root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(STAGE))
            .text_color(rgb(TEXT))
            .children(status.map(|s| div().px(SPACE_4).py(SPACE_1).bg(rgb(ERROR_STRIP)).text_sm().child(s)))
            .children(self.share_status())
            .children(self.sharing_banner(cx))
            .children(self.lobby_banner(cx));
        // The capsule floats over the stage's bottom edge, centred on it; the stage keeps clear of it.
        let capsule = div().absolute().left_0().right_0().bottom(px(bar::BAR_GAP)).child(self.top.clone().cached(StyleRefinement::default().w_full().h(px(bar::BAR_H))));
        let clearance = px(bar::BAR_H + 2. * bar::BAR_GAP);
        let root = if self.in_lobby && !self.ended() {
            root.child(div().relative().flex_1().min_h_0().flex().flex_col().pb(clearance).child(self.lobby_wait(cx)).child(capsule))
        } else {
            root.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(div().relative().flex_1().min_w_0().h_full().flex().pb(clearance).child(self.stage.clone()).child(capsule))
                    .when(self.side == Side::People, |d| d.child(self.panel.clone().cached(StyleRefinement::default().w(px(PANEL_W)).h_full().flex_none())))
                    .children(self.chat_panel(cx)),
            )
        };
        let root = root.children(self.hands_banner(cx));
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let root = root.children(self.picker.clone());
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meeting_join_routes() {
        use teams_core::calling::MeetingRef;
        let r = |thread: &str, tenant: &str, organizer: &str| MeetingRef {
            thread_id: thread.into(),
            tenant_id: tenant.into(),
            organizer_id: organizer.into(),
            meeting_code: None,
            passcode: None,
        };
        let dev = || Some(r("19:meeting_dev@thread.v2", "me-t", "me"));
        assert_eq!(meeting_join("19:meeting_dev@thread.v2", None, dev(), "me-t"), Some(MeetingJoin::InApp(dev().unwrap(), None)));
        let link = "https://teams.microsoft.com/l/meetup-join/19%3ameeting_other%40thread.v2/0?context=%7b%22Tid%22%3a%22t%22%2c%22Oid%22%3a%22o%22%7d";
        assert_eq!(
            meeting_join("19:meeting_other@thread.v2", Some(link), dev(), "me-t"),
            Some(MeetingJoin::InApp(r("19:meeting_other@thread.v2", "t", "o"), Some(link.into())))
        );
        assert_eq!(
            meeting_join("19:meeting_other@thread.v2", Some("https://teams.microsoft.com/l/meetup-join/x"), dev(), "me-t"),
            Some(MeetingJoin::Browser("https://teams.microsoft.com/l/meetup-join/x".into())),
            "no MeetingRef: browser"
        );
        assert_eq!(meeting_join("19:meeting_other@thread.v2", Some(""), dev(), "me-t"), None, "no join link");
        assert_eq!(meeting_join("19:meeting_other@thread.v2", Some("file:///System/Applications/Calculator.app"), dev(), "me-t"), None, "unsafe scheme");
        assert_eq!(meeting_join("19:meeting_other@thread.v2", None, None, "me-t"), None);
        assert_eq!(meeting_join("19:abc@thread.v2", Some(link), dev(), "me-t"), None, "group chat");
    }

    #[test]
    fn join_needs_a_real_press() {
        let mouse = gpui::ClickEvent::Mouse(Default::default());
        assert_eq!(join_activation(&mouse, true), Some("mouse click"));
        assert_eq!(join_activation(&mouse, false), None, "no pointer over the button: accessibility press");
        assert!(join_activation(&gpui::ClickEvent::Keyboard(Default::default()), false).is_some());
        assert_eq!(join_activation(&gpui::ClickEvent::Touch(Default::default()), true), None);
    }

    /// A Join with the views' pattern: hover state kept in the view, read by the click.
    struct JoinProbe {
        hovered: bool,
        armed: bool,
        /// The old pattern (a `Cell` made in `render`), which the next frame resets.
        per_render: bool,
        pressed: Vec<Option<&'static str>>,
    }

    impl gpui::Render for JoinProbe {
        fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            use gpui::{InteractiveElement, ParentElement, StatefulInteractiveElement, Styled};
            let join = gpui::div().id("join").mt(gpui::px(200.)).ml(gpui::px(200.)).size(gpui::px(100.));
            let join = if self.per_render {
                let hovered = std::rc::Rc::new(std::cell::Cell::new(false));
                let over = hovered.clone();
                join.on_hover(move |h, _, _| over.set(*h))
                    .on_click(cx.listener(move |view, event, _, _| view.pressed.push(join_activation(event, hovered.get()))))
            } else {
                join.on_hover(cx.listener(|view, h: &bool, _, _| view.hovered = *h))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|view, _, _, _| view.armed = view.hovered))
                    .on_click(cx.listener(|view, event, _, _| view.pressed.push(join_activation(event, view.armed))))
            };
            gpui::div().size_full().child(join)
        }
    }

    /// Boss's "Join does nothing": a frame between the pointer arriving and the click (a timer,
    /// presence, typing) must not lose the hover, since gpui reports hover changes only.
    #[test]
    fn join_click_survives_a_rerender() {
        let mut app = gpui::TestAppContext::single();
        for per_render in [false, true] {
            let (view, cx) = app.add_window_view(|_, _| JoinProbe { hovered: false, armed: false, per_render, pressed: Vec::new() });
            let at = gpui::point(gpui::px(250.), gpui::px(250.));
            let none = gpui::Modifiers::default();
            // gpui's accessibility press: down and up at the centre in one go, no pointer move.
            cx.update(|window, cx| {
                let (button, position, click_count) = (gpui::MouseButton::Left, at, 1);
                window.dispatch_event(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position, click_count, ..Default::default() }), cx);
                window.dispatch_event(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position, click_count, ..Default::default() }), cx);
            });
            cx.simulate_mouse_move(at, None, none);
            view.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
            cx.simulate_click(at, none);
            let pressed = view.read_with(cx, |v, _| v.pressed.clone());
            let after_frame = if per_render { None } else { Some("mouse click") };
            assert_eq!(pressed, vec![None, after_frame], "per_render: {per_render}");
        }
    }

    /// Boss's "1–4 clicks before pre-join opens": the pointer moves a pixel while the button is
    /// held, and gpui reports that as "not hovered". The hover at mouse down decides.
    #[test]
    fn join_click_with_a_jitter_is_taken() {
        let mut app = gpui::TestAppContext::single();
        let (view, cx) = app.add_window_view(|_, _| JoinProbe { hovered: false, armed: false, per_render: false, pressed: Vec::new() });
        let (at, nudged) = (gpui::point(gpui::px(250.), gpui::px(250.)), gpui::point(gpui::px(251.), gpui::px(250.)));
        let (button, none) = (gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_move(at, None, none);
        cx.run_until_parked();
        cx.simulate_mouse_down(at, button, none);
        cx.simulate_mouse_move(nudged, Some(button), none);
        cx.run_until_parked();
        assert!(!view.read_with(cx, |v, _| v.hovered), "gpui reports the held button as not hovered");
        cx.simulate_mouse_up(nudged, button, none);
        assert_eq!(view.read_with(cx, |v, _| v.pressed.clone()), vec![Some("mouse click")]);
    }
}
