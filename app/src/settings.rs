//! User preferences, stored in the local cache database.

use serde::{Deserialize, Serialize};
use teams_media::audio::Processing;
use teams_media::share::{self, Quality};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Also list group chats Teams marks hidden (1:1 chats are always listed).
    pub show_hidden_chats: bool,
    pub theme: ThemePref,
    /// CPU/RAM usage bar at the bottom of the window.
    pub show_resource_bar: bool,
    /// Desktop banners for new messages.
    pub notifications: bool,
    /// Banners only for @mentions and 1:1 chats.
    pub notify_mentions_only: bool,
    pub message_layout: MessageLayout,
    /// Call devices by cpal id; `None` = the system default.
    pub mic_device: Option<String>,
    pub speaker_device: Option<String>,
    /// The camera by `AVCaptureDevice.uniqueID`; `None` = the system default.
    pub camera_device: Option<String>,
    /// Call audio processing, both opt-in.
    pub echo_cancellation: bool,
    pub noise_suppression: bool,
    /// Call speaker volume in percent (the Mic menu's slider).
    pub speaker_volume: u8,
    /// Short local sounds when we join or leave a call and when the mic is muted or unmuted
    /// (Settings › Call sounds; Teams' default: on).
    pub mute_sound: bool,
    /// Screen sharing caps; `Auto` is what Teams sends (1080p, up to 30 fps).
    pub share_resolution: ShareResolution,
    pub share_frame_rate: ShareFrameRate,
    /// UI zoom in percent (`theme::Zoom`).
    pub zoom: u16,
    /// The accent colour (`System` follows macOS).
    pub accent: Accent,
    /// The window chrome's backdrop: plain, tinted or a gradient of the accent.
    pub backdrop: Backdrop,
    /// Decorative motion (messages sliding in, smooth scrolling, floating call reactions); opt-in.
    pub animations: bool,
    /// Calls open in a window of their own (Teams' default); off keeps them in the main window.
    pub call_window: bool,
    /// The call window's last frame (x, y, width, height in points).
    pub call_window_bounds: Option<[f32; 4]>,
    /// The Camera menu's settings, applied live.
    pub camera_effects: CameraEffects,
}

/// Our camera's look (Teams' Camera menu and video effects). The mirror is only our self
/// view; the rest is in what others see too.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraEffects {
    pub mirror: bool,
    pub brightness: bool,
    pub soft_focus: bool,
    /// 1–100.
    pub soft_focus_strength: u8,
    pub background: CameraBackground,
}

impl Default for CameraEffects {
    fn default() -> Self {
        Self { mirror: true, brightness: false, soft_focus: false, soft_focus_strength: 50, background: CameraBackground::None }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum CameraBackground {
    #[default]
    None,
    Blur,
    /// One of ours, by name (`self_view::BACKGROUNDS`).
    Bundled(String),
    /// A picture file the user picked.
    File(String),
}

impl Default for Settings {
    fn default() -> Self {
        Self { show_hidden_chats: false, theme: ThemePref::default(), show_resource_bar: true, notifications: true, notify_mentions_only: false, message_layout: MessageLayout::default(), mic_device: None, speaker_device: None, camera_device: None, echo_cancellation: false, noise_suppression: false, speaker_volume: 100, mute_sound: true, share_resolution: ShareResolution::default(), share_frame_rate: ShareFrameRate::default(), zoom: 100, accent: Accent::default(), backdrop: Backdrop::default(), animations: false, call_window: true, call_window_bounds: None, camera_effects: CameraEffects::default() }
    }
}

impl Settings {
    pub fn audio_processing(&self) -> Processing {
        Processing { echo_cancellation: self.echo_cancellation, noise_suppression: self.noise_suppression }
    }

    /// The caps the share pipeline uses (the bitrate ceiling follows from them).
    pub fn share_quality(&self) -> Quality {
        let max_size = match self.share_resolution {
            ShareResolution::Auto | ShareResolution::P1080 => share::SIZE_1080P,
            ShareResolution::P1440 => share::SIZE_1440P,
            ShareResolution::Native => share::SIZE_4K,
        };
        let max_fps = match self.share_frame_rate {
            ShareFrameRate::Auto | ShareFrameRate::F30 => share::MAX_FPS,
            ShareFrameRate::F15 => 15,
            ShareFrameRate::F60 => 60,
        };
        Quality { max_size, max_fps }
    }

    /// Whether the caps go beyond what Teams itself sends (1080p, 30 fps).
    pub fn share_beyond_teams(&self) -> bool {
        let q = self.share_quality();
        q.max_size != share::SIZE_1080P || q.max_fps > share::MAX_FPS
    }
}

/// The largest encoded size when sharing (never upscaled).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum ShareResolution {
    /// Like Teams: at most 1920×1080.
    #[default]
    Auto,
    P1080,
    P1440,
    /// The source's own pixels, up to H.264's largest frame (4096×2304).
    Native,
}

impl ShareResolution {
    pub const ALL: [Self; 4] = [Self::Auto, Self::P1080, Self::P1440, Self::Native];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::P1080 => "1080p",
            Self::P1440 => "1440p",
            Self::Native => "4K / native",
        }
    }
}

/// The highest frame rate when sharing; content without motion still goes at 15 fps or less.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum ShareFrameRate {
    /// Like Teams: up to 30 fps, following the bandwidth and the content.
    #[default]
    Auto,
    F15,
    F30,
    F60,
}

