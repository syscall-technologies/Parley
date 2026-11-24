//! The call bar: a dark capsule floating over the stage's bottom edge (FaceTime), with Teams'
//! controls in Teams' order: the timer; Mic and Camera (each with a device menu over its chevron)
//! and Share, a separator, Chat, People, Raise, React and More; Leave as a red pill. Buttons are
//! an outline icon over a small label, all one width; an open panel's button is accent-tinted and
//! underlined. Menus open upward.

use crate::theme::{SPACE_HALF, SPACE_1, SPACE_2, SPACE_3, SPACE_4};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, Entity, FontWeight, SharedString, div, prelude::*, px, rgb};
use gpui_component::Icon;
use gpui_component::slider::{Slider, SliderEvent, SliderState};
use gpui_component::switch::Switch;
use teams_media::audio::DeviceInfo;

use super::{CallMinimized, CallView, LEAVE, MUTED_TEXT, Side, TALKING, TEXT};
use crate::settings::Settings;

/// The capsule's height, and its gap to the stage's bottom edge.
pub const BAR_H: f32 = 64.;
pub const BAR_GAP: f32 = 20.;
const BUTTON_W: f32 = 58.;
/// The capsule: #2A2A2C at 92 % (white text 14.3:1, labels #AEAEB2 6.5:1) with a faint rim.
const CAPSULE: u32 = 0x2a2a2c;
const ICON: f32 = 22.;
const MENU_BG: u32 = 0x292929;
const SEPARATOR: u32 = 0x3d3d3d;

/// The bar's drop-down menus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Menu {
    Mic,
    Camera,
    More,
}

/// Steps of the Mic button icon's fill.
const MIC_STEPS: u8 = 4;

/// The Mic button icon's fill step (0 = plain icon, 1..=`MIC_STEPS`) for a meter fill
/// (`prejoin::meter_fill`): the talking level (-40 dBFS, fill 1/3) lights the first step,
/// -10 dBFS (fill 5/6, a loud voice) fills it.
pub fn mic_step(fill: f32) -> u8 {
    const TALK: f32 = 1. / 3.;
    const LOUD: f32 = 5. / 6.;
    if fill < TALK {
        return 0;
    }
    (((fill - TALK) / (LOUD - TALK) * MIC_STEPS as f32).floor() as u8 + 1).min(MIC_STEPS)
}

/// The unmuted Mic button's icon, filling from the bottom with our voice level like Teams'. A
/// view of its own: at 20 Hz it reads the mic level and redraws only itself, only when the step
/// changes (never while quiet or muted).
pub struct MicLevel {
    /// The level (a meter fill, falling back slowly) and the step shown.
    level: f32,
    step: u8,
}

impl MicLevel {
    pub fn new(audio: std::sync::Arc<teams_media::audio::Controls>, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let tick = |m: &mut Self, cx: &mut Context<Self>| {
                    let muted = audio.muted.load(Ordering::Relaxed);
                    m.level = if muted { 0. } else { crate::prejoin::meter_fill(audio.mic_level()).max(m.level - 0.05) };
                    let step = mic_step(m.level);
                    if step != m.step {
                        m.step = step;
                        cx.notify();
                    }
                };
                if this.update(cx, tick).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { level: 0., step: 0 }
    }
}

impl Render for MicLevel {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        let fill = ICON * self.step as f32 / MIC_STEPS as f32;
        let icon = || Icon::empty().path("icons/mic.svg").size(px(ICON));
        div()
            .relative()
            .flex_none()
            .size(px(ICON))
            .child(icon())
            // The same glyph in the speaking colour, clipped to its bottom `fill`.
            .child(div().absolute().left_0().bottom_0().w(px(ICON)).h(px(fill)).overflow_hidden().child(div().absolute().left_0().bottom_0().child(icon().text_color(rgb(TALKING)))))
    }
}

/// The saved devices and audio processing changed in a call menu: the shell saves them.
pub struct CallSettings(pub Settings);

