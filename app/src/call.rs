//! The in-call screen (M11): Teams' dark meeting stage with the title and timer, a tile per
//! participant (ours rings while we talk, or shows our camera), the participants list, Mute,
//! Camera, Share (M12) and Leave. Video in (§16): cameras on their tiles and a share on the
//! main stage (`video_tile`).
//! The call itself runs in `Backend::start_call`; this view only shows its updates.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, EventEmitter, FontWeight, Hsla, SharedString, Window, div, img, prelude::*, px, rgb};
#[cfg(target_os = "macos")]
use gpui::Entity;
use gpui_component::{Icon, Sizable as _};
use teams_core::calling::Participant;
use teams_core::video::Want;
use tokio::sync::mpsc;

use crate::backend::{Backend, CallHandle, CallUpdate};
use crate::self_view::{CameraState, SelfView};
use crate::video_tile::{self, Layout, Person};
#[cfg(target_os = "macos")]
use crate::platform::ShareOutline;
#[cfg(target_os = "macos")]
use crate::share_picker::{ShareCancelled, SharePicked, SharePicker};
#[cfg(target_os = "macos")]
use teams_media::screen::{self, Source};

/// The one dev test meeting (Boss's rule for M11: the only meeting we join in the app):
/// `calling::dev_meeting_file()` (`MSTEAMS_DEV_MEETING`, else the shared file written by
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

/// What a meeting chat's Join button does.
#[derive(Clone, Debug, PartialEq)]
pub enum MeetingJoin {
    /// Join in the app (only the dev meeting for now).
    InApp,
    /// Open the meeting's join link in the browser.
    Browser(String),
}

