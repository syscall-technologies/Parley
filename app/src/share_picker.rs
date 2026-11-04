//! The "Share content" picker (M12): Screens and Windows with a live thumbnail each, like
//! Teams' share tray. Sources and thumbnails come from ScreenCaptureKit off the UI thread.

use std::sync::Arc;

use gpui::{AnyElement, Context, EventEmitter, FocusHandle, FontWeight, KeyDownEvent, RenderImage, SharedString, Window, div, img, prelude::*, px, rgb};
use gpui_component::{Icon, Sizable as _};
use teams_media::screen::{self, Source, SourceKind};

const PANEL: u32 = 0x1f1f1f;
const TILE: u32 = 0x292929;
const HOVER: u32 = 0x3d3d3d;
const TEXT: u32 = 0xffffff;
const MUTED_TEXT: u32 = 0xadadad;
const THUMB_W: f32 = 240.;
const THUMB_H: f32 = 135.;

/// The user picked what to share.
pub struct SharePicked(pub Source);

/// Escape, Cancel or a click outside.
pub struct ShareCancelled;

pub struct SharePicker {
    focus: FocusHandle,
    /// `None` while loading.
    sources: Option<Result<Vec<Source>, String>>,
    /// Same order as `sources`; empty until the thumbnails are in.
    thumbs: Vec<Option<Arc<RenderImage>>>,
}

impl EventEmitter<SharePicked> for SharePicker {}
impl EventEmitter<ShareCancelled> for SharePicker {}

impl SharePicker {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            let sources = cx
                .background_executor()
                .spawn(async { screen::sources().map(|s| s.into_iter().filter(|s| s.pid != std::process::id() as i32).collect::<Vec<_>>()) })
                .await;
            let list = sources.as_ref().ok().cloned().unwrap_or_default();
            if this.update(cx, |p, cx| {
                p.sources = Some(sources);
                cx.notify();
            })
            .is_err()
            {
                return;
            }
            let thumbs = cx.background_executor().spawn(async move { screen::thumbnails(&list, (THUMB_W * 2.) as u32) }).await;
            let thumbs = thumbs.into_iter().map(|t| t.and_then(render_image)).collect();
            let _ = this.update(cx, |p, cx| {
                p.thumbs = thumbs;
                cx.notify();
            });
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self { focus, sources: None, thumbs: Vec::new() }
    }

    fn tile(&self, ix: usize, source: &Source, cx: &mut Context<Self>) -> AnyElement {
        let thumb = self.thumbs.get(ix).cloned().flatten();
        let loading = self.thumbs.is_empty();
        let preview = div()
            .w(px(THUMB_W))
            .h(px(THUMB_H))
            .rounded(px(4.))
            .overflow_hidden()
            .bg(rgb(0x141414))
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(rgb(MUTED_TEXT))
            .map(|d| match thumb {
                Some(t) => d.child(img(t).size_full().object_fit(gpui::ObjectFit::Contain)),
                None if loading => d.child("Loading…"),
                None => d.child(Icon::empty().path(if source.kind == SourceKind::Display { "icons/monitor.svg" } else { "icons/app-window.svg" }).large()),
            });
        let label = div()
            .w(px(THUMB_W))
            .flex()
            .flex_col()
            .child(div().text_sm().truncate().child(source.title.clone()))
            .when(!source.app.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED_TEXT)).truncate().child(source.app.clone())));
        let picked = source.clone();
        div()
            .id(("share-source", ix))
            .p_2()
            .rounded(px(6.))
            .bg(rgb(TILE))
            .hover(|d| d.bg(rgb(HOVER)))
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap_2()
            .child(preview)
            .child(label)
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(SharePicked(picked.clone()))))
            .into_any_element()
    }

    fn section(&self, title: &'static str, kind: SourceKind, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sources = self.sources.as_ref()?.as_ref().ok()?;
        let tiles: Vec<AnyElement> = sources.iter().enumerate().filter(|(_, s)| s.kind == kind).map(|(ix, s)| self.tile(ix, s, cx)).collect();
        (!tiles.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().flex().flex_wrap().gap_3().children(tiles))
                .into_any_element()
        })
    }
}

/// gpui's `RenderImage` holds BGRA, which is what SCK gives us.
fn render_image(t: screen::Thumbnail) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(t.width, t.height, t.bgra)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

impl Render for SharePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let note: Option<SharedString> = match &self.sources {
            None => Some("Looking for screens and windows…".into()),
            Some(Err(e)) => Some(format!("Couldn't list screens and windows: {e}").into()),
            Some(Ok(_)) => None,
        };
        let panel = div()
            .id("share-panel")
            .occlude()
            .w(px(840.))
            .max_w_full()
            .max_h_full()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .bg(rgb(PANEL))
            .text_color(rgb(TEXT))
            .shadow_lg()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_3()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Share content"))
                    .child(
                        div()
                            .id("share-cancel")
                            .px_3()
                            .py_1()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_sm()
                            .hover(|d| d.bg(rgb(TILE)))
                            .child("Cancel")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ShareCancelled))),
                    ),
            )
            .child(
                div()
                    .id("share-sources")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_4()
                    .pb_4()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .children(note.map(|n| div().text_sm().text_color(rgb(MUTED_TEXT)).child(n)))
                    .children(self.section("Screens", SourceKind::Display, cx))
                    .children(self.section("Windows", SourceKind::Window, cx)),
            );
        div()
            .id("share-picker")
            .absolute()
            .inset_0()
            .p_8()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(0.6))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.emit(ShareCancelled);
                    cx.stop_propagation();
                }
            }))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ShareCancelled)))
            .child(panel)
    }
}