/// The bar's menus: which is open, the one a click outside just closed (that click on its own
/// chevron must not open it again), and the devices listed when a menu opened.
#[derive(Default)]
pub struct Menus {
    open: Option<Menu>,
    closed: Option<(Menu, Instant)>,
    inputs: Vec<DeviceInfo>,
    outputs: Vec<DeviceInfo>,
    cameras: Vec<DeviceInfo>,
    /// The Mic menu's speaker volume slider (made when the menu first opens).
    volume: Option<Entity<SliderState>>,
    /// The Mic menu's level meter fill (0–1), falling back slowly.
    level: f32,
    /// The tallest a menu can be in this window (it scrolls past that).
    max_h: gpui::Pixels,
    /// Soft focus strength, while the Camera menu is open.
    soft_focus: Option<gpui::Entity<SliderState>>,
}

fn cameras() -> Vec<DeviceInfo> {
    #[cfg(target_os = "macos")]
    return teams_media::webcam::devices().into_iter().map(|d| DeviceInfo { id: d.id, name: d.name, is_default: false }).collect();
    #[cfg(not(target_os = "macos"))]
    Vec::new()
}

impl CallView {
    /// A bar button: the icon over its label, hover-lit. `enabled` greys it out (not connected yet).
    pub(super) fn bar_button(id: &'static str, icon: &'static str, label: &'static str, enabled: bool) -> gpui::Stateful<gpui::Div> {
        Self::bar_button_unhovered(id, icon, label, enabled).hover(|d| d.bg(gpui::white().opacity(0.12)))
    }

    /// Without the hover style, for a button with its own (gpui allows one: a second one
    /// panics in debug builds).
    pub(super) fn bar_button_unhovered(id: &'static str, icon: &'static str, label: &'static str, enabled: bool) -> gpui::Stateful<gpui::Div> {
        Self::bar_item(id, Icon::empty().path(icon).size(px(ICON)), label, enabled)
    }

