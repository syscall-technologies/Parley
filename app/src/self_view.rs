//! Our camera in the call screen: the Camera button's on/off state and the self-preview tile,
//! drawn from the captured frames (mirrored, like Teams), not from the network.

use std::sync::Arc;

use gpui::{App, RenderImage};
use teams_media::camera::{Preview, PreviewSlot};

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

/// The newest preview frame as a gpui image. Each frame is a new `RenderImage`, so the last one
/// is dropped from the GPU atlas by hand (gpui keeps raw images there until told: 230 KB per
/// frame, 15 frames a second).
#[derive(Default)]
pub struct SelfView {
    image: Option<Arc<RenderImage>>,
    serial: u64,
}

impl SelfView {
    /// Takes a new frame from `slot`; true if the picture changed.
    pub fn refresh(&mut self, slot: &PreviewSlot, cx: &mut App) -> bool {
        let Some(p) = slot.lock().unwrap().take() else { return false };
        if p.serial == self.serial {
            return false;
        }
        self.serial = p.serial;
        let Some(image) = render_image(p) else { return false };
        if let Some(old) = self.image.replace(image) {
            cx.drop_image(old, None);
        }
        true
    }

    pub fn image(&self) -> Option<Arc<RenderImage>> {
        self.image.clone()
    }

    /// Camera off or call over: the picture goes, and out of the atlas.
    pub fn clear(&mut self, cx: &mut App) {
        if let Some(old) = self.image.take() {
            cx.drop_image(old, None);
        }
    }
}

/// gpui's `RenderImage` holds BGRA, which is what the preview is.
fn render_image(p: Preview) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(p.width, p.height, p.bgra)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn preview_frames_replace_each_other_in_the_atlas() {
        let mut app = gpui::TestAppContext::single();
        let slot = PreviewSlot::default();
        let mut view = SelfView::default();
        let frame = |serial| Preview { width: 4, height: 2, bgra: vec![0x80; 32], serial };
        *slot.lock().unwrap() = Some(frame(1));
        assert!(app.update(|cx| view.refresh(&slot, cx)));
        let first = view.image().unwrap();
        // Nothing new: no change.
        assert!(!app.update(|cx| view.refresh(&slot, cx)));
        *slot.lock().unwrap() = Some(frame(2));
        assert!(app.update(|cx| view.refresh(&slot, cx)));
        assert!(!Arc::ptr_eq(&first, &view.image().unwrap()));
        app.update(|cx| view.clear(cx));
        assert!(view.image().is_none());
    }
}