/// Join for a conversation: only meeting chats (`19:meeting_…`) have one; the dev meeting
/// joins in the app, every other meeting with a join link opens the browser.
pub fn meeting_join(conv: &str, join_url: Option<&str>, dev_thread: Option<&str>) -> Option<MeetingJoin> {
    if !conv.starts_with("19:meeting_") {
        return None;
    }
    if dev_thread == Some(conv) {
        return Some(MeetingJoin::InApp);
    }
    join_url.filter(|u| !u.is_empty()).map(|u| MeetingJoin::Browser(u.to_string()))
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

// Teams' meeting stage is dark in both themes.
const STAGE: u32 = 0x141414;
const BAR: u32 = 0x1f1f1f;
const TILE: u32 = 0x292929;
const TEXT: u32 = 0xffffff;
const MUTED_TEXT: u32 = 0xadadad;
const TALKING: u32 = 0x7f85f5;
const LEAVE: u32 = 0xc4314b;
const ERROR_STRIP: u32 = 0x3d1f24;
#[cfg(target_os = "macos")]
const SCREEN_RECORDING_SETTINGS: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

/// The call is over and its screen should go away.
pub struct CallClosed;

/// Back to the rest of the app while the call goes on.
pub struct CallMinimized;

enum Phase {
    Connecting,
    InCall(Instant),
    Leaving,
    Ended(Option<String>),
}

pub struct CallView {
    backend: Arc<Backend>,
    handle: CallHandle,
    title: SharedString,
    me: String,
    phase: Phase,
    roster: Vec<Participant>,
    muted: bool,
    speaking: bool,
    audio_error: Option<String>,
    share_error: Option<String>,
    camera: CameraState,
    camera_error: Option<String>,
    self_view: SelfView,
    /// Screen Recording is not granted: the status strip explains and links to Settings.
    share_permission_needed: bool,
    #[cfg(target_os = "macos")]
    picker: Option<Entity<SharePicker>>,
    #[cfg(target_os = "macos")]
    sharing: Option<(Source, Option<ShareOutline>)>,
    /// The latest decoded frame per receive line, which line shows which source, and the
    /// audio sources talking now.
    frames: HashMap<String, teams_media::video::Slot>,
    lines: HashMap<u32, String>,
    talking: Vec<u32>,
    /// What we last asked the call to show, and the lines we decode for it.
    shown: Option<(Vec<Want>, Option<Want>)>,
    decoding: Vec<String>,
}

impl EventEmitter<CallClosed> for CallView {}
impl EventEmitter<CallMinimized> for CallView {}

impl CallView {
    pub fn new(backend: Arc<Backend>, handle: CallHandle, mut updates: mpsc::UnboundedReceiver<CallUpdate>, title: SharedString, cx: &mut Context<Self>) -> Self {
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
        // Our camera's preview, about 15 frames a second while it is on.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(teams_media::camera::PREVIEW_EVERY).await;
                let show = |view: &mut Self, cx: &mut Context<Self>| {
                    if view.camera.is_on() && view.self_view.refresh(view.handle.preview(), cx) {
                        cx.notify();
                    }
                };
                if this.update(cx, show).is_err() {
                    break;
                }
            }
        })
        .detach();
        // The outline follows a shared window.
        #[cfg(target_os = "macos")]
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
        Self {
            me: format!("8:orgid:{}", backend.me),
            backend,
            handle,
            title,
            phase: Phase::Connecting,
            roster: Vec::new(),
            muted: false,
            speaking: false,
            audio_error: None,
            share_error: None,
            camera: CameraState::Off,
            camera_error: None,
            self_view: SelfView::default(),
            share_permission_needed: false,
            #[cfg(target_os = "macos")]
            picker: None,
            #[cfg(target_os = "macos")]
            sharing: None,
            frames: HashMap::new(),
            lines: HashMap::new(),
            talking: Vec::new(),
            shown: None,
            decoding: Vec::new(),
        }
    }

    pub fn ended(&self) -> bool {
        matches!(self.phase, Phase::Ended(_))
    }

    /// "12:34" since we connected, for the call bar outside this screen too.
    pub fn timer(&self) -> SharedString {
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
                }
            }
            CallUpdate::Roster(r) => self.roster = r,
            CallUpdate::Speaking(on) => self.speaking = on,
            CallUpdate::AudioError(e) => self.audio_error = Some(e),
            #[cfg(target_os = "macos")]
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
                    self.self_view.clear(cx);
                }
            }
            CallUpdate::CameraError(e) => {
                self.camera = self.camera.confirmed(false);
                self.self_view.clear(cx);
                self.camera_error = Some(e);
            }
            CallUpdate::Frames => self.frames = self.handle.video.take(),
            CallUpdate::VideoLines(lines) => self.lines = lines,
            CallUpdate::Talking(t) => self.talking = t,
            CallUpdate::Ended(reason) => {
                self.camera = CameraState::Off;
                self.self_view.clear(cx);
                #[cfg(target_os = "macos")]
                {
                    self.sharing = None;
                    self.picker = None;
                }
                let left = matches!(self.phase, Phase::Leaving);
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

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        self.handle.set_muted(self.muted);
        cx.notify();
    }

    fn toggle_camera(&mut self, cx: &mut Context<Self>) {
        let (state, ask) = self.camera.press();
        self.camera = state;
        if let Some(on) = ask {
            if !on {
                self.self_view.clear(cx);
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

    fn leave(&mut self, cx: &mut Context<Self>) {
        if !self.ended() {
            self.phase = Phase::Leaving;
            self.camera = CameraState::Off;
            self.self_view.clear(cx);
            #[cfg(target_os = "macos")]
            {
                self.sharing = None;
                self.picker = None;
            }
            self.handle.leave();
            cx.notify();
        }
    }

    #[cfg(target_os = "macos")]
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

    #[cfg(target_os = "macos")]
    fn stop_sharing(&mut self, cx: &mut Context<Self>) {
        self.handle.share(None);
        cx.notify();
    }

    /// Share, or Stop sharing in red while we share.
    #[cfg(target_os = "macos")]
    fn share_button(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.sharing.is_some() {
            return Self::bar_button_unhovered("call-share", "icons/screen-share-off.svg", "Stop sharing", true)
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

    #[cfg(not(target_os = "macos"))]
    fn share_button(&self, _: &mut Context<Self>) -> AnyElement {
        div().into_any_element()
    }

    /// Teams' red bar over the stage while we share.
    #[cfg(target_os = "macos")]
    fn sharing_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (source, _) = self.sharing.as_ref()?;
        Some(
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap_3()
                .px_4()
                .py_1p5()
                .bg(rgb(LEAVE))
                .text_sm()
                .child(Icon::empty().path("icons/screen-share.svg").small())
                .child(format!("You're sharing {}", source.title))
                .child(
                    div()
                        .id("share-banner-stop")
                        .px_3()
                        .py_0p5()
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

    #[cfg(not(target_os = "macos"))]
    fn sharing_banner(&self, _: &mut Context<Self>) -> Option<AnyElement> {
        None
    }

    /// Screen Recording is missing, or sharing failed.
    fn share_status(&self) -> Option<AnyElement> {
        let strip = || div().flex().items_center().gap_3().px_4().py_1().bg(rgb(ERROR_STRIP)).text_sm();
        if self.share_permission_needed {
            #[cfg(target_os = "macos")]
            return Some(
                strip()
                    .child(div().flex_1().child(
                        "Screen Recording permission is needed to share. Allow msteams in System Settings → Privacy & Security → Screen & System Audio Recording, then restart the app.",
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

    /// Everyone in the call; ourselves first (we are listed before the roster has us). Our
    /// other devices in the call (other endpoints of our MRI) get their own tile.
    fn people(&self) -> Vec<Person> {
        let mut people = vec![Person { mri: self.me.clone(), name: format!("{} (You)", self.backend.my_name), muted: self.muted, talking: self.speaking && !self.muted, camera: None, me: true }];
        let talking = |e: &teams_core::calling::Endpoint| e.audio.is_some_and(|a| self.talking.contains(&a));
        for p in &self.roster {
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
    fn remote_share(&self, people: &[Person]) -> Option<(String, u32)> {
        let mine = &self.handle.endpoint_id;
        self.roster.iter().find_map(|p| {
            let e = p.endpoints.iter().find(|e| e.in_call && &e.id != mine && e.share.is_some())?;
            let name = if p.mri == self.me { people.iter().find(|q| q.mri == p.mri && !q.me).map_or(p.name.clone(), |q| q.name.clone()) } else { p.name.clone() };
            Some((name, e.share?))
        })
    }

    /// The decoded picture of `source`, when its line has one.
    fn frame(&self, source: Option<u32>) -> Option<video_tile::Frame> {
        let slot = self.frames.get(self.lines.get(&source?)?)?;
        #[cfg(target_os = "macos")]
        return Some(slot.frame.clone());
        #[cfg(not(target_os = "macos"))]
        {
            let _ = slot;
            None
        }
    }

    fn tile(&self, ix: usize, size: (f32, f32), person: &Person) -> AnyElement {
        let avatar_size = (size.1 * 0.4).clamp(32., 96.);
        let avatar = crate::avatar::person(&self.backend, Some(&person.mri), &person.name).with_size(gpui_component::Size::Size(px(avatar_size))).into_any_element();
        // Our tile shows our own camera from the capture (already mirrored), not the network.
        let avatar = match (person.me && self.camera.is_on()).then(|| self.self_view.image()).flatten() {
            Some(preview) => img(preview).size_full().object_fit(gpui::ObjectFit::Cover).into_any_element(),
            None => avatar,
        };
        video_tile::tile(("call-tile", ix), size, person, self.frame(person.camera), avatar)
    }

    /// Subscribes to what this layout shows, and decodes only those lines (a hidden call
    /// screen decodes nothing).
    fn show(&mut self, cameras: Vec<Want>, share: Option<Want>) {
        let wanted = (cameras, share);
        if self.shown.as_ref() != Some(&wanted) {
            self.handle.show_video(wanted.0.clone(), wanted.1);
            self.shown = Some(wanted.clone());
        }
        let sources = wanted.0.iter().map(|w| w.source).chain(wanted.1.map(|w| w.source));
        let mut mids: Vec<String> = sources.filter_map(|s| self.lines.get(&s).cloned()).collect();
        mids.sort();
        if mids != self.decoding {
            self.handle.video.set_visible(mids.clone());
            self.decoding = mids;
        }
    }

    /// Back to the app: stop decoding until the call screen shows again.
    fn hide_video(&mut self) {
        self.handle.video.set_visible([]);
        self.decoding.clear();
        self.frames.clear();
    }

    /// The gallery, or the share above the camera strip.
    fn stage(&mut self, people: &[Person], window: &Window) -> AnyElement {
        let share = self.remote_share(people);
        let view = window.viewport_size();
        // The stage's box: the window less the top bar, the panel and the padding.
        let (w, h) = (video_tile::f(view.width) - 280. - 32., video_tile::f(view.height) - 56. - 32.);
        let layout = video_tile::layout(people.len(), share.is_some(), w.max(100.), (h - if share.is_some() { video_tile::STRIP_H } else { 0. }).max(100.));
        let (cameras, share_want) = video_tile::wants(people, share.as_ref().map(|s| s.1), &layout);
        self.show(cameras, share_want);
        let shown = video_tile::shown(people, &layout);
        match layout {
            Layout::Gallery { cols, tile, .. } => div()
                .flex_1()
                .min_w_0()
                .p_4()
                .flex()
                .flex_wrap()
                .content_center()
                .justify_center()
                .gap(px(video_tile::GAP))
                // Exactly `cols` per row.
                .max_w(px(cols as f32 * (tile.0 + video_tile::GAP) + 32.))
                .mx_auto()
                .children(shown.iter().enumerate().map(|(ix, p)| self.tile(ix, tile, p)))
                .into_any_element(),
            Layout::Share { tile, .. } => {
                let (name, source) = share.unwrap_or_default();
                let picture = self.frame(Some(source));
                div()
                    .flex_1()
                    .min_w_0()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap(px(video_tile::GAP))
                    .child(
                        div()
                            .id("call-share-stage")
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .rounded(px(8.))
                            .overflow_hidden()
                            .bg(gpui::black())
                            .flex()
                            .items_center()
                            .justify_center()
                            .map(|d| match picture {
                                // Fitted at its aspect ratio.
                                Some(f) => d.child(video_tile::picture(f, gpui::ObjectFit::Contain)),
                                None => d.text_sm().text_color(rgb(MUTED_TEXT)).child(format!("Loading {name}'s screen…")),
                            })
                            .child(
                                div()
                                    .absolute()
                                    .left_2()
                                    .top_2()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(4.))
                                    .bg(gpui::black().opacity(0.6))
                                    .text_xs()
                                    .child(format!("{name} is presenting")),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .justify_center()
                            .gap(px(video_tile::GAP))
                            .children(shown.iter().enumerate().map(|(ix, p)| self.tile(ix, tile, p))),
                    )
                    .into_any_element()
            }
        }
    }

    fn bar_button(id: &'static str, icon: &'static str, label: &'static str, active: bool) -> gpui::Stateful<gpui::Div> {
        Self::bar_button_unhovered(id, icon, label, active).hover(|d| d.bg(rgb(TILE)))
    }

    /// Without the hover style, for a button with its own (gpui allows one: a second one
    /// panics in debug builds).
    fn bar_button_unhovered(id: &'static str, icon: &'static str, label: &'static str, active: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .flex()
            .flex_col()
            .items_center()
            .gap_0p5()
            .px_3()
            .py_1()
            .rounded(px(4.))
            .cursor_pointer()
            .text_xs()
            .text_color(rgb(if active { TEXT } else { MUTED_TEXT }))
            .child(Icon::empty().path(icon))
            .child(label)
    }
}

impl Render for CallView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let people = self.people();
        let status = match &self.phase {
            Phase::Ended(Some(reason)) => Some(format!("Call ended: {reason}")),
            _ => self.audio_error.as_ref().map(|e| format!("Audio: {e}")),
        };
        let top = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(56.))
            .px_4()
            .bg(rgb(BAR))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .id("call-back")
                            .cursor_pointer()
                            .child(Icon::empty().path("icons/chevron-left.svg"))
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.hide_video();
                                cx.emit(CallMinimized)
                            })),
                    )
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(self.title.clone()))
                    .child(div().text_sm().text_color(rgb(MUTED_TEXT)).child(self.timer())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Self::bar_button("call-people", "icons/users.svg", "People", true))
                    .child(
                        Self::bar_button("call-mic", if self.muted { "icons/mic-off.svg" } else { "icons/mic.svg" }, if self.muted { "Unmute" } else { "Mute" }, true)
                            .on_click(cx.listener(|view, _, _, cx| view.toggle_mute(cx))),
                    )
                    .child(self.camera_button(cx))
                    .child(self.share_button(cx))
                    .child(
                        div()
                            .id("call-leave")
                            .flex()
                            .items_center()
                            .gap_1()
                            .ml_2()
                            .px_4()
                            .py_1p5()
                            .rounded(px(4.))
                            .bg(rgb(LEAVE))
                            .hover(|d| d.opacity(0.9))
                            .cursor_pointer()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Icon::empty().path("icons/phone-off.svg"))
                            .child("Leave")
                            .on_click(cx.listener(|view, _, _, cx| view.leave(cx))),
                    ),
            );
        let stage = self.stage(&people, window);
        let panel = div()
            .w(px(280.))
            .h_full()
            .flex_none()
            .bg(rgb(BAR))
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Participants"))
            .child(div().text_xs().text_color(rgb(MUTED_TEXT)).child(format!("In this meeting ({})", people.len())))
            .children(people.iter().map(|Person { mri, name, muted, talking, .. }| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .child(
                        div()
                            .rounded_full()
                            .border_2()
                            .border_color(if *talking { Hsla::from(rgb(TALKING)) } else { Hsla::from(rgb(BAR)) })
                            .child(crate::avatar::person(&self.backend, Some(mri), name).small()),
                    )
                    .child(div().flex_1().min_w_0().text_sm().truncate().child(name.clone()))
                    .child(Icon::empty().path(if *muted { "icons/mic-off.svg" } else { "icons/mic.svg" }).small().text_color(rgb(MUTED_TEXT)))
            }));
        let root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(STAGE))
            .text_color(rgb(TEXT))
            .child(top)
            .children(status.map(|s| div().px_4().py_1().bg(rgb(ERROR_STRIP)).text_sm().child(s)))
            .children(self.share_status())
            .children(self.sharing_banner(cx))
            .child(div().flex_1().min_h_0().flex().child(stage).child(panel));
        #[cfg(target_os = "macos")]
        let root = root.children(self.picker.clone());
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_in_app_only_for_the_dev_meeting() {
        let dev = Some("19:meeting_dev@thread.v2");
        assert_eq!(meeting_join("19:meeting_dev@thread.v2", None, dev), Some(MeetingJoin::InApp));
        assert_eq!(
            meeting_join("19:meeting_other@thread.v2", Some("https://teams.microsoft.com/l/meetup-join/x"), dev),
            Some(MeetingJoin::Browser("https://teams.microsoft.com/l/meetup-join/x".into()))
        );
        assert_eq!(meeting_join("19:meeting_other@thread.v2", Some(""), dev), None, "no join link");
        assert_eq!(meeting_join("19:meeting_other@thread.v2", None, None), None);
        assert_eq!(meeting_join("19:abc@thread.v2", Some("https://x"), dev), None, "group chat");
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
                    .on_click(cx.listener(|view, event, _, _| view.pressed.push(join_activation(event, view.hovered))))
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
            let (view, cx) = app.add_window_view(|_, _| JoinProbe { hovered: false, per_render, pressed: Vec::new() });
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
}