impl ShareFrameRate {
    pub const ALL: [Self; 4] = [Self::Auto, Self::F15, Self::F30, Self::F60];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::F15 => "15 fps",
            Self::F30 => "30 fps",
            Self::F60 => "60 fps",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

/// The accent colour, as in System Settings › Appearance (a global: `theme::apply` reads it).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Accent {
    /// macOS's accent; Parley indigo when the Mac is on "Multicolor".
    #[default]
    System,
    Indigo,
    Blue,
    Purple,
    Pink,
    Red,
    Orange,
    Yellow,
    Green,
    Graphite,
}

impl gpui::Global for Accent {}

impl Accent {
    pub const ALL: [Self; 10] = [Self::System, Self::Indigo, Self::Blue, Self::Purple, Self::Pink, Self::Red, Self::Orange, Self::Yellow, Self::Green, Self::Graphite];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Indigo => "Parley indigo",
            Self::Blue => "Blue",
            Self::Purple => "Purple",
            Self::Pink => "Pink",
            Self::Red => "Red",
            Self::Orange => "Orange",
            Self::Yellow => "Yellow",
            Self::Green => "Green",
            Self::Graphite => "Graphite",
        }
    }
}

/// The window chrome's backdrop (sidebar, toolbar, list pane); content stays neutral. A global.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Backdrop {
    #[default]
    Plain,
    /// A faint wash of the accent over the chrome.
    Tinted,
    /// A soft accent gradient down the sidebar and across the toolbar.
    Gradient,
}

impl gpui::Global for Backdrop {}

impl Backdrop {
    pub const ALL: [Self; 3] = [Self::Plain, Self::Tinted, Self::Gradient];
}

/// How chat messages are laid out (channel threads are always cards).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum MessageLayout {
    /// Like Teams: everyone left-aligned, no bubbles.
    Teams,
    /// Ours right-aligned, everyone in bubbles (Messages); the Mac look's default.
    #[default]
    Bubbles,
}

/// Settings › Animations, for views without the settings (`Animations::on`); macOS Reduce Motion
/// still wins where it applies.
#[derive(Debug, Clone, Copy, Default)]
pub struct Animations(pub bool);

impl gpui::Global for Animations {}

impl Animations {
    pub fn on(cx: &gpui::App) -> bool {
        cx.try_global::<Self>().is_some_and(|a| a.0)
    }
}

impl gpui::Global for MessageLayout {}

impl MessageLayout {
    /// Makes `layout` the one conversations use. `PARLEY_DEBUG_LAYOUT=teams|bubbles`
    /// overrides it (screenshots, without touching saved settings).
    pub fn apply(self, cx: &mut gpui::App) {
        let layout = match std::env::var("PARLEY_DEBUG_LAYOUT").as_deref() {
            Ok("teams") => Self::Teams,
            Ok("bubbles") => Self::Bubbles,
            _ => self,
        };
        cx.set_global(layout);
    }

    pub fn current(cx: &gpui::App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_caps() {
        let mut s = Settings::default();
        // Auto is Teams' own 1080p30 and its 2.4 Mbit/s ceiling.
        assert_eq!(s.share_quality(), Quality::default());
        assert_eq!(share::ceiling(s.share_quality().max_size, s.share_quality().max_fps), share::MAX_BITRATE);
        assert!(!s.share_beyond_teams());
        s.share_frame_rate = ShareFrameRate::F15;
        assert_eq!(s.share_quality().max_fps, 15);
        assert!(!s.share_beyond_teams());
        s.share_resolution = ShareResolution::P1440;
        s.share_frame_rate = ShareFrameRate::F60;
        assert_eq!(s.share_quality(), Quality { max_size: (2560, 1440), max_fps: 60 });
        assert!(s.share_beyond_teams());
        s.share_resolution = ShareResolution::Native;
        assert_eq!(s.share_quality().max_size, (4096, 2304));
        // Settings saved before these existed load with the defaults.
        let old: Settings = serde_json::from_str(r#"{"mic_device":null}"#).unwrap();
        assert_eq!((old.share_resolution, old.share_frame_rate), (ShareResolution::Auto, ShareFrameRate::Auto));
    }

    #[test]
    fn audio_processing_is_opt_in_and_saved() {
        // Off by default, and for settings saved before the toggles existed.
        assert_eq!(Settings::default().audio_processing(), Processing::default());
        let old: Settings = serde_json::from_str(r#"{"mic_device":null}"#).unwrap();
        assert_eq!(old.audio_processing(), Processing::default());
        let mut s = Settings { echo_cancellation: true, ..Settings::default() };
        assert_eq!(s.audio_processing(), Processing { echo_cancellation: true, noise_suppression: false });
        s.noise_suppression = true;
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.audio_processing(), Processing { echo_cancellation: true, noise_suppression: true });
    }

    #[test]
    fn camera_effects_are_off_and_mirrored_by_default() {
        let old: Settings = serde_json::from_str(r#"{"mic_device":null}"#).unwrap();
        assert_eq!(old.camera_effects, CameraEffects::default());
        let fx = CameraEffects::default();
        assert!(fx.mirror && !fx.brightness && !fx.soft_focus && fx.background == CameraBackground::None);
        let s = Settings { camera_effects: CameraEffects { soft_focus: true, background: CameraBackground::File("/tmp/a.jpg".into()), ..fx }, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.camera_effects, s.camera_effects);
    }

    #[test]
    fn call_window_is_the_default() {
        assert!(Settings::default().call_window);
        // Settings saved before the option existed pop calls out too.
        let old: Settings = serde_json::from_str(r#"{"mic_device":null}"#).unwrap();
        assert!(old.call_window && old.call_window_bounds.is_none());
        let off: Settings = serde_json::from_str(r#"{"call_window":false,"call_window_bounds":[10,20,1100,720]}"#).unwrap();
        assert_eq!((off.call_window, off.call_window_bounds), (false, Some([10., 20., 1100., 720.])));
    }
}
