//! Video in the call screen (docs/calling.md §16): the layout (a gallery of tiles, or a
//! share on the main stage with the cameras in a strip), what to subscribe to for it, and a
//! tile that draws a decoded frame (zero-copy `surface()`) or the participant's avatar.

use crate::theme::{SPACE_2};
use gpui::{AnyElement, Hsla, ObjectFit, Pixels, div, prelude::*, px, rgb};
use gpui_component::Icon;
use teams_core::video::{FS_1080P, FS_180P, Want, camera_fs};

/// Tiles are 16:9.
const ASPECT: f32 = 16. / 9.;
pub const GAP: f32 = 6.;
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

/// A place on the stage: x, y, w, h from its top left.
pub type Rect = (f32, f32, f32, f32);

/// The stage's padding.
pub const PAD: f32 = 8.;

/// The gallery for `n` people in `w` × `h`: the columns × rows that give the largest 16:9
/// tiles (Teams' grid fills the stage, e.g. 10 on a tall stage is 3 × 4, not 4 × 3), or the
/// share stage with as many strip tiles as fit across.
pub fn layout(n: usize, share: bool, w: f32, h: f32) -> Layout {
    if share {
        let tile_h = STRIP_H - GAP;
        let tile_w = tile_h * ASPECT;
        let strip = (((w + GAP) / (tile_w + GAP)).floor() as usize).clamp(1, n.max(1));
        return Layout::Share { strip: strip.min(n), tile: (tile_w, tile_h) };
    }
    let n = n.max(1);
    let fit = |cols: usize| {
        let rows = n.div_ceil(cols);
        let cell_w = ((w - GAP * (cols - 1) as f32) / cols as f32).max(0.);
        let cell_h = ((h - GAP * (rows - 1) as f32) / rows as f32).max(0.);
        let tile = if cell_w / cell_h.max(1.) > ASPECT { (cell_h * ASPECT, cell_h) } else { (cell_w, cell_w / ASPECT) };
        Layout::Gallery { cols, rows, tile }
    };
    let width = |l: &Layout| if let Layout::Gallery { tile, .. } = l { tile.0 } else { 0. };
    // The first (fewest columns) of the largest wins a tie.
    (1..=n).map(fit).fold(fit(1), |best, l| if width(&l) > width(&best) + 0.01 { l } else { best })
}

/// Where the gallery's `n` tiles go in `w` × `h`, in order: the grid centred, a short last row
/// centred too.
pub fn gallery_rects(n: usize, cols: usize, tile: (f32, f32), w: f32, h: f32) -> Vec<Rect> {
    let rows = n.div_ceil(cols.max(1));
    let top = ((h - rows as f32 * (tile.1 + GAP) + GAP) / 2.).max(0.);
    (0..n)
        .map(|i| {
            let (row, col) = (i / cols, i % cols);
            let in_row = (n - row * cols).min(cols);
            let left = ((w - in_row as f32 * (tile.0 + GAP) + GAP) / 2.).max(0.);
            (left + col as f32 * (tile.0 + GAP), top + row as f32 * (tile.1 + GAP), tile.0, tile.1)
        })
        .collect()
}

/// Our own camera, floating in the bottom right corner of `w` × `h` (Teams' self view).
pub fn self_rect(w: f32, h: f32) -> Rect {
    let tw = (w * 0.2).clamp(160., 280.).min(w - 2. * PAD).max(0.);
    let th = tw / ASPECT;
    (w - PAD - tw, h - PAD - th, tw, th)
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
                .h(px(28.))
                .px(SPACE_2)
                .rounded(px(4.))
                .bg(gpui::black().opacity(0.6))
                .flex()
                .items_center()
                .gap(SPACE_2)
                .text_size(px(14.))
                .child(div().truncate().child(person.name.clone()))
                .when(person.muted, |d| d.child(Icon::empty().path("icons/mic-off.svg").size(px(16.)).flex_none())),
        )
        .into_any_element()
}

/// A decoded frame: drawn by the GPU straight from its IOSurface (macOS), or uploaded from its
/// BGRA rows (Linux).
pub type Frame = teams_media::decode::Frame;

#[cfg(target_os = "macos")]
pub fn picture(frame: Frame, fit: ObjectFit) -> AnyElement {
    gpui::surface(frame.0).object_fit(fit).absolute().inset_0().into_any_element()
}

