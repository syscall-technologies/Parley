//! The call screen's stage as a view of its own (docs/calling.md §16): the gallery or the share
//! with its camera strip, and our floating self view. Decoded frames and our camera's preview
//! notify only this view; the rest of the call screen is cached (`call::Part`), so a frame
//! redraws the tiles, not the top bar and the participants list.

use crate::theme::{SPACE_HALF, SPACE_2};
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{AnyElement, Context, ObjectFit, WeakEntity, Window, canvas, div, prelude::*, px, rgb};
use gpui_component::Sizable as _;
use teams_core::video::Want;

use crate::backend::Backend;
use crate::call::CallView;
use crate::self_view::SelfView;
use crate::video_tile::{self, GAP, Layout, PAD, Person, Rect, STRIP_H};

const MUTED_TEXT: u32 = 0xadadad;
const INITIALS_BG: u32 = 0x464775;
const INITIALS_TEXT: u32 = 0xe8e9fc;

/// "Test call bot" → "TC": the first letters of the first two words.
fn initials(name: &str) -> String {
    crate::avatar::initials_name(name).split_whitespace().take(2).filter_map(|w| w.chars().next()).flat_map(char::to_uppercase).collect()
}

pub struct VideoStage {
    call: WeakEntity<CallView>,
    backend: Arc<Backend>,
    video: Arc<teams_media::video::VideoFrames>,
    /// The latest decoded frame per receive line.
    frames: HashMap<String, teams_media::video::Slot>,
    /// New decoded frames wait for the next tick.
    pending: bool,
    pub self_view: SelfView,
    /// The stage's size as last drawn; `None` until the first frame.
    size: Option<(f32, f32)>,
    /// What we last asked the call to show, and the lines we decode for it.
    shown: Option<(Vec<Want>, Option<Want>)>,
    decoding: Vec<String>,
}

impl VideoStage {
    pub fn new(call: WeakEntity<CallView>, backend: Arc<Backend>, video: Arc<teams_media::video::VideoFrames>, preview: teams_media::camera::PreviewSlot, cx: &mut Context<Self>) -> Self {
        // One redraw per tick at most, for the decoded frames and our camera's preview together
        // (the preview slot stays empty while the camera is off): unsynchronised 30 fps
        // sources each redrawing doubled the window's draws.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(teams_media::camera::PREVIEW_EVERY).await;
                let show = |stage: &mut Self, cx: &mut Context<Self>| {
                    let frames = std::mem::take(&mut stage.pending);
                    if frames {
                        stage.frames = stage.video.take();
                    }
                    if stage.self_view.refresh(&preview, cx) || frames {
                        cx.notify();
                    }
                };
                if this.update(cx, show).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { call, backend, video, frames: HashMap::new(), pending: false, self_view: SelfView::default(), size: None, shown: None, decoding: Vec::new() }
    }

    /// New decoded frames (`CallUpdate::Frames`): only the stage redraws, on its next tick.
    pub fn frames(&mut self, _cx: &mut Context<Self>) {
        self.pending = true;
    }

    /// Back to the app: stop decoding until the call screen shows again.
    pub fn hide(&mut self) {
        self.video.set_visible([]);
        self.decoding.clear();
        self.frames.clear();
    }

    /// Subscribes to what this layout shows, and decodes only those lines (a hidden call
    /// screen decodes nothing).
    fn show(&mut self, call: &CallView, cameras: Vec<Want>, share: Option<Want>) {
        let wanted = (cameras, share);
        if self.shown.as_ref() != Some(&wanted) {
            call.handle.show_video(wanted.0.clone(), wanted.1);
            self.shown = Some(wanted.clone());
        }
        let sources = wanted.0.iter().map(|w| w.source).chain(wanted.1.map(|w| w.source));
        let mut mids: Vec<String> = sources.filter_map(|s| call.lines.get(&s).cloned()).collect();
        mids.sort();
        if mids != self.decoding {
            self.video.set_visible(mids.clone());
            self.decoding = mids;
        }
    }

    /// The decoded picture of `source`, when its line has one.
    fn frame(&self, lines: &HashMap<u32, String>, source: Option<u32>) -> Option<video_tile::Frame> {
        // A line handed to another source (a new presenter on mid 11) still holds the previous
        // sender's last picture until the new one's first frame: the CSRC tells them apart.
        let slot = self.frames.get(lines.get(&source?)?).filter(|s| s.csrc.is_none_or(|c| Some(c) == source))?;
        #[cfg(target_os = "macos")]
        return Some(slot.frame.clone());
        #[cfg(not(target_os = "macos"))]
        {
            let _ = slot;
            None
        }
    }

