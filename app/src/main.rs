mod avatar;
mod backend;
mod calendar;
mod call;
mod call_window;
mod calls;
mod cards;
mod chat_list;
mod chat_manage;
mod composer;
mod emoji_picker;
mod forward;
mod gif_picker;
mod platform;
mod prejoin;
mod saved;
mod search;
mod self_view;
mod settings;
mod settings_window;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod share_picker;
mod conversation;
mod links;
mod notify;
mod shell;
mod stats;
mod theme;
mod team_pages;
mod tray;
mod video_stage;
mod video_tile;

use gpui::{App, AppContext, Bounds, KeyBinding, Menu, MenuItem, OsAction, PromptLevel, TitlebarOptions, WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, point, px, size};
use gpui_component::Root;
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use teams_core::auth::{self, Pkce, Redirect};
use teams_core::session::{Session, http_client};

/// The app's name as macOS shows it (app identity, menu bar, tray).
const APP_NAME: &str = "Parley";
/// The app id: macOS bundle id, and on Linux the windows' class, which the desktop matches to
/// `rs.parley.app.desktop` for the dock icon and the notifications' name and icon.
pub const APP_ID: &str = "rs.parley.app";

actions!(parley, [About, Quit, Hide, HideOthers, ShowAll, ZoomIn, ZoomOut, ZoomReset, OpenSettings, CloseWindow, Minimize, ZoomWindow, BringAllToFront, ShowCallWindow]);
// The shell's menu commands (handled on its root, so they reach it from any focus in the main window).
actions!(parley, [ShowActivity, ShowChat, ShowCalendar, ShowCalls, FocusSearch, NewSection]);

/// The main window's toolbar row (52 pt): the traffic lights sit centred in it.
pub const TOOLBAR_H: f32 = 52.;
/// The close button's origin: x on the sidebar's keyline (its items' icons start there), centred
/// in the toolbar row.
pub const TRAFFIC_LIGHTS: gpui::Point<f32> = gpui::Point { x: theme::SIDEBAR_KEYLINE_PX, y: 18. };

fn main() {
    // The VA-API test encode's child process: this executable again, gone before anything starts.
    #[cfg(target_os = "linux")]
    teams_media::va_probe_child();
    env_logger::init();
    // The rename from msteams-rework: Keychain item and App Support folder, before anything opens them.
    // `PARLEY_DEBUG_MIGRATE_DRY=1` only logs it (private instances that must not move Boss's items).
    let dry_run = std::env::var_os("PARLEY_DEBUG_MIGRATE_DRY").is_some();
    for line in teams_core::migrate::run(&teams_core::migrate::Plan::real(), dry_run) {
        log::info!("rename migration: {line}");
    }
    if std::env::args().nth(1).as_deref() == Some("--login") {
        std::process::exit(match login() {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("sign-in failed: {e}");
                1
            }
        });
    }
    prejoin::warm_up_devices();
    let app = gpui_platform::application().with_assets(gpui_kit_assets::AllAssets);
    // Clicking the Dock icon with no window open brings the main window back.
    app.on_reopen(show_main_window);
    app.run(|cx: &mut App| {
        cx.set_app_identity(APP_ID, APP_NAME);
        platform::set_app_icon();
        gpui_component::init(cx);
        app_menu(cx);
        theme::apply(settings::ThemePref::System, None, cx);
        // Dev aid for screenshots: the share picker alone, no call.
        #[cfg(target_os = "macos")]
        if std::env::var_os("PARLEY_DEBUG_SHARE_PICKER").is_some() {
            let bounds = Bounds::centered(None, size(px(1280.), px(840.)), cx);
            cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, |window, cx| {
                let picker = cx.new(|cx| share_picker::SharePicker::new(window, cx));
                cx.new(|cx| Root::new(picker, window, cx))
            })
            .expect("open window");
            cx.activate(true);
            return;
        }
        tray::init(cx);
        show_main_window(cx);
    });
}