    fn bar_item(id: &'static str, top: impl IntoElement, label: &'static str, enabled: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .relative()
            .flex_none()
            .w(px(BUTTON_W))
            .h(px(52.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(SPACE_1)
            .rounded(px(12.))
            .cursor_pointer()
            .text_size(px(11.))
            .text_color(rgb(if enabled { TEXT } else { MUTED_TEXT }))
            .child(top)
            .child(label)
    }

    /// The open panel's button: accent-tinted and underlined, as in Teams.
    pub(super) fn selected(d: gpui::Stateful<gpui::Div>, on: bool) -> gpui::Stateful<gpui::Div> {
        d.when(on, |d| d.text_color(rgb(TALKING)).child(div().absolute().bottom_0().left(px(18.)).right(px(18.)).h(px(2.)).rounded_full().bg(rgb(TALKING))))
    }

    fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        if self.menus.closed.take().is_some_and(|(m, at)| m == menu && at.elapsed() < Duration::from_millis(300)) {
            return;
        }
        self.menus.open = (self.menus.open != Some(menu)).then_some(menu);
        match self.menus.open {
            Some(Menu::Mic) => {
                (self.menus.inputs, self.menus.outputs) = (teams_media::audio::input_devices(), teams_media::audio::output_devices());
                self.open_mic_menu(cx);
            }
            Some(Menu::Camera) => {
                self.menus.cameras = cameras();
                let strength = self.settings.camera_effects.soft_focus_strength as f32;
                let slider = cx.new(|_| SliderState::new().min(1.).max(100.).default_value(strength));
                cx.subscribe(&slider, |view, _, e: &SliderEvent, cx| {
                    if let SliderEvent::Change(v) = e {
                        let v = v.start().round().clamp(1., 100.) as u8;
                        if v != view.settings.camera_effects.soft_focus_strength {
                            view.change_settings(|s| s.camera_effects.soft_focus_strength = v, cx);
                        }
                    }
                })
                .detach();
                self.menus.soft_focus = Some(slider);
            }
            _ => {}
        }
        cx.notify();
    }

    /// The volume slider, and the meter's 20 Hz refresh while the menu stays open.
    fn open_mic_menu(&mut self, cx: &mut Context<Self>) {
        if self.menus.volume.is_none() {
            let volume = self.settings.speaker_volume as f32;
            let state = cx.new(|_| SliderState::new().min(0.).max(100.).step(1.).default_value(volume));
            cx.subscribe(&state, |view, _, ev: &SliderEvent, cx| match ev {
                // Live while dragging; saved on release.
                SliderEvent::Change(v) => {
                    view.settings.speaker_volume = v.end().round() as u8;
                    view.handle.audio.volume.store(view.settings.speaker_volume, Ordering::Relaxed);
                    cx.notify();
                }
                SliderEvent::Release(_) => view.change_settings(|_| {}, cx),
            })
            .detach();
            self.menus.volume = Some(state);
        }
        self.menus.level = 0.;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let open = this.update(cx, |view, cx| {
                    let open = view.menus.open == Some(Menu::Mic);
                    let level = crate::prejoin::meter_fill(view.handle.audio.mic_level()).max(view.menus.level - 0.05);
                    if open && (level - view.menus.level).abs() > 0.01 {
                        view.menus.level = level;
                        cx.notify();
                    }
                    open
                });
                if !open.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.menus.open.take() {
            self.menus.closed = Some((m, Instant::now()));
            cx.notify();
        }
    }

    /// A device or processing choice from a menu: applied to the call at once, saved by the shell.
    fn change_settings(&mut self, f: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let before = self.settings.clone();
        f(&mut self.settings);
        let s = &self.settings;
        if (&s.mic_device, &s.speaker_device) != (&before.mic_device, &before.speaker_device) {
            self.handle.set_devices(s.mic_device.clone(), s.speaker_device.clone());
        }
        if s.audio_processing() != before.audio_processing() {
            self.handle.set_processing(s.audio_processing());
        }
        if s.camera_device != before.camera_device {
            self.handle.set_camera_device(s.camera_device.clone());
            // A running camera restarts on the new one.
            if self.camera.is_on() {
                self.toggle_camera(cx);
                self.toggle_camera(cx);
            }
        }
        cx.emit(CallSettings(self.settings.clone()));
        cx.notify();
    }

    /// A button with its menu's chevron to the right (Mic, Camera).
    fn split_button(&self, button: gpui::Stateful<gpui::Div>, chevron_id: &'static str, menu: Menu, body: impl FnOnce(&Self, &mut Context<Self>) -> Vec<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let open = self.menus.open == Some(menu);
        let popover = open.then(|| self.popover(340., body(self, cx), cx));
        div()
            .relative()
            .flex()
            .items_center()
            .child(button)
            .child(
                div()
                    .id(chevron_id)
                    .h(px(52.))
                    .w(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_color(rgb(MUTED_TEXT))
                    .hover(|d| d.bg(gpui::white().opacity(0.12)))
                    .when(open, |d| d.bg(gpui::white().opacity(0.12)))
                    .child(Icon::empty().path("icons/chevron-down.svg").size(px(14.)))
                    .on_click(cx.listener(move |view, _, _, cx| view.toggle_menu(menu, cx))),
            )
            .children(popover)
            .into_any_element()
    }

    /// A menu over the button it belongs to (whose element must be `relative`).
    fn popover(&self, width: f32, items: Vec<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        div().absolute().top_0().left_0().child(gpui::deferred(
            gpui::anchored().anchor(gpui::Anchor::BottomLeft).snap_to_window_with_margin(px(8.)).child(
                div()
                    .id("call-menu")
                    .occlude()
                    .mb(SPACE_2)
                    .w(px(width))
                    .max_h(self.menus.max_h)
                    .overflow_y_scroll()
                    .py(SPACE_2)
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(SEPARATOR))
                    .bg(rgb(MENU_BG))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .text_size(px(14.))
                    .text_color(rgb(TEXT))
                    // In a child, so the rows keep their height when the menu scrolls.
                    .child(div().flex().flex_col().children(items))
                    .on_mouse_down_out(cx.listener(|view, _, _, cx| view.close_menu(cx))),
            ),
        )
        .with_priority(1))
        .into_any_element()
    }

    fn heading(text: &'static str) -> AnyElement {
        div().px(SPACE_4).pt(SPACE_2).pb(SPACE_1).text_size(px(13.)).text_color(rgb(MUTED_TEXT)).child(text).into_any_element()
    }

    fn rule() -> AnyElement {
        div().my(SPACE_2).mx(SPACE_4).h(px(1.)).bg(rgb(SEPARATOR)).into_any_element()
    }

    /// "System default" and each device as radio rows; `pick` saves the choice.
    fn radios(&self, id: &'static str, list: &[DeviceInfo], current: Option<&String>, pick: fn(&mut Settings, Option<String>), cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut choices = vec![(None, "System default".to_string())];
        choices.extend(list.iter().map(|d| (Some(d.id.clone()), d.name.clone())));
        // A saved device that is gone: the call uses the default.
        let current = current.filter(|id| list.iter().any(|d| &d.id == *id));
        choices
            .into_iter()
            .enumerate()
            .map(|(i, (device, name))| {
                let on = device.as_ref() == current;
                Self::radio_row(SharedString::from(format!("{id}-{i}")), name, on, cx.listener(move |view, _, _, cx| {
                    let device = device.clone();
                    view.change_settings(|s| pick(s, device), cx)
                }))
            })
            .collect()
    }

    /// One radio row: the dot, the label, a click handler.
    fn radio_row(id: SharedString, name: String, on: bool, click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static) -> AnyElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(SPACE_3)
            .px(SPACE_4)
            .py(SPACE_2)
            .cursor_pointer()
            .hover(|d| d.bg(gpui::white().opacity(0.12)))
            .child(
                div()
                    .flex_none()
                    .size(px(16.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(if on { TALKING } else { MUTED_TEXT }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(on, |d| d.child(div().size(px(8.)).rounded_full().bg(rgb(TALKING)))),
            )
            .child(div().min_w_0().truncate().child(name))
            .on_click(click)
            .into_any_element()
    }

    fn toggle(id: &'static str, label: &'static str, on: bool, set: fn(&mut Settings, bool), cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(SPACE_4)
            .py(SPACE_2)
            .child(label)
            .child(Switch::new(id).checked(on).on_change(cx.listener(move |view, v: &bool, _, cx| view.change_settings(|s| set(s, *v), cx))))
            .into_any_element()
    }

    /// An icon, then a control filling the row, then an optional trailing label.
    fn level_row(icon: &'static str, control: impl IntoElement, trailing: Option<String>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(SPACE_3)
            .px(SPACE_4)
            .py(SPACE_2)
            .child(Icon::empty().path(icon).size(px(16.)).text_color(rgb(MUTED_TEXT)))
            .child(div().flex_1().min_w_0().flex().items_center().child(control))
            .children(trailing.map(|t| div().w(px(32.)).text_size(px(12.)).text_color(rgb(MUTED_TEXT)).child(t)))
            .into_any_element()
    }

    /// Mic's menu: speaker and its volume, microphone and its level, then our two opt-in
    /// processing switches.
    fn mic_menu(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut items = vec![Self::heading("Speaker")];
        items.extend(self.radios("call-speaker", &self.menus.outputs, self.settings.speaker_device.as_ref(), |s, d| s.speaker_device = d, cx));
        if let Some(volume) = &self.menus.volume {
            let icon = if self.settings.speaker_volume == 0 { "icons/volume-x.svg" } else { "icons/volume-2.svg" };
            items.push(Self::level_row(icon, Slider::new(volume).w_full().bg(rgb(TALKING)).text_color(gpui::white()).accessibility_label("Speaker volume"), Some(format!("{}%", self.settings.speaker_volume))));
        }
        items.push(Self::rule());
        items.push(Self::heading("Microphone"));
        items.extend(self.radios("call-mic-device", &self.menus.inputs, self.settings.mic_device.as_ref(), |s, d| s.mic_device = d, cx));
        items.push(Self::level_row("icons/mic.svg", crate::prejoin::meter(self.menus.level, rgb(TALKING).into(), rgb(SEPARATOR).into()), None));
        items.push(Self::rule());
        items.push(Self::toggle("call-noise", "Noise suppression", self.settings.noise_suppression, |s, v| s.noise_suppression = v, cx));
        items.push(Self::toggle("call-echo", "Echo cancellation", self.settings.echo_cancellation, |s, v| s.echo_cancellation = v, cx));
        items
    }

    /// Camera's menu, as in Teams: the camera, then its look (applied live to the self view and
    /// to what we send; the mirror only to our self view) and the background.
    fn camera_menu(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let fx = &self.settings.camera_effects;
        let mut items = vec![Self::heading("Camera")];
        items.extend(self.radios("call-camera-device", &self.menus.cameras, self.settings.camera_device.as_ref(), |s, d| s.camera_device = d, cx));
        items.push(Self::rule());
        items.push(Self::toggle("call-camera-mirror", "Mirror my video", fx.mirror, |s, v| s.camera_effects.mirror = v, cx));
        items.push(Self::toggle("call-camera-brightness", "Adjust brightness", fx.brightness, |s, v| s.camera_effects.brightness = v, cx));
        items.push(Self::toggle("call-camera-soft-focus", "Soft focus", fx.soft_focus, |s, v| s.camera_effects.soft_focus = v, cx));
        if let Some(slider) = self.menus.soft_focus.as_ref().filter(|_| fx.soft_focus) {
            items.push(div().px(SPACE_4).pb(SPACE_2).child(Slider::new(slider).accessibility_label("Soft focus strength")).into_any_element());
        }
        items.push(Self::rule());
        items.push(Self::heading("Background"));
        for (i, (choice, label)) in crate::self_view::background_choices(&fx.background).into_iter().enumerate() {
            let on = choice == fx.background;
            items.push(Self::radio_row(SharedString::from(format!("call-camera-bg-{i}")), label, on, cx.listener(move |view, _, _, cx| {
                let choice = choice.clone();
                view.change_settings(|s| s.camera_effects.background = choice, cx)
            })));
        }
        items.push(
            div()
                .id("call-camera-bg-pick")
                .px(SPACE_4)
                .py(SPACE_2)
                .cursor_pointer()
                .hover(|d| d.bg(gpui::white().opacity(0.12)))
                .text_color(rgb(MUTED_TEXT))
                .child("Choose a picture…")
                .on_click(cx.listener(|_, _, _, cx| crate::self_view::pick_picture(cx, |view: &mut Self, bg, cx| view.change_settings(|s| s.camera_effects.background = bg, cx))))
                .into_any_element(),
        );
        items
    }

    /// More: back to the rest of the app while the call goes on.
    fn more_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.menus.open == Some(Menu::More);
        let popover = open.then(|| {
            let back = div()
                .id("call-minimize")
                .flex()
                .items_center()
                .gap(SPACE_3)
                .px(SPACE_4)
                .py(SPACE_2)
                .cursor_pointer()
                .hover(|d| d.bg(gpui::white().opacity(0.12)))
                .child(Icon::empty().path("icons/minimize-2.svg").size(px(18.)))
                .child("Back to chats")
                .on_click(cx.listener(|view, _, _, cx| {
                    view.menus.open = None;
                    view.stage.update(cx, |stage, _| stage.hide());
                    cx.emit(CallMinimized)
                }));
            self.popover(220., vec![back.into_any_element()], cx)
        });
        div()
            .relative()
            .child(Self::selected(Self::bar_button("call-more", "icons/ellipsis.svg", "More", true), open).on_click(cx.listener(|view, _, _, cx| view.toggle_menu(Menu::More, cx))))
            .children(popover)
            .into_any_element()
    }

    /// People with the count next to its icon.
    fn people_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.people().len();
        let top = div().flex().items_center().gap(SPACE_1).child(Icon::empty().path("icons/users.svg").size(px(ICON))).child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(count.to_string()));
        Self::selected(Self::bar_item("call-people", top, "People", true).hover(|d| d.bg(gpui::white().opacity(0.12))), self.side == Side::People)
            .on_click(cx.listener(|view, _, _, cx| view.show_side(Side::People, cx)))
            .into_any_element()
    }

