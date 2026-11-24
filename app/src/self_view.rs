//! Our camera in the call screen: the Camera button's on/off state and the self-preview tile,
//! drawn from the captured frames (mirrored, like Teams), not from the network.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui::App;
use teams_media::camera::PreviewSlot;
use teams_media::effects::{self, Background, Effects, Rgb};

use crate::settings::{CameraBackground, CameraEffects};
use crate::video_tile::Frame;

/// The bundled backgrounds (our own drawings, `tools/segmodel/backgrounds.py`): name, label, JPEG.
pub const BACKGROUNDS: [(&str, &str, &[u8]); 3] = [
    ("dusk", "Dusk", include_bytes!("../assets/backgrounds/dusk.jpg")),
    ("studio", "Studio", include_bytes!("../assets/backgrounds/studio.jpg")),
    ("forest", "Forest", include_bytes!("../assets/backgrounds/forest.jpg")),
];

/// The last decoded background picture, by what it was decoded from.
static PICTURE: Mutex<Option<(CameraBackground, Arc<Rgb>)>> = Mutex::new(None);
/// Counts [`apply_effects`] calls, so a slow decode never overrides a newer choice.
static APPLIED: AtomicU64 = AtomicU64::new(0);

/// Hands the camera settings to the capture (live, any running camera). A background picture
/// is decoded off the UI thread first; until then the frames go without a background.
pub fn apply_effects(fx: &CameraEffects) {
    let n = APPLIED.fetch_add(1, Ordering::SeqCst) + 1;
    let base = Effects { mirror: fx.mirror, brightness: fx.brightness, soft_focus: if fx.soft_focus { fx.soft_focus_strength.clamp(1, 100) } else { 0 }, background: Background::None };
    let background = match &fx.background {
        CameraBackground::None => Background::None,
        CameraBackground::Blur => Background::Blur,
        picture => match PICTURE.lock().unwrap().as_ref().filter(|(b, _)| b == picture) {
            Some((_, rgb)) => Background::Image(rgb.clone()),
            None => {
                effects::set(base.clone());
                let picture = picture.clone();
                std::thread::spawn(move || {
                    let Some(rgb) = decode(&picture) else { return };
                    *PICTURE.lock().unwrap() = Some((picture, rgb.clone()));
                    if APPLIED.load(Ordering::SeqCst) == n {
                        effects::set(Effects { background: Background::Image(rgb), ..base });
                    }
                });
                return;
            }
        },
    };
    effects::set(Effects { background, ..base });
}

/// `PARLEY_DEBUG_CAMERA_FX=brightness,soft:60,blur|image:dusk|image:<path>,nomirror` replaces the
/// saved camera effects without saving (private instances, screenshots).
pub fn debug_effects() -> Option<CameraEffects> {
    let spec = std::env::var("PARLEY_DEBUG_CAMERA_FX").ok()?;
    let mut fx = CameraEffects::default();
    for item in spec.split(',').map(str::trim) {
        match item.split_once(':') {
            None if item == "brightness" => fx.brightness = true,
            None if item == "blur" => fx.background = CameraBackground::Blur,
            None if item == "nomirror" => fx.mirror = false,
            Some(("soft", n)) => (fx.soft_focus, fx.soft_focus_strength) = (true, n.parse().unwrap_or(50)),
            Some(("image", name)) if BACKGROUNDS.iter().any(|b| b.0 == name) => fx.background = CameraBackground::Bundled(name.into()),
            Some(("image", path)) => fx.background = CameraBackground::File(path.into()),
            _ => log::warn!("PARLEY_DEBUG_CAMERA_FX: {item}?"),
        }
    }
    Some(fx)
}

/// The Background choices: none, blur, ours, and the picked picture if there is one.
pub fn background_choices(current: &CameraBackground) -> Vec<(CameraBackground, String)> {
    let mut list = vec![(CameraBackground::None, "None".to_string()), (CameraBackground::Blur, "Blur".to_string())];
    list.extend(BACKGROUNDS.iter().map(|b| (CameraBackground::Bundled(b.0.to_string()), b.1.to_string())));
    if let CameraBackground::File(path) = current {
        let name = std::path::Path::new(path).file_name().map_or(path.clone(), |n| n.to_string_lossy().into_owned());
        list.push((current.clone(), name));
    }
    list
}

/// The open panel for a background picture; `set` gets the choice.
pub fn pick_picture<V: 'static>(cx: &mut gpui::Context<V>, set: fn(&mut V, CameraBackground, &mut gpui::Context<V>)) {
    let picked = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Use as background".into()) });
    cx.spawn(async move |this, cx| {
        if let Ok(Ok(Some(paths))) = picked.await
            && let Some(path) = paths.into_iter().next()
        {
            let _ = this.update(cx, |view, cx| set(view, CameraBackground::File(path.to_string_lossy().into_owned()), cx));
        }
    })
    .detach();
}

/// A bundled or picked picture as RGB, at most 1920×1080 (the capture's largest).
fn decode(picture: &CameraBackground) -> Option<Arc<Rgb>> {
    let decoded = match picture {
        CameraBackground::Bundled(name) => BACKGROUNDS.iter().find(|b| b.0 == name).map(|b| image::load_from_memory(b.2)),
        CameraBackground::File(path) => Some(image::open(path)),
        _ => None,
    }?;
    match decoded {
        Ok(img) => {
            let img = if img.width() > 1920 || img.height() > 1080 { img.resize(1920, 1920, image::imageops::FilterType::Triangle) } else { img }.into_rgb8();
            Some(Arc::new(Rgb { width: img.width(), height: img.height(), pixels: img.into_raw() }))
        }
        Err(e) => {
            log::warn!("camera background {picture:?}: {e}");
            None
        }
    }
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
        let fx = CameraEffects { brightness: true, soft_focus: true, soft_focus_strength: 30, mirror: false, background: CameraBackground::Blur };
        apply_effects(&fx);
        assert_eq!(*effects::current(), Effects { mirror: false, brightness: true, soft_focus: 30, background: Background::Blur });
        assert!(decode(&CameraBackground::Bundled("dusk".into())).is_some_and(|p| (p.width, p.height) == (1280, 720)));
        assert!(BACKGROUNDS.iter().all(|b| image::load_from_memory(b.2).is_ok()));
        assert!(decode(&CameraBackground::File("/nonexistent.jpg".into())).is_none());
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