/// Brings the main window to the front, opening it if it was closed (menu bar icon, Dock).
pub(crate) fn show_main_window(cx: &mut App) {
    cx.activate(true);
    if let Some(window) = main_window(cx) {
        let _ = window.update(cx, |_, window, _| window.activate_window());
        return;
    }
    // `PARLEY_DEBUG_WINDOW=<w>x<h>` (points) opens it at that size (memory checks at a large window).
    let (w, h) = std::env::var("PARLEY_DEBUG_WINDOW").ok().and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))).unwrap_or((1280., 840.));
    let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // A unified toolbar: no title bar, the traffic lights inline in the app's toolbar row.
            // Linux: the window manager's title bar names the window ("Parley", not an empty strip).
            titlebar: Some(TitlebarOptions { title: if cfg!(target_os = "linux") { Some(APP_NAME.into()) } else { None }, appears_transparent: true, traffic_light_position: Some(point(px(TRAFFIC_LIGHTS.x), px(TRAFFIC_LIGHTS.y))) }),
            // No `app_owns_titlebar_drag`: on macOS 27 it makes `start_window_move` a no-op, so the window can't be dragged.
            // The sidebar shows the desktop through (unless Reduce Transparency is on).
            window_background: if theme::vibrant() { WindowBackgroundAppearance::Blurred } else { WindowBackgroundAppearance::Opaque },
            window_min_size: Some(size(px(760.), px(480.))),
            app_id: Some(APP_ID.into()),
            ..Default::default()
        },
        |window, cx| {
            platform::double_buffer(window);
            let shell = cx.new(shell::Shell::new);
            shell.update(cx, |shell, cx| shell.watch_window(window, cx));
            let handles = cx.default_global::<settings_window::Handles>();
            handles.shell = Some(shell.downgrade());
            handles.main = Some(window.window_handle());
            tray::attach(&shell, cx);
            cx.new(|cx| Root::new(shell, window, cx))
        },
    )
    .expect("open window");
}

/// The main window (not the settings or the call window), while it is open.
pub fn main_window(cx: &App) -> Option<gpui::AnyWindowHandle> {
    still_open(cx.try_global::<settings_window::Handles>().and_then(|h| h.main), &cx.windows())
}

/// `window`, if it is among the `open` ones.
fn still_open<W: PartialEq + std::marker::Copy>(window: Option<W>, open: &[W]) -> Option<W> {
    window.filter(|w| open.contains(w))
}

/// Window ▸ Show Call Window.
fn show_call_window(cx: &mut App) {
    let Some(shell) = cx.try_global::<settings_window::Handles>().and_then(|h| h.shell.clone()).and_then(|s| s.upgrade()) else { return };
    shell.update(cx, |shell, cx| shell.show_call_window(cx));
}

