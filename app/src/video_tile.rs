//! Video in the call screen (docs/calling.md §16): the layout (a gallery of tiles, or a
//! share on the main stage with the cameras in a strip), what to subscribe to for it, and a
//! tile that draws a decoded frame (zero-copy `surface()`) or the participant's avatar.

use gpui::{AnyElement, Hsla, ObjectFit, Pixels, div, prelude::*, px, rgb};
use gpui_component::{Icon, Sizable as _};
use teams_core::video::{FS_1080P, FS_180P, Want, camera_fs};

/// Tiles are 16:9.
const ASPECT: f32 = 16. / 9.;
pub const GAP: f32 = 12.;
/// The camera strip under a share.
pub const STRIP_H: f32 = 132.;

/// Someone on the stage: a participant, or our own other device.
#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    pub mri: String,
    pub name: String,
    pub muted: bool,
    pub talking: bool,
    /// Their camera's `sourceId` while it is on.
    pub camera: Option<u32>,
    pub me: bool,
}

/// How the stage is cut.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Layout {
    /// `cols` × `rows` tiles of `tile` (w, h).
    Gallery { cols: usize, rows: usize, tile: (f32, f32) },
    /// The share fills the stage above a strip of `strip` tiles of `tile`.
    Share { strip: usize, tile: (f32, f32) },
}

/// The gallery grid with the biggest 16:9 tiles for `n` people in `w` × `h`, or the share
/// stage with as many strip tiles as fit across.
pub fn layout(n: usize, share: bool, w: f32, h: f32) -> Layout {
    if share {
        let tile_h = STRIP_H - GAP;
        let tile_w = tile_h * ASPECT;
        let strip = (((w + GAP) / (tile_w + GAP)).floor() as usize).clamp(1, n.max(1));
        return Layout::Share { strip: strip.min(n), tile: (tile_w, tile_h) };
    }
    let n = n.max(1);
    let mut best = Layout::Gallery { cols: 1, rows: n, tile: (0., 0.) };
    let mut best_area = 0.;
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let cell_w = (w - GAP * (cols - 1) as f32) / cols as f32;
        let cell_h = (h - GAP * (rows - 1) as f32) / rows as f32;
        if cell_w <= 0. || cell_h <= 0. {
            continue;
        }
        // The largest 16:9 tile inside the cell.
        let tile = if cell_w / cell_h > ASPECT { (cell_h * ASPECT, cell_h) } else { (cell_w, cell_w / ASPECT) };
        if tile.0 * tile.1 > best_area {
            best_area = tile.0 * tile.1;
            best = Layout::Gallery { cols, rows, tile };
        }
    }
    best
}

/// The people whose tile is on screen, in order: everyone in the gallery, the first `strip`
/// under a share.
pub fn shown<'a>(people: &'a [Person], layout: &Layout) -> &'a [Person] {
    match layout {
        Layout::Gallery { .. } => people,
        Layout::Share { strip, .. } => &people[..(*strip).min(people.len())],
    }
}

/// What to subscribe to for this layout: the cameras of the people shown (not ours: our
/// camera is not received), sized for their tiles, and the share at up to 1080p.
pub fn wants(people: &[Person], share: Option<u32>, layout: &Layout) -> (Vec<Want>, Option<Want>) {
    let shown = shown(people, layout);
    let n = shown.iter().filter(|p| p.camera.is_some() && !p.me).count();
    let max_fs = match layout {
        Layout::Gallery { tile, .. } => camera_fs(n, tile.1),
        Layout::Share { .. } => FS_180P,
    };
    let cameras = shown.iter().filter(|p| !p.me).filter_map(|p| Some(Want { source: p.camera?, max_fs })).collect();
    (cameras, share.map(|source| Want { source, max_fs: FS_1080P }))
}

const TILE: u32 = 0x292929;
const TALKING: u32 = 0x7f85f5;

