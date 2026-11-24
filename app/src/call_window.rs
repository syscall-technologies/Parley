//! The call in a window of its own (Settings › Calls, on by default like Teams): the same
//! `CallView` under the call screen's dark title strip. The main window keeps the chats and shows
//! a call bar; closing this window leaves the call.

use gpui::{AnyWindowHandle, App, AppContext, Bounds, Context, Entity, IntoElement, Render, TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions, div, point, prelude::*, px, rgb, size};
use gpui_component::Root;

use crate::call::{CallView, STAGE};
use crate::shell::{Shell, title_strip};

/// About Teams' meeting window.
const DEFAULT_SIZE: (f32, f32) = (1100., 720.);

struct CallWindow {
    call: Entity<CallView>,
}

impl Render for CallWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.call.read(cx).title();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(STAGE))
            .text_color(gpui::white())
            .child(title_strip(title, cx).text_color(rgb(0xaeaeb2)))
            .child(div().flex_1().min_h_0().child(self.call.clone()))
    }
}

/// Opens the call's window, where it was last (`saved`), or centred.
pub fn open(call: Entity<CallView>, shell: WeakEntity<Shell>, saved: Option<[f32; 4]>, cx: &mut App) -> Option<AnyWindowHandle> {
    let bounds = match saved {
        Some([x, y, w, h]) => Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
        None => Bounds::centered(None, size(px(DEFAULT_SIZE.0), px(DEFAULT_SIZE.1)), cx),
    };
    let title = call.read(cx).title();
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // The main window's unified toolbar; the title names the window in the Window menu and Mission Control.
            titlebar: Some(TitlebarOptions { title: Some(title), appears_transparent: true, traffic_light_position: Some(point(px(crate::TRAFFIC_LIGHTS.x), px(crate::TRAFFIC_LIGHTS.y))) }),
            window_min_size: Some(size(px(640.), px(420.))),
            app_id: Some(crate::APP_ID.into()),
            ..Default::default()
        },
        |window, cx| {
            crate::platform::double_buffer(window);
            // Teams: closing the meeting window leaves the meeting.
            window.on_window_should_close(cx, move |window, cx| {
                let frame = window.window_bounds().get_bounds();
                if let Some(shell) = shell.upgrade() {
                    shell.update(cx, |shell, cx| shell.call_window_closed(frame, cx));
                }
                true
            });
            let view = cx.new(|cx| {
                // The in-call chat reads as read while this window is in front.
                cx.observe_window_activation(window, |this: &mut CallWindow, window, cx| {
                    let active = window.is_window_active();
                    log::debug!("call window active: {active}");
                    this.call.update(cx, |call, cx| call.set_window_active(active, cx));
                })
                .detach();
                CallWindow { call }
            });
            cx.new(|cx| Root::new(view, window, cx))
        },
    );
    let window = opened.ok()?;
    cx.activate(true);
    Some(window.into())
}

/// The frame to save for next time.
pub fn frame(bounds: Bounds<gpui::Pixels>) -> [f32; 4] {
    [bounds.origin.x.into(), bounds.origin.y.into(), bounds.size.width.into(), bounds.size.height.into()]
}