/// The application menu. Quit goes through `cx.quit()`, whose quit hook leaves a running
/// call first (`Shell::watch_window`); closing the window keeps the app running.
fn app_menu(cx: &mut App) {
    cx.on_action(|_: &About, cx| about(cx));
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &ZoomIn, cx| theme::Zoom::current(cx).step(true).apply(cx));
    cx.on_action(|_: &ZoomOut, cx| theme::Zoom::current(cx).step(false).apply(cx));
    cx.on_action(|_: &ZoomReset, cx| theme::Zoom::DEFAULT.apply(cx));
    cx.on_action(|_: &OpenSettings, cx| cx.defer(settings_window::open));
    cx.on_action(|_: &BringAllToFront, cx| cx.activate(true));
    // Window commands act on the key window (deferred: a menu action runs inside its update).
    let on_key_window = |cx: &mut App, f: fn(&mut gpui::Window)| {
        cx.defer(move |cx| {
            if let Some(w) = cx.active_window() {
                let _ = w.update(cx, |_, window, _| f(window));
            }
        })
    };
    // As the red button: the window's should-close hook decides (a call window leaves the call).
    cx.on_action(move |_: &CloseWindow, cx| on_key_window(cx, platform::perform_close));
    cx.on_action(|_: &ShowCallWindow, cx| cx.defer(show_call_window));
    cx.on_action(move |_: &Minimize, cx| on_key_window(cx, |w| w.minimize_window()));
    cx.on_action(move |_: &ZoomWindow, cx| on_key_window(cx, |w| w.zoom_window()));
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-1", ShowActivity, None),
        KeyBinding::new("cmd-2", ShowChat, None),
        KeyBinding::new("cmd-3", ShowCalendar, None),
        KeyBinding::new("cmd-4", ShowCalls, None),
        KeyBinding::new("cmd-f", FocusSearch, None),
        KeyBinding::new("cmd-e", FocusSearch, None),
        KeyBinding::new("alt-cmd-o", composer::AttachFiles, Some("Composer")),
    ]);
    // Cmd++ arrives as cmd-= on US layouts and as cmd-shift-= or cmd-+ on others (AZERTY).
    cx.bind_keys([
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd-shift-=", ZoomIn, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("cmd-0", ZoomReset, None),
    ]);
    cx.set_menus([
        Menu::new(APP_NAME).items([
            MenuItem::action(format!("About {APP_NAME}"), About),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::action(format!("Hide {APP_NAME}"), Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action(format!("Quit {APP_NAME}"), Quit),
        ]),
        Menu::new("File").items([MenuItem::action("New Section", NewSection), MenuItem::separator(), MenuItem::action("Close Window", CloseWindow)]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action("Find…", FocusSearch),
        ]),
        Menu::new("View").items([
            MenuItem::action("Activity", ShowActivity),
            MenuItem::action("Chat", ShowChat),
            MenuItem::action("Calendar", ShowCalendar),
            MenuItem::action("Calls", ShowCalls),
            MenuItem::separator(),
            MenuItem::action("Search", FocusSearch),
            MenuItem::separator(),
            MenuItem::action("Zoom In", ZoomIn),
            MenuItem::action("Zoom Out", ZoomOut),
            MenuItem::action("Actual Size", ZoomReset),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", ZoomWindow),
            MenuItem::separator(),
            MenuItem::action("Show Call Window", ShowCallWindow),
            MenuItem::separator(),
            MenuItem::action("Bring All to Front", BringAllToFront),
        ]),
    ]);
}

/// About Parley: name, version, tagline and the Microsoft disclaimer, as a native alert on the main window.
/// Deferred: a menu action runs inside the active window's update, where updating that
/// window again fails (silently, which is why the alert never showed).
fn about(cx: &mut App) {
    cx.defer(show_about);
}

fn show_about(cx: &mut App) {
    show_main_window(cx);
    let Some(window) = main_window(cx) else { return };
    let detail = concat!(
        "Version ",
        env!("CARGO_PKG_VERSION"),
        "\n\nA fast, native client for Microsoft Teams.\nInvoke the right of parley.\n\n",
        "Parley is an independent project, not affiliated with or endorsed by Microsoft. ",
        "Microsoft Teams is a trademark of Microsoft Corporation."
    );
    let _ = window.update(cx, |_, window, cx| drop(window.prompt(PromptLevel::Info, APP_NAME, Some(detail), &["OK"], cx)));
}

/// `parley --login`: sign-in window in its own process (the webview needs the
/// main thread's event loop, which gpui owns in the app process).
fn login() -> teams_core::Result<()> {
    let pkce = Pkce::new();
    let code = match teams_login::webview_login(&auth::authorize_url(&pkce)) {
        Some(Redirect::Code(code)) => code,
        Some(Redirect::Error(e)) => return Err(e),
        None => return Err(teams_core::Error::Other("sign-in window closed".into())),
    };
    let http = http_client();
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let grant = rt.block_on(auth::exchange_code(&http, &code, &pkce))?;
    Session::from_grant(http, grant).map(drop)
}

#[cfg(test)]
mod tests {
    #[test]
    fn main_window_only_while_open() {
        // The main window is the one opened as such, not the first in the list (the call window can be).
        assert_eq!(super::still_open(Some(2), &[5, 2]), Some(2));
        assert_eq!(super::still_open(Some(2), &[5]), None, "closed: show_main_window opens a new one");
        assert_eq!(super::still_open(None, &[5]), None, "the call window is never taken for it");
    }
}
