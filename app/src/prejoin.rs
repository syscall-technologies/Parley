//! The pre-join screen (Teams' "Choose your video and audio options"), shown when Join is
//! pressed: the meeting's title, our camera preview, the camera and mic toggles with the mic's
//! level, the call devices and audio processing (the same settings as Settings → Devices), then
//! Join now or Cancel. The camera and the mic are open only while it shows and only while they
//! are toggled on; Join now, Cancel and dropping the view close both. Its toggles carry into the
//! call ([`JoinOptions`]).

use crate::theme::{SPACE_HALF, SPACE_2, SPACE_3, SPACE_4, SPACE_8};
use std::time::Duration;

use gpui::{AnyElement, Context, EventEmitter, FontWeight, Hsla, ObjectFit, SharedString, Window, div, prelude::*, px, rgb};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme, Icon, Sizable};
use teams_media::audio::{DeviceInfo, LevelMeter};
use teams_media::camera::PreviewSlot;

use crate::self_view::SelfView;
use crate::settings::Settings;
use crate::video_tile;

/// The preview's background, the call stage's (dark in both themes).
const PREVIEW: u32 = 0x141414;
const PREVIEW_TEXT: u32 = 0xadadad;
/// The column's width.
const COLUMN_W: f32 = 520.;
/// What sits above and just under the preview (padding, title, the camera and mic toggles), kept
/// in view under it.
const AROUND_PREVIEW: f32 = 300.;
/// Bars in the mic level meter.
const METER_BARS: usize = 12;

/// What the call starts with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JoinOptions {
    /// Join muted: silence from the first frame, and the server told so.
    pub muted: bool,
    /// Turn the camera on once connected.
    pub camera: bool,
}

/// The screen's two toggles: mic on and camera off to start with, like Teams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choices {
    pub mic: bool,
    pub camera: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Self { mic: true, camera: false }
    }
}

impl Choices {
    pub fn join_options(self) -> JoinOptions {
        JoinOptions { muted: !self.mic, camera: self.camera }
    }
}

/// Camera starts run off the UI thread (the permission prompt, `startRunning`). Each one gets a
/// number; one that finishes after the toggle went off, the camera changed or another start
/// began is not current, and its capture is stopped at once.
#[derive(Debug, Default)]
struct Starts(u64);

impl Starts {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn begin(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }

    fn cancel(&mut self) {
        self.0 += 1;
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn current(&self, n: u64) -> bool {
        self.0 == n
    }
}

/// The meter's fill (0–1) for a mic RMS: -60 dBFS and below empty, 0 dBFS full.
pub fn meter_fill(rms: f32) -> f32 {
    if rms <= 0.0 {
        return 0.0;
    }
    ((20.0 * rms.log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// The mic level meter: `METER_BARS` rising bars, the first `fill` (0–1) of them lit (also the
/// call's Mic menu).
pub fn meter(fill: f32, lit: Hsla, unlit: Hsla) -> AnyElement {
    let lit_bars = (fill * METER_BARS as f32).round() as usize;
    div()
        .flex()
        .items_end()
        .gap(SPACE_HALF)
        .h(px(14.))
        .children((0..METER_BARS).map(|i| div().w(px(4.)).h(px(6. + i as f32 * 0.7)).rounded(px(1.)).bg(if i < lit_bars { lit } else { unlit })))
        .into_any_element()
}

/// The preview's size: 16:9 (the camera's shape, never stretched), the column's width, smaller
/// in a short window so the toggles under it stay in view, never under 192 × 108.
pub fn preview_size(column_w: f32, window_h: f32) -> (f32, f32) {
    let h = (column_w * 9. / 16.).min((window_h - AROUND_PREVIEW).max(108.));
    (h * 16. / 9., h)
}

/// A process's first camera and audio device listing takes about a second (AVFoundation and
/// CoreAudio load their plug-ins), and the pre-join screen lists them on the UI thread. Done
/// once at launch on its own thread, so the first Join opens the screen at once too.
pub fn warm_up_devices() {
    std::thread::spawn(|| {
        let t0 = std::time::Instant::now();
        #[cfg(target_os = "macos")]
        let _ = teams_media::webcam::devices();
        let _ = (teams_media::audio::input_devices(), teams_media::audio::output_devices());
        log::info!(target: "join", "devices warmed up in {} ms", t0.elapsed().as_millis());
    });
}

/// Join now was pressed.
pub struct JoinNow(pub JoinOptions);

/// Cancel was pressed: back to where Join was.
pub struct PreJoinCancelled;

/// A device or audio processing change, to save like Settings → Devices does.
pub struct PreJoinSettings(pub Settings);

impl EventEmitter<JoinNow> for PreJoinView {}
impl EventEmitter<PreJoinCancelled> for PreJoinView {}
impl EventEmitter<PreJoinSettings> for PreJoinView {}

pub struct PreJoinView {
    title: SharedString,
    settings: Settings,
    choices: Choices,
    inputs: Vec<DeviceInfo>,
    outputs: Vec<DeviceInfo>,
    cameras: Vec<DeviceInfo>,
    /// The mic, while it is toggled on.
    meter: Option<LevelMeter>,
    /// The meter's fill, falling back slowly.
    level: f32,
    mic_error: Option<String>,
    #[cfg(target_os = "macos")]
    capture: Option<teams_media::webcam::Capture>,
    starts: Starts,
    preview: PreviewSlot,
    self_view: SelfView,
    camera_error: Option<String>,
}

impl PreJoinView {
    pub fn new(title: SharedString, settings: Settings, cx: &mut Context<Self>) -> Self {
        let t0 = std::time::Instant::now();
        let ms = || t0.elapsed().as_millis();
        #[cfg(target_os = "macos")]
        let cameras = teams_media::webcam::devices().into_iter().map(|d| DeviceInfo { id: d.id, name: d.name, is_default: false }).collect();
        #[cfg(not(target_os = "macos"))]
        let cameras = Vec::new();
        // The preview and the meter, one redraw per tick at most.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                if this.update(cx, |view, cx| view.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        log::info!(target: "join", "prejoin: +{} ms cameras listed", ms());
        let (inputs, outputs) = (teams_media::audio::input_devices(), teams_media::audio::output_devices());
        log::info!(target: "join", "prejoin: +{} ms audio devices listed", ms());
        let mut view = Self {
            title,
            settings,
            choices: Choices::default(),
            inputs,
            outputs,
            cameras,
            meter: None,
            level: 0.0,
            mic_error: None,
            #[cfg(target_os = "macos")]
            capture: None,
            starts: Starts::default(),
            preview: PreviewSlot::default(),
            self_view: SelfView::default(),
            camera_error: None,
        };
        view.open_mic();
        log::info!(target: "join", "prejoin: +{} ms mic meter open", ms());
        view
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let mut changed = self.self_view.refresh(&self.preview, cx);
        if let Some(meter) = &self.meter {
            let level = meter_fill(meter.level()).max(self.level - 0.05);
            changed |= (level - self.level).abs() > 0.01;
            self.level = level;
        }
        if changed {
            cx.notify();
        }
    }

    fn open_mic(&mut self) {
        self.meter = None;
        self.level = 0.0;
        match LevelMeter::open(self.settings.mic_device.as_deref()) {
            Ok(m) => {
                self.meter = Some(m);
                self.mic_error = None;
            }
            Err(e) => {
                log::warn!("prejoin: mic level: {e}");
                self.mic_error = Some(e);
            }
        }
    }

    pub fn toggle_mic(&mut self, cx: &mut Context<Self>) {
        self.choices.mic = !self.choices.mic;
        if self.choices.mic {
            self.open_mic();
        } else {
            self.meter = None;
            self.level = 0.0;
        }
        cx.notify();
    }

    pub fn toggle_camera(&mut self, cx: &mut Context<Self>) {
        self.choices.camera = !self.choices.camera;
        if self.choices.camera {
            self.start_camera(cx);
        } else {
            self.stop_camera(cx);
        }
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    fn start_camera(&mut self, cx: &mut Context<Self>) {
        use teams_media::{share, webcam};
        self.camera_error = None;
        let n = self.starts.begin();
        let (source, preview) = (webcam::Source::pick(self.settings.camera_device.as_deref()), self.preview.clone());
        // Preview only: nobody asks for layers, so nothing is encoded (and the frames go nowhere).
        let task = cx.background_executor().spawn(async move {
            let (tx, _) = std::sync::mpsc::channel();
            webcam::Capture::start(&source, Default::default(), share::FrameTx::new(tx, share::Waker::default()), preview)
        });
        cx.spawn(async move |this, cx| {
            let started = task.await;
            // A late start, or the view gone (the closure is dropped with it): the capture is
            // dropped here, which stops the camera.
            let _ = this.update(cx, |view, cx| match started {
                Ok(capture) if view.starts.current(n) => view.capture = Some(capture),
                Ok(_) => log::info!("prejoin: a camera start finished late, stopped"),
                Err(e) if view.starts.current(n) => {
                    log::warn!("prejoin: camera: {e}");
                    view.choices.camera = false;
                    view.camera_error = Some(e);
                    cx.notify();
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    #[cfg(not(target_os = "macos"))]
    fn start_camera(&mut self, cx: &mut Context<Self>) {
        self.choices.camera = false;
        self.camera_error = Some("no camera support on this platform yet".into());
        cx.notify();
    }

    /// The device stops (off the UI thread) and the picture goes.
    fn stop_camera(&mut self, cx: &mut Context<Self>) {
        self.starts.cancel();
        #[cfg(target_os = "macos")]
        if let Some(capture) = self.capture.take() {
            cx.background_executor().spawn(async move { drop(capture) }).detach();
        }
        self.preview.lock().unwrap().take();
        self.self_view.clear(cx);
    }

    /// Join now or Cancel: the camera and the mic close before the call opens its own.
    fn close(&mut self, cx: &mut Context<Self>) {
        self.stop_camera(cx);
        self.meter = None;
    }

    pub fn join_now(&mut self, cx: &mut Context<Self>) {
        let options = self.choices.join_options();
        log::info!("prejoin: join now {options:?}");
        self.close(cx);
        cx.emit(JoinNow(options));
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        log::info!("prejoin: cancelled");
        self.close(cx);
        cx.emit(PreJoinCancelled);
    }

    fn pick(&mut self, kind: &'static str, id: Option<String>, cx: &mut Context<Self>) {
        match kind {
            "mic" => self.settings.mic_device = id,
            "speaker" => self.settings.speaker_device = id,
            _ => self.settings.camera_device = id,
        }
        cx.emit(PreJoinSettings(self.settings.clone()));
        // A new mic or camera replaces the open one.
        if kind == "mic" && self.choices.mic {
            self.open_mic();
        }
        if kind == "camera" && self.choices.camera {
            self.stop_camera(cx);
            self.start_camera(cx);
        }
        cx.notify();
    }

    fn set_processing(&mut self, f: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        f(&mut self.settings);
        cx.emit(PreJoinSettings(self.settings.clone()));
        cx.notify();
    }

    /// A camera effect's switch, applied live like the call's Camera menu.
    fn effect_switch(&self, id: &'static str, on: bool, set: fn(&mut Settings, bool), cx: &mut Context<Self>) -> AnyElement {
        Switch::new(id).checked(on).on_change(cx.listener(move |view, v: &bool, _, cx| view.set_processing(|s| set(s, *v), cx))).into_any_element()
    }

    /// None, Blur, our pictures, the picked one, and "Choose a picture…".
    fn background_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.settings.camera_effects.background.clone();
        let choices = crate::self_view::background_choices(&current);
        let label = choices.iter().find(|(c, _)| *c == current).map_or_else(String::new, |(_, l)| l.clone());
        let view = cx.entity().downgrade();
        Button::new("prejoin-background")
            .outline()
            .small()
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Anchor::TopRight, move |mut menu, _, _| {
                for (choice, name) in choices.clone() {
                    let (view, checked) = (view.clone(), choice == current);
                    menu = menu.item(PopupMenuItem::new(name).checked(checked).on_click(move |_, _, cx| {
                        let choice = choice.clone();
                        let _ = view.update(cx, |view, cx| view.set_processing(|s| s.camera_effects.background = choice, cx));
                    }));
                }
                let view = view.clone();
                menu.item(PopupMenuItem::new("Choose a picture…").on_click(move |_, _, cx| {
                    let _ = view.update(cx, |_, cx| crate::self_view::pick_picture(cx, |view: &mut Self, bg, cx| view.set_processing(|s| s.camera_effects.background = bg, cx)));
                }))
            })
            .into_any_element()
    }

    /// A Teams-style dropdown, as in Settings → Devices: the current device, the list on click.
    fn picker(&self, kind: &'static str, list: &[DeviceInfo], current: Option<&String>, cx: &mut Context<Self>) -> AnyElement {
        let mut choices = vec![(None, "System default".to_string())];
        choices.extend(list.iter().map(|d| (Some(d.id.clone()), d.name.clone())));
        let label = choices.iter().find(|(id, _)| id.as_ref() == current).map_or("System default".to_string(), |(_, n)| n.clone());
        let (view, current) = (cx.entity().downgrade(), current.cloned());
        Button::new(kind)
            .outline()
            .small()
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Anchor::TopRight, move |mut menu, _, _| {
                for (id, name) in choices.clone() {
                    let (view, checked) = (view.clone(), id == current);
                    menu = menu.item(PopupMenuItem::new(name).checked(checked).on_click(move |_, _, cx| {
                        let id = id.clone();
                        let _ = view.update(cx, |view, cx| view.pick(kind, id, cx));
                    }));
                }
                menu
            })
            .into_any_element()
    }

    fn render_preview(&self, window_h: f32) -> AnyElement {
        let frame = self.self_view.frame().filter(|_| self.choices.camera);
        let note = match (&self.camera_error, self.choices.camera) {
            (Some(e), _) => format!("Camera: {e}"),
            (None, true) => "Starting your camera…".to_string(),
            (None, false) => "Your camera is off".to_string(),
        };
        let (w, h) = preview_size(COLUMN_W, window_h);
        div()
            .relative()
            .flex_none()
            .self_center()
            .w(px(w))
            .h(px(h))
            .rounded(px(6.))
            .overflow_hidden()
            .bg(rgb(PREVIEW))
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(rgb(PREVIEW_TEXT))
            .map(|d| match frame {
                Some(f) => d.child(video_tile::picture(f, ObjectFit::Cover)),
                None => d.child(note),
            })
            .into_any_element()
    }

    fn render_meter(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        meter(if self.choices.mic { self.level } else { 0.0 }, theme.primary, theme.border)
    }
}

impl Render for PreJoinView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let window_h = f32::from(window.viewport_size().height);
        let row = |label: &'static str, control: AnyElement| {
            div().py(SPACE_2).flex().items_center().justify_between().gap(SPACE_4).border_b_1().border_color(theme.border).child(div().text_sm().child(label)).child(control)
        };
        let toggle = |icon: &'static str, label: &'static str, switch: Switch| {
            div().flex().items_center().gap(SPACE_2).text_sm().child(Icon::empty().path(icon).small()).child(label).child(switch)
        };
        let mic_note = self.mic_error.clone().filter(|_| self.choices.mic).map(|e| div().text_xs().text_color(theme.danger).child(format!("Microphone: {e}")));
        div()
            .id("prejoin")
            .size_full()
            .overflow_y_scroll()
            .bg(theme.background)
            .flex()
            .justify_center()
            // Not stretched to the window's height: a short window scrolls instead of squeezing.
            .items_start()
            .child(
                div()
                    .w(px(COLUMN_W))
                    .py(SPACE_8)
                    .flex()
                    .flex_col()
                    .gap(SPACE_3)
                    .child(div().text_xl().font_weight(FontWeight::BOLD).child(self.title.clone()))
                    .child(div().text_sm().text_color(theme.muted_foreground).child("Choose your video and audio options"))
                    .child(self.render_preview(window_h))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(toggle(
                                if self.choices.camera { "icons/video.svg" } else { "icons/video-off.svg" },
                                "Camera",
                                Switch::new("prejoin-camera").checked(self.choices.camera).on_change(cx.listener(|view, _: &bool, _, cx| view.toggle_camera(cx))),
                            ))
                            .child(
                                div().flex().items_center().gap(SPACE_3).child(self.render_meter(cx)).child(toggle(
                                    if self.choices.mic { "icons/mic.svg" } else { "icons/mic-off.svg" },
                                    "Microphone",
                                    Switch::new("prejoin-mic").checked(self.choices.mic).on_change(cx.listener(|view, _: &bool, _, cx| view.toggle_mic(cx))),
                                )),
                            ),
                    )
                    .children(mic_note)
                    .child(row("Microphone", self.picker("mic", &self.inputs, self.settings.mic_device.as_ref(), cx)))
                    .child(row("Speaker", self.picker("speaker", &self.outputs, self.settings.speaker_device.as_ref(), cx)))
                    .child(row("Camera", self.picker("camera", &self.cameras, self.settings.camera_device.as_ref(), cx)))
                    .child(row("Mirror my video", self.effect_switch("prejoin-mirror", self.settings.camera_effects.mirror, |s, v| s.camera_effects.mirror = v, cx)))
                    .child(row("Adjust brightness", self.effect_switch("prejoin-brightness", self.settings.camera_effects.brightness, |s, v| s.camera_effects.brightness = v, cx)))
                    .child(row("Soft focus", self.effect_switch("prejoin-soft-focus", self.settings.camera_effects.soft_focus, |s, v| s.camera_effects.soft_focus = v, cx)))
                    .child(row("Background", self.background_picker(cx)))
                    .child(row(
                        "Echo cancellation",
                        Switch::new("prejoin-echo-cancellation")
                            .checked(self.settings.echo_cancellation)
                            .on_change(cx.listener(|view, v: &bool, _, cx| view.set_processing(|s| s.echo_cancellation = *v, cx)))
                            .into_any_element(),
                    ))
                    .child(row(
                        "Noise suppression",
                        Switch::new("prejoin-noise-suppression")
                            .checked(self.settings.noise_suppression)
                            .on_change(cx.listener(|view, v: &bool, _, cx| view.set_processing(|s| s.noise_suppression = *v, cx)))
                            .into_any_element(),
                    ))
                    .child(
                        div()
                            .pt(SPACE_2)
                            .flex()
                            .justify_end()
                            .gap(SPACE_2)
                            .child(Button::new("prejoin-cancel").outline().label("Cancel").on_click(cx.listener(|view, _, _, cx| view.cancel(cx))))
                            .child(Button::new("prejoin-join").primary().label("Join now").on_click(cx.listener(|view, _, _, cx| view.join_now(cx)))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_carry_into_the_call() {
        // Untouched: unmuted, camera off.
        assert_eq!(Choices::default().join_options(), JoinOptions { muted: false, camera: false });
        assert_eq!(Choices { mic: false, camera: false }.join_options(), JoinOptions { muted: true, camera: false });
        assert_eq!(Choices { mic: true, camera: true }.join_options(), JoinOptions { muted: false, camera: true });
        assert_eq!(Choices { mic: false, camera: true }.join_options(), JoinOptions { muted: true, camera: true });
        // The direct joins (`call:dev`, the test call) start like an untouched pre-join screen.
        assert_eq!(JoinOptions::default(), Choices::default().join_options());
    }

    #[test]
    fn a_late_camera_start_is_not_kept() {
        let mut s = Starts::default();
        let first = s.begin();
        assert!(s.current(first));
        // Toggled off while it started: that start is stale.
        s.cancel();
        assert!(!s.current(first));
        // On again: only the newest start counts.
        let second = s.begin();
        assert!(s.current(second) && !s.current(first));
        // A camera change restarts it.
        s.cancel();
        let third = s.begin();
        assert!(s.current(third) && !s.current(second));
    }

    #[test]
    fn preview_keeps_16_9() {
        for window_h in [200., 500., 600., 839., 1200., 2000.] {
            let (w, h) = preview_size(COLUMN_W, window_h);
            assert!((w / h - 16. / 9.).abs() < 1e-4, "{w}×{h} at {window_h}");
            assert!(w <= COLUMN_W + 1e-3 && h >= 108.);
        }
        // A normal window: the column's full width. A short one: smaller, the toggles in view.
        assert_eq!(preview_size(COLUMN_W, 839.), (COLUMN_W, COLUMN_W * 9. / 16.));
        assert_eq!(preview_size(COLUMN_W, 500.).1, 200.);
        assert_eq!(preview_size(COLUMN_W, 200.).1, 108.);
    }

    #[test]
    fn meter_scale() {
        assert_eq!(meter_fill(0.0), 0.0);
        assert_eq!(meter_fill(0.0001), 0.0, "-80 dBFS");
        assert!((meter_fill(0.001) - 0.0).abs() < 1e-6, "-60 dBFS is empty");
        assert!((meter_fill(0.01) - 1.0 / 3.0).abs() < 1e-3, "-40 dBFS, the talking level");
        assert!((meter_fill(0.1) - 2.0 / 3.0).abs() < 1e-3);
        assert_eq!(meter_fill(1.0), 1.0);
        assert_eq!(meter_fill(2.0), 1.0);
    }
}