    /// A tile at `rect`: the camera (ours from the capture, already mirrored) or the avatar.
    fn tile(&self, call: &CallView, camera_on: bool, ix: usize, rect: Rect, person: &Person) -> AnyElement {
        let lines = &call.lines;
        let size = (rect.2, rect.3);
        // Teams' tiles: the photo in a circle of about a third of the tile's height.
        let avatar_size = (size.1 * 0.38).clamp(32., 200.);
        let avatar = match self.backend.avatar(&person.mri, &person.name) {
            Some(image) => gpui_component::avatar::Avatar::new().src(gpui::ImageSource::Image(image)).with_size(gpui_component::Size::Size(px(avatar_size))).into_any_element(),
            // The initials in the stage's own dark colours (the themed fallback is pale in light theme).
            None => div()
                .size(px(avatar_size))
                .rounded_full()
                .bg(rgb(INITIALS_BG))
                .text_color(rgb(INITIALS_TEXT))
                .text_size(px(avatar_size * 0.36))
                .flex()
                .items_center()
                .justify_center()
                .child(initials(&person.name))
                .into_any_element(),
        };
        let picture = if person.me { self.self_view.frame().filter(|_| camera_on) } else { self.frame(lines, person.camera) };
        div()
            .absolute()
            .left(px(rect.0))
            .top(px(rect.1))
            .child(video_tile::tile(("call-tile", ix), size, person, picture, avatar))
            .child(call.tile_overlay(person, size))
            .into_any_element()
    }
}

impl Render for VideoStage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Measures the stage: a new size (first frame, window resize) lays it out again.
        let this = cx.weak_entity();
        let measure = canvas(
            move |bounds, window, cx| {
                let size = Some((video_tile::f(bounds.size.width), video_tile::f(bounds.size.height)));
                window.defer(cx, move |_, cx| {
                    let _ = this.update(cx, |stage, cx| {
                        if stage.size != size {
                            stage.size = size;
                            cx.notify();
                        }
                    });
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let stage = div().id("call-stage").relative().flex_1().min_w_0().min_h_0().overflow_hidden().child(measure);
        let (Some((w, h)), Some(call)) = (self.size, self.call.upgrade()) else { return stage };
        let call = call.read(cx);
        let people = call.people();
        let share = call.remote_share(&people);
        let (lines, camera_on) = (call.lines.clone(), call.camera_on());
        // 1:1: the other person on the stage and our own camera floating in the corner (Teams);
        // alone, or with more people, ours is a tile like the others, first.
        let floating = people.iter().find(|p| p.me).filter(|_| people.len() == 2).cloned();
        let tiles: Vec<Person> = people.iter().filter(|p| floating.is_none() || !p.me).cloned().collect();
        let (iw, ih) = ((w - 2. * PAD).max(1.), (h - 2. * PAD).max(1.));
        let layout = video_tile::layout(tiles.len(), share.is_some(), iw, (ih - if share.is_some() { STRIP_H } else { 0. }).max(1.));
        let (cameras, share_want) = video_tile::wants(&tiles, share.as_ref().map(|s| s.1), &layout);
        self.show(call, cameras, share_want);
        let shown = video_tile::shown(&tiles, &layout);
        let stage = match layout {
            Layout::Gallery { cols, tile, .. } => {
                let rects = video_tile::gallery_rects(shown.len(), cols, tile, iw, ih);
                let floating = floating.map(|me| self.tile(call, camera_on, usize::MAX, video_tile::self_rect(w, h), &me));
                stage
                    .children(shown.iter().zip(rects).enumerate().map(|(ix, (p, r))| self.tile(call, camera_on, ix, (r.0 + PAD, r.1 + PAD, r.2, r.3), p)))
                    .children(floating)
            }
            Layout::Share { tile, .. } => {
                let (name, source) = share.unwrap_or_default();
                let picture = self.frame(&lines, Some(source));
                let share_h = (ih - STRIP_H).max(1.);
                let strip_w = shown.len() as f32 * (tile.0 + GAP) - GAP;
                let (strip_x, strip_y) = (PAD + ((iw - strip_w) / 2.).max(0.), PAD + share_h + GAP);
                let floating = floating.map(|me| self.tile(call, camera_on, usize::MAX, video_tile::self_rect(w, PAD + share_h + PAD), &me));
                stage
                    .child(
                        div()
                            .id("call-share-stage")
                            .absolute()
                            .left(px(PAD))
                            .top(px(PAD))
                            .w(px(iw))
                            .h(px(share_h))
                            .rounded(px(8.))
                            .overflow_hidden()
                            .bg(gpui::black())
                            .flex()
                            .items_center()
                            .justify_center()
                            .map(|d| match picture {
                                // Fitted at its aspect ratio.
                                Some(f) => d.child(video_tile::picture(f, ObjectFit::Contain)),
                                None => d.text_sm().text_color(rgb(MUTED_TEXT)).child(format!("Loading {name}'s screen…")),
                            })
                            .child(
                                div()
                                    .absolute()
                                    .left_2()
                                    .top_2()
                                    .px(SPACE_2)
                                    .py(SPACE_HALF)
                                    .rounded(px(4.))
                                    .bg(gpui::black().opacity(0.6))
                                    .text_xs()
                                    .child(format!("{name} is presenting")),
                            ),
                    )
                    .children(shown.iter().enumerate().map(|(ix, p)| self.tile(call, camera_on, ix, (strip_x + ix as f32 * (tile.0 + GAP), strip_y, tile.0, tile.1), p)))
                    .children(floating)
            }
        };
        stage
    }
}
