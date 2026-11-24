//! Parley ▸ Settings… (⌘,): the settings in their own fixed-size window, like a Mac app's.
//! The content is still the shell's (its settings and devices live there), drawn through it.

use gpui::{AnyWindowHandle, App, AppContext, Bounds, Context, Entity, Global, IntoElement, Render, TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions, div, prelude::*, px, size};
use gpui_component::{ActiveTheme, Root};

use crate::shell::Shell;

/// The main window and its shell (set when it opens), and the settings window while it is open.
#[derive(Default)]
pub struct Handles {
    pub shell: Option<WeakEntity<Shell>>,
    pub main: Option<AnyWindowHandle>,
    window: Option<AnyWindowHandle>,
}

impl Global for Handles {}

/// The settings window, if open.
pub fn handle(cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<Handles>().and_then(|h| h.window)
}

struct SettingsWindow {
    shell: Entity<Shell>,
}

impl Render for SettingsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = std::time::Instant::now();
        let content = self.shell.update(cx, |shell, cx| shell.settings_view(cx));
        log::debug!("settings: drawn in {:?}", t.elapsed());
        div().size_full().bg(cx.theme().background).text_color(cx.theme().foreground).child(content)
    }
}

/// Opens the settings window, or brings it to the front.
pub fn open(cx: &mut App) {
    if let Some(window) = handle(cx) {
        if window.update(cx, |_, window, _| window.activate_window()).is_ok() {
            return;
        }
    }
    let Some(shell) = cx.try_global::<Handles>().and_then(|h| h.shell.clone()).and_then(|s| s.upgrade()) else { return };
    let t = std::time::Instant::now();
    let bounds = Bounds::centered(None, size(px(620.), px(720.)), cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Parley Settings".into()), ..Default::default() }),
            // settings.md › Desktop: no need to minimise or zoom a settings window.
            is_resizable: false,
            is_minimizable: false,
            app_id: Some(crate::APP_ID.into()),
            ..Default::default()
        },
        |window, cx| {
            let view = cx.new(|cx| {
                cx.observe(&shell, |_, _, cx| cx.notify()).detach();
                SettingsWindow { shell: shell.clone() }
            });
            window.on_window_should_close(cx, |_, cx| {
                cx.global_mut::<Handles>().window = None;
                true
            });
            cx.new(|cx| Root::new(view, window, cx))
        },
    );
    log::info!("settings: window opened in {:?}", t.elapsed());
    if let Ok(window) = opened {
        cx.default_global::<Handles>().window = Some(window.into());
        cx.activate(true);
    }
}