/// Each frame is a new image in gpui's atlas: the one it replaces (same stream) is dropped from
/// the atlas once the new one is drawn, or the textures would pile up at 30 per second. Painted
/// by hand: gpui's `img` gives itself the picture's aspect ratio, so at 100% width a share
/// overflowed the stage instead of fitting in it.
#[cfg(not(target_os = "macos"))]
pub fn picture(frame: Frame, fit: ObjectFit) -> AnyElement {
    let image = images::image_for(&frame);
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let fitted = fit.get_bounds(bounds, image.size(0));
            let _ = window.paint_image(bounds, fitted, Default::default(), image, 0, false);
            images::drop_replaced(window, cx);
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

#[cfg(not(target_os = "macos"))]
mod images {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::Arc;

    use gpui::RenderImage;

    use super::Frame;

    thread_local! {
        /// The image shown per stream (frame `source`), by its pixels' address; and the ones it replaced.
        static IMAGES: RefCell<(HashMap<u64, (usize, Arc<RenderImage>)>, Vec<Arc<RenderImage>>)> = RefCell::default();
    }

    pub fn image_for(frame: &Frame) -> Arc<RenderImage> {
        let key = Arc::as_ptr(&frame.bgra) as usize;
        IMAGES.with_borrow_mut(|(shown, replaced)| {
            if let Some((k, image)) = shown.get(&frame.source)
                && *k == key
            {
                return image.clone();
            }
            // shortcut: one copy of the pixels per new frame; upgrade to a texture upload API if gpui gets one.
            let pixels = image::RgbaImage::from_raw(frame.width, frame.height, frame.bgra.to_vec()).unwrap_or_default();
            let image = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
            if let Some((_, old)) = shown.insert(frame.source, (key, image.clone())) {
                replaced.push(old);
            }
            image
        })
    }

    pub fn drop_replaced(window: &mut gpui::Window, cx: &mut gpui::App) {
        for image in IMAGES.with_borrow_mut(|(_, replaced)| std::mem::take(replaced)) {
            cx.drop_image(image, Some(window));
        }
    }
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

    /// Every rect inside `w` × `h`, none overlapping, 16:9.
    fn assert_fits(rects: &[Rect], w: f32, h: f32) {
        for (i, r) in rects.iter().enumerate() {
            assert!(r.0 >= 0. && r.1 >= 0. && r.0 + r.2 <= w + 0.01 && r.1 + r.3 <= h + 0.01, "{r:?} outside {w}×{h}");
            assert!((r.2 / r.3 - ASPECT).abs() < 0.001, "{r:?} not 16:9");
            for q in &rects[i + 1..] {
                assert!(r.0 + r.2 <= q.0 + 0.01 || q.0 + q.2 <= r.0 + 0.01 || r.1 + r.3 <= q.1 + 0.01 || q.1 + q.3 <= r.1 + 0.01, "{r:?} overlaps {q:?}");
            }
        }
    }

    fn grid(n: usize, w: f32, h: f32) -> (usize, usize, Vec<Rect>) {
        let Layout::Gallery { cols, rows, tile } = layout(n, false, w, h) else { panic!() };
        let rects = gallery_rects(n, cols, tile, w, h);
        assert_fits(&rects, w, h);
        (cols, rows, rects)
    }

    #[test]
    fn gallery_is_teams_grid_and_fits_the_stage() {
        // One person: one tile, as big as 16:9 allows, centred.
        assert_eq!(layout(1, false, 1600., 900.), Layout::Gallery { cols: 1, rows: 1, tile: (1600., 900.) });
        let (_, _, r) = grid(1, 1300., 900.);
        assert_eq!(r, vec![(0., (900. - 1300. / ASPECT) / 2., 1300., 1300. / ASPECT)]);
        // Two: side by side on a wide stage, stacked on a squarish one where that is bigger
        // (and still inside the stage: the old grid ran over the header).
        let (cols, rows, r) = grid(2, 1600., 700.);
        assert_eq!((cols, rows), (2, 1));
        assert_eq!(r[0].1, r[1].1, "same row");
        assert_eq!(grid(2, 1270., 960.).0, 1);
        // Then 2 × 2, 3 × 3: 3 is 2 + 1 with the last one centred, 5 is 3 + 2.
        assert_eq!(grid(3, 1600., 900.).0, 2);
        let (_, _, r) = grid(3, 1600., 900.);
        assert!((r[2].0 + r[2].2 / 2. - 800.).abs() < 0.01, "last row centred");
        let shape = |n| {
            let (cols, rows, _) = grid(n, 1600., 900.);
            (cols, rows)
        };
        assert_eq!([shape(4), shape(5), shape(9), shape(10)], [(2, 2), (3, 2), (3, 3), (4, 3)]);
        // Boss's 10-person meeting with the chat open: 3 × 4 fills the tall stage (4 × 3 left a
        // band above and below), the last row's one tile centred.
        let (cols, rows, r) = grid(10, 1460., 1020.);
        assert_eq!((cols, rows), (3, 4));
        assert!(r[0].2 > 440., "tiles {} wide", r[0].2);
        assert!((r[9].0 + r[9].2 / 2. - 730.).abs() < 0.01, "last row centred");
        assert!(r[0].1 < 1., "no band above");
        // 6 on 16:9 is 3 × 2, 7 is 3 + 3 + 1.
        assert_eq!([shape(6), shape(7)], [(3, 2), (3, 3)]);
        // Never a smaller tile than the plain square grid.
        for n in 1..=16 {
            for (w, h) in [(1600., 900.), (1000., 1000.), (700., 1200.)] {
                let Layout::Gallery { tile, .. } = layout(n, false, w, h) else { panic!() };
                let cols = (n as f32).sqrt().ceil() as usize;
                let rows = n.div_ceil(cols);
                let sq = ((w - GAP * (cols - 1) as f32) / cols as f32).min((h - GAP * (rows - 1) as f32) / rows as f32 * ASPECT);
                assert!(tile.0 >= sq - 0.01, "{n} in {w}×{h}: {} < {sq}", tile.0);
            }
        }
        // Any window size, tiny and tall ones too (resize).
        for n in 1..=12 {
            for (w, h) in [(1600., 900.), (700., 1200.), (300., 200.), (1270., 960.), (2400., 500.)] {
                grid(n, w, h);
            }
        }
    }

    #[test]
    fn self_view_floats_in_the_corner() {
        let (w, h) = (1270., 960.);
        let r = self_rect(w, h);
        assert_fits(&[r], w, h);
        assert_eq!((r.0 + r.2, r.1 + r.3), (w - PAD, h - PAD), "bottom right, inside the padding");
        assert_eq!(r.2, 254., "a fifth of the stage's width");
        assert_eq!(self_rect(400., 300.).2, 160., "never smaller than 160");
        assert_eq!(self_rect(3000., 2000.).2, 280., "nor larger than 280");
        assert_fits(&[self_rect(150., 120.)], 150., 120.);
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