    fn mic_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = if self.muted {
            Self::bar_button("call-mic", "icons/mic-off.svg", "Mic", true)
        } else {
            Self::bar_item("call-mic", self.mic_level.clone(), "Mic", true).hover(|d| d.bg(gpui::white().opacity(0.12)))
        };
        let button = button.on_click(cx.listener(|view, _, _, cx| view.toggle_mute(cx)));
        self.split_button(button, "call-mic-menu", Menu::Mic, Self::mic_menu, cx)
    }

    /// The floating capsule (a cached `Part`, laid over the stage's bottom edge).
    pub(super) fn render_top(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) -> AnyElement {
        self.menus.max_h = window.viewport_size().height - px(BAR_H + BAR_GAP + 40.);
        let separator = || div().flex_none().w(px(1.)).h(px(32.)).mx(SPACE_1).bg(rgb(SEPARATOR));
        let camera = self.camera_button(cx);
        let camera = self.split_button(div().id("call-camera-wrap").child(camera), "call-camera-menu", Menu::Camera, Self::camera_menu, cx);
        div().size_full().flex().justify_center().child(
            div()
                .id("call-capsule")
                .occlude()
                .flex()
                .items_center()
                .gap(SPACE_HALF)
                .h_full()
                .pl(SPACE_4)
                .pr(SPACE_2)
                .rounded_full()
                .bg(rgb(CAPSULE).opacity(0.92))
                .border_1()
                .border_color(gpui::white().opacity(0.08))
                .shadow_lg()
                .child(div().w(px(52.)).text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(self.timer()))
                .child(separator())
                .child(self.mic_button(cx))
                .child(camera)
                .child(self.share_button(cx))
                .child(separator())
                .children(self.chat_button(cx))
                .child(self.people_button(cx))
                .child(self.hand_button(cx))
                .child(self.react_button(cx))
                .child(self.more_button(cx))
                .child(separator())
                .child(
                    div()
                        .id("call-leave")
                        .ml(SPACE_1)
                        .flex()
                        .items_center()
                        .gap(SPACE_2)
                        .h(px(40.))
                        .px(SPACE_4)
                        .rounded_full()
                        .bg(rgb(LEAVE))
                        .hover(|d| d.opacity(0.9))
                        .cursor_pointer()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(Icon::empty().path("icons/phone-off.svg").size(px(18.)))
                        .child("Leave")
                        .on_click(cx.listener(|view, _, _, cx| view.leave(cx))),
                ),
        )
        .into_any_element()
    }

    /// A side panel's header: its title and a close button.
    pub(super) fn panel_header(&self, title: &'static str, side: Side, cx: &mut Context<Self>) -> AnyElement {
        use gpui_component::ActiveTheme as _;
        let hover = cx.theme().list_hover;
        div()
            .h(px(56.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px(SPACE_4)
            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                div()
                    .id(SharedString::from(format!("call-close-{title}")))
                    .size(px(32.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .child(Icon::empty().path("icons/x.svg").size(gpui::rems(crate::theme::ICON_TOOLBAR)))
                    .on_click(cx.listener(move |view, _, _, cx| view.show_side(side, cx))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_icon_follows_the_voice() {
        use crate::prejoin::meter_fill;
        let step = |dbfs: f32| mic_step(meter_fill(10f32.powf(dbfs / 20.)));
        assert_eq!([mic_step(0.), step(-60.), step(-45.)], [0, 0, 0], "silence and room noise: the plain icon");
        assert_eq!(step(-39.), 1, "the talking level lights the first step");
        assert!(step(-30.) < step(-20.) && step(-20.) < MIC_STEPS, "louder fills more: {} {}", step(-30.), step(-20.));
        assert_eq!([step(-10.), step(0.), mic_step(2.)], [MIC_STEPS; 3], "loud is full, never past it");
        let steps: Vec<u8> = (0..=100).map(|i| mic_step(i as f32 / 100.)).collect();
        assert!(steps.windows(2).all(|w| w[0] <= w[1]), "rises with the level");
    }
}
