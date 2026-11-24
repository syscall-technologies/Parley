//! Our camera in the call screen: the Camera button's on/off state and the self-preview tile,
//! drawn from the captured frames (mirrored, like Teams), not from the network.

use gpui::App;
use teams_media::camera::PreviewSlot;
use teams_media::effects::{self, Effects};

use crate::settings::CameraEffects;
use crate::video_tile::Frame;

/// Hands the camera settings to the capture (live, any running camera).
pub fn apply_effects(fx: &CameraEffects) {
    effects::set(Effects { mirror: fx.mirror, brightness: fx.brightness, soft_focus: if fx.soft_focus { fx.soft_focus_strength.clamp(1, 100) } else { 0 } });
}

/// `PARLEY_DEBUG_CAMERA_FX=brightness,soft:60,nomirror` replaces the
/// saved camera effects without saving (private instances, screenshots).
pub fn debug_effects() -> Option<CameraEffects> {
    let spec = std::env::var("PARLEY_DEBUG_CAMERA_FX").ok()?;
    let mut fx = CameraEffects::default();
    for item in spec.split(',').map(str::trim) {
        match item.split_once(':') {
            None if item == "brightness" => fx.brightness = true,
            None if item == "nomirror" => fx.mirror = false,
            Some(("soft", n)) => (fx.soft_focus, fx.soft_focus_strength) = (true, n.parse().unwrap_or(50)),
            _ => log::warn!("PARLEY_DEBUG_CAMERA_FX: {item}?"),
        }
    }
    Some(fx)
}

/// The Camera button. A press while it starts is ignored, so on/off requests never overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CameraState {
    #[default]
    Off,
    /// Asked for; the device and the server have not confirmed yet.
    Starting,
    On,
}

impl CameraState {
    /// A press: the new state and the request to send (`Some(on)`), if any.
    pub fn press(self) -> (Self, Option<bool>) {
        match self {
            CameraState::Off => (CameraState::Starting, Some(true)),
            CameraState::Starting => (CameraState::Starting, None),
            // Off at once: the preview goes, the device stops behind it.
            CameraState::On => (CameraState::Off, Some(false)),
        }
    }

    /// The call says the camera is on or off (`CallUpdate::Camera`).
    pub fn confirmed(self, on: bool) -> Self {
        match (self, on) {
            (CameraState::Starting | CameraState::On, true) => CameraState::On,
            // Turned off while it was starting cannot happen (presses are ignored then).
            (CameraState::Off, true) => CameraState::Off,
            (_, false) => CameraState::Off,
        }
    }

    pub fn is_on(self) -> bool {
        self == CameraState::On
    }
}

/// The newest preview frame: the capture's full size, mirrored, in an IOSurface the call screen
/// draws like a received frame (`video_tile::picture`), so nothing is uploaded or converted.
#[derive(Default)]
pub struct SelfView {
    frame: Option<Frame>,
}

impl SelfView {
    /// Takes a new frame from `slot`; true if the picture changed.
    pub fn refresh(&mut self, slot: &PreviewSlot, _cx: &mut App) -> bool {
        let Some(frame) = slot.lock().unwrap().take() else { return false };
        self.frame = Some(frame);
        true
    }

    pub fn frame(&self) -> Option<Frame> {
        self.frame.clone()
    }

    /// Camera off or call over: the picture goes (its buffer back to the capture's pool).
    pub fn clear(&mut self, _cx: &mut App) {
        self.frame = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_follow_the_settings() {
        let fx = CameraEffects { brightness: true, soft_focus: true, soft_focus_strength: 30, mirror: false };
        apply_effects(&fx);
        assert_eq!(*effects::current(), Effects { mirror: false, brightness: true, soft_focus: 30 });
        apply_effects(&CameraEffects::default());
        assert!(!effects::current().any());
    }

    #[test]
    fn camera_button_states() {
        let s = CameraState::default();
        assert_eq!(s, CameraState::Off, "joining starts with the camera off");
        let (s, ask) = s.press();
        assert_eq!((s, ask), (CameraState::Starting, Some(true)));
        // Pressed again while it starts: nothing.
        assert_eq!(s.press(), (CameraState::Starting, None));
        let s = s.confirmed(true);
        assert!(s.is_on());
        let (s, ask) = s.press();
        assert_eq!((s, ask), (CameraState::Off, Some(false)));
        // The off confirmation, or a failure while starting.
        assert_eq!(s.confirmed(false), CameraState::Off);
        assert_eq!(CameraState::Starting.confirmed(false), CameraState::Off);
        // A late "on" after we already turned it off does not turn the button on.
        assert_eq!(CameraState::Off.confirmed(true), CameraState::Off);
        // Three cycles end where they began.
        let mut s = CameraState::Off;
        for _ in 0..3 {
            s = s.press().0.confirmed(true);
            assert!(s.is_on());
            s = s.press().0.confirmed(false);
        }
        assert_eq!(s, CameraState::Off);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn preview_frames_replace_each_other() {
        let app = gpui::TestAppContext::single();
        let slot = PreviewSlot::default();
        let mut view = SelfView::default();
        *slot.lock().unwrap() = Frame::blank(4, 2);
        assert!(app.update(|cx| view.refresh(&slot, cx)));
        assert!(slot.lock().unwrap().is_none(), "taken, so the capture makes the next one");
        let first = view.frame().unwrap();
        // Nothing new: no change.
        assert!(!app.update(|cx| view.refresh(&slot, cx)));
        *slot.lock().unwrap() = Frame::blank(4, 2);
        assert!(app.update(|cx| view.refresh(&slot, cx)));
        assert!(!std::ptr::eq(&*first.0, &*view.frame().unwrap().0));
        app.update(|cx| view.clear(cx));
        assert!(view.frame().is_none());
    }
}