/// One tile: the picture (cropped to fill) or the avatar, the name, mute and the talking ring.
pub fn tile(id: (&'static str, usize), size: (f32, f32), person: &Person, frame: Option<Frame>, avatar: AnyElement) -> AnyElement {
    let ring = if person.talking { Hsla::from(rgb(TALKING)) } else { Hsla::from(rgb(TILE)) };
    div()
        .id(id)
        .relative()
        .flex_none()
        .w(px(size.0))
        .h(px(size.1))
        .rounded(px(8.))
        .overflow_hidden()
        .bg(rgb(TILE))
        .flex()
        .items_center()
        .justify_center()
        .map(|d| match frame {
            Some(f) => d.child(picture(f, ObjectFit::Cover)),
            None => d.child(avatar),
        })
        // The ring over the picture.
        .child(div().absolute().inset_0().rounded(px(8.)).border_2().border_color(ring))
        .child(
            div()
                .absolute()
                .left_2()
                .bottom_2()
                .max_w(px(size.0 - 16.))
                .px_2()
                .py_0p5()
                .rounded(px(4.))
                .bg(gpui::black().opacity(0.6))
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .when(person.muted, |d| d.child(Icon::empty().path("icons/mic-off.svg").small()))
                .child(div().truncate().child(person.name.clone())),
        )
        .into_any_element()
}

/// A decoded frame, drawn by the GPU straight from its IOSurface.
#[cfg(target_os = "macos")]
pub type Frame = teams_media::decode::Frame;
#[cfg(not(target_os = "macos"))]
pub type Frame = ();

#[cfg(target_os = "macos")]
pub fn picture(frame: Frame, fit: ObjectFit) -> AnyElement {
    gpui::surface(frame.0).object_fit(fit).absolute().inset_0().into_any_element()
}

#[cfg(not(target_os = "macos"))]
pub fn picture(_: Frame, _: ObjectFit) -> AnyElement {
    div().into_any_element()
}

/// Pixels to f32, for the layout maths.
pub fn f(p: Pixels) -> f32 {
    f32::from(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str, camera: Option<u32>, me: bool) -> Person {
        Person { mri: name.into(), name: name.into(), muted: false, talking: false, camera, me }
    }

    #[test]
    fn gallery_picks_the_biggest_tiles() {
        // One person: one tile, as big as 16:9 allows.
        assert_eq!(layout(1, false, 1600., 900.), Layout::Gallery { cols: 1, rows: 1, tile: (1600., 900.) });
        // Two on a wide stage: side by side.
        let Layout::Gallery { cols, rows, .. } = layout(2, false, 1600., 600.) else { panic!() };
        assert_eq!((cols, rows), (2, 1));
        // Two on a tall stage: stacked.
        let Layout::Gallery { cols, rows, .. } = layout(2, false, 600., 1000.) else { panic!() };
        assert_eq!((cols, rows), (1, 2));
        // Five on 16:9: 3 × 2.
        let Layout::Gallery { cols, rows, tile } = layout(5, false, 1600., 900.) else { panic!() };
        assert_eq!((cols, rows), (3, 2));
        assert!(tile.0 * 3. + GAP * 2. <= 1600.01 && tile.1 * 2. + GAP <= 900.01);
        assert!((tile.0 / tile.1 - ASPECT).abs() < 0.001);
    }

    #[test]
    fn share_puts_cameras_in_a_strip() {
        let Layout::Share { strip, tile } = layout(10, true, 1000., 700.) else { panic!() };
        assert_eq!(tile.1, STRIP_H - GAP);
        assert_eq!(strip, 4, "four 213 px tiles fit across 1000 px");
        assert_eq!(layout(2, true, 1000., 700.), Layout::Share { strip: 2, tile });
    }

    #[test]
    fn wants_follow_the_layout() {
        let people = vec![person("me", None, true), person("a", Some(1002), false), person("b", None, false), person("c", Some(3002), false)];
        let l = layout(people.len(), false, 1600., 900.);
        let (cams, share) = wants(&people, None, &l);
        assert_eq!(cams.iter().map(|w| w.source).collect::<Vec<_>>(), vec![1002, 3002]);
        assert_eq!(cams[0].max_fs, teams_core::video::FS_720P, "two cameras on 2×2 tiles of 794×446");
        assert_eq!(share, None);
        // A share: the share at 1080p, only the strip's cameras, small.
        let l = layout(people.len(), true, 700., 700.);
        let Layout::Share { strip, .. } = l else { panic!() };
        assert_eq!(strip, 3);
        let (cams, share) = wants(&people, Some(212), &l);
        assert_eq!(cams, vec![Want { source: 1002, max_fs: FS_180P }]);
        assert_eq!(share, Some(Want { source: 212, max_fs: FS_1080P }));
        // Our own camera is never subscribed.
        let mine = vec![person("me", Some(202), true)];
        assert!(wants(&mine, None, &layout(1, false, 800., 600.)).0.is_empty());
    }
}
